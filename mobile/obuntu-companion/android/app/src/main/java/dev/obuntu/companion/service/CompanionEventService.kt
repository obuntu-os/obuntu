package dev.obuntu.companion.service

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dev.obuntu.companion.R
import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.model.AskAnswer
import dev.obuntu.companion.model.CompanionCard
import dev.obuntu.companion.model.ConnectionStatus
import dev.obuntu.companion.model.PairedHost
import dev.obuntu.companion.model.SseEvent
import dev.obuntu.companion.model.DesktopNotification
import dev.obuntu.companion.net.CompanionApi
import dev.obuntu.companion.net.CompanionApiException
import dev.obuntu.companion.security.CompanionStateHolder
import dev.obuntu.companion.security.DeviceStore
import dev.obuntu.companion.ui.MainActivity
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlin.random.Random

/**
 * Foreground service subscribed to `GET /api/events` (SSE) with exponential backoff.
 * Posts high-priority `obuntu_prompts` notification alerts with inline Approve / Deny / Authenticate
 * actions for `approval`, `access`, `usb-auth`, `system-auth` (root/polkit/sudo), and `password` cards.
 */
class CompanionEventService : Service() {
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var streamJob: Job? = null
    private lateinit var store: DeviceStore

    override fun onCreate() {
        super.onCreate()
        store = DeviceStore(this)
        CompanionStateHolder.restoreCleared(store.loadCleared())   // started without the app open: keep what was cleared cleared
        ensureChannels()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        val fgNotification = buildStatusNotification("Connecting to Obuntu...")
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(NOTIF_ID_FOREGROUND, fgNotification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
            } else {
                startForeground(NOTIF_ID_FOREGROUND, fgNotification)
            }
        } catch (e: RuntimeException) {
            // Android refused a start from the background (or a missing permission): never crash over it. Opening the app
            // starts the connection again.
            Log.w("ObuntuCompanion", "Background connection not allowed right now", e)
            CompanionStateHolder.setStatus(ConnectionStatus.DISCONNECTED, "Open the app to reconnect")
            stopSelf()
            return START_NOT_STICKY
        }
        // Opening the app or turning the phone starts this again: a connection that is up stays as it is
        val up = streamJob?.isActive == true && CompanionStateHolder.status.value == ConnectionStatus.CONNECTED
        if (up && connectedTo == store.activeHost()?.deviceId) {
            updateStatusNotification(CompanionStateHolder.statusDetail.value)
        } else {
            restartStream()
        }
        return START_STICKY
    }

    /** Android set a time limit on this service after all: stop in time (not stopping is a crash). */
    override fun onTimeout(startId: Int, fgsType: Int) {
        stopSelf()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        streamJob?.cancel()
        serviceScope.cancel()
        CompanionStateHolder.setStatus(ConnectionStatus.DISCONNECTED, "Background listener stopped")
        super.onDestroy()
    }

    private var connectedTo: String? = null
    @Volatile private var streaming: CompanionApi? = null

    private fun restartStream() {
        streamJob?.cancel()
        streaming?.let { old -> serviceScope.launch { old.closeEvents() } }      // it is waiting for the network and would not notice
        streamJob = serviceScope.launch {
            var backoffMs = 1_000L
            while (isActive) {
                val host = store.activeHost()
                if (host == null) {
                    CompanionStateHolder.setStatus(ConnectionStatus.DISCONNECTED, "No paired computer")
                    stopSelf()
                    return@launch
                }
                val kp = runCatching { ObuntuCrypto.generateOrLoadKeystoreKey(host.keyAlias) }.getOrNull()
                if (kp == null) {
                    CompanionStateHolder.setStatus(ConnectionStatus.ERROR, "Device key unavailable")
                    delay(5_000L)
                    continue
                }
                val api = CompanionApi(host, kp)
                streaming = api
                connectedTo = host.deviceId
                try {
                    CompanionStateHolder.setStatus(ConnectionStatus.CONNECTING, "Connecting to ${host.deviceName}…")
                    updateStatusNotification("Connecting to ${host.deviceName}...")

                    // Fetch /api/native-info to refresh TLS pin & polkit/lock-screen capability state.
                    runCatching { api.fetchNativeInfo() }.onSuccess { info ->
                        CompanionStateHolder.setNativeInfo(info)
                        if (info.tlsCertSha256.isNotBlank() && info.tlsCertSha256 != host.tlsCertSha256) {
                            store.saveHost(
                                host.copy(
                                    tlsCertSha256 = info.tlsCertSha256,
                                    tlsSpkiPin = info.tlsSpkiPin.ifBlank { host.tlsSpkiPin }
                                ),
                                setActive = false
                            )
                        }
                    }

                    api.streamEvents().collect { event ->
                        backoffMs = 1_000L
                        handleEvent(host, event)
                    }
                    ensureActive()                    // replaced by a newer connection: say nothing, or it would show as lost
                    CompanionStateHolder.setStatus(ConnectionStatus.DISCONNECTED, "Connection lost; trying again")
                } catch (e: CancellationException) {
                    throw e
                } catch (e: CompanionApiException) {
                    ensureActive()
                    if (e.removed) {
                        store.removeHost(host.deviceId)
                        CompanionStateHolder.setCard(null)
                        CompanionStateHolder.setStatus(ConnectionStatus.UNPAIRED, "Unpaired on computer")
                        cancelPromptNotification()
                        stopSelf()
                        return@launch
                    }
                    CompanionStateHolder.setStatus(ConnectionStatus.ERROR, e.message ?: "Connection error")
                } catch (e: java.io.IOException) {
                    ensureActive()
                    // Can't reach it at this address: try its other one next (Wi-Fi <-> Tailscale), so leaving home or
                    // switching networks just works. The identity key and TLS pin are the same at every address.
                    host.nextAddress()?.let { moved ->
                        store.saveHost(moved, setActive = true)
                        backoffMs = 1_000L
                    }
                    CompanionStateHolder.setStatus(ConnectionStatus.ERROR, "Can't reach your computer right now")
                } catch (e: Exception) {
                    ensureActive()
                    CompanionStateHolder.setStatus(ConnectionStatus.ERROR, e.message ?: "Offline")
                }

                updateStatusNotification("Reconnecting in ${backoffMs / 1000}s...")
                val jitter = Random.nextLong(0, 500L)
                delay(backoffMs + jitter)
                backoffMs = (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
            }
        }
    }

    private fun handleEvent(host: PairedHost, event: SseEvent) {
        when (event) {
            is SseEvent.Hello -> {
                val label = buildString {
                    append("Connected as ${event.name}")
                    if (event.polkit) append(" • Root prompts on")
                    if (event.locked) append(" • Screen locked")
                }
                CompanionStateHolder.setStatus(ConnectionStatus.CONNECTED, label)
                updateStatusNotification(label)
            }
            is SseEvent.Card -> {
                CompanionStateHolder.setCard(event.card)
                postPromptNotification(host, event.card)
            }
            is SseEvent.Cleared -> {
                CompanionStateHolder.clearCardIfMatches(event.id)
                cancelPromptNotification()
            }
            is SseEvent.Notification -> {
                CompanionStateHolder.setNotifications(event.items)
                postSecurityAlerts(event.items)
            }
            is SseEvent.Insight -> {
                val before = CompanionStateHolder.answers.value.associate { it.id to it.state }
                CompanionStateHolder.setAnswers(event.answers)
                event.answers.firstOrNull { it.state != "thinking" && before[it.id] == "thinking" }?.let { postAnswer(it) }
            }
            is SseEvent.Ping -> Unit
        }
    }

    private fun ensureChannels() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = getSystemService(NotificationManager::class.java)
        val connChannel = NotificationChannel(
            CHANNEL_CONNECTION,
            getString(R.string.channel_connection_name),
            NotificationManager.IMPORTANCE_LOW
        ).apply {
            description = getString(R.string.channel_connection_desc)
            setShowBadge(false)
        }
        val promptChannel = NotificationChannel(
            CHANNEL_PROMPTS,
            getString(R.string.channel_prompts_name),
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = getString(R.string.channel_prompts_desc)
            enableVibration(true)
            vibrationPattern = longArrayOf(0, 80, 60, 80)
            lockscreenVisibility = Notification.VISIBILITY_PUBLIC
        }
        val notesChannel = NotificationChannel(
            CHANNEL_NOTES,
            getString(R.string.channel_notes_name),
            NotificationManager.IMPORTANCE_DEFAULT
        ).apply {
            description = getString(R.string.channel_notes_desc)
        }
        val securityChannel = NotificationChannel(
            CHANNEL_SECURITY,
            getString(R.string.channel_security_name),
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = getString(R.string.channel_security_desc)
            enableVibration(true)
            lockscreenVisibility = Notification.VISIBILITY_PRIVATE
        }
        nm.createNotificationChannels(listOf(connChannel, promptChannel, notesChannel, securityChannel))
    }

    private fun buildStatusNotification(text: String): Notification {
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        return NotificationCompat.Builder(this, CHANNEL_CONNECTION)
            .setSmallIcon(R.drawable.ic_stat_obuntu)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(text)
            .setOngoing(true)
            .setContentIntent(openIntent)
            .build()
    }

    private fun updateStatusNotification(text: String) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        runCatching {
            NotificationManagerCompat.from(this).notify(NOTIF_ID_FOREGROUND, buildStatusNotification(text))
        }
    }

    private fun postPromptNotification(host: PairedHost, card: CompanionCard) {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
            putExtra(EXTRA_CARD_ID, card.id)
        }
        val openPending = PendingIntent.getActivity(
            this,
            card.id.hashCode(),
            openIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val detailText = buildString {
            append(card.summary)
            if (card.program.isNotBlank()) append("\nAsked by: ${card.program}")
            if (card.account.isNotBlank()) append(" (${card.account})")
            if (card.warn.isNotBlank()) append("\n⚠ ${card.warn}")
        }

        val builder = NotificationCompat.Builder(this, CHANNEL_PROMPTS)
            .setSmallIcon(R.drawable.ic_stat_obuntu)
            .setContentTitle(card.displayTitle)
            .setContentText(card.summary)
            .setStyle(NotificationCompat.BigTextStyle().bigText(detailText))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_ALARM)
            .setAutoCancel(true)
            .setContentIntent(openPending)

        if (card.isPasswordCard || card.kind == "usb-auth" || card.kind == "access") {
            // Sensitive password / USB / scoped cards open the app for BiometricGate + full details.
            val authLabel = when (card.kind) {
                "system-auth", "secret", "password" -> "Authenticate"
                "usb-auth" -> card.allowLabel.ifBlank { "Review & Allow" }
                else -> "Review & Allow"
            }
            builder.addAction(0, authLabel, openPending)
            val denyLabel = when (card.kind) {
                "system-auth" -> "Cancel"
                "usb-auth" -> card.denyLabel.ifBlank { "Block" }
                else -> "Deny"
            }
            builder.addAction(0, denyLabel, actionPendingIntent(host.deviceId, card, "deny", 101))
        } else {
            // Standard approval / os-permission cards support direct inline Approve / Deny actions.
            val approveLabel = card.allowLabel.ifBlank { "Approve" }
            val denyLabel = card.denyLabel.ifBlank { "Deny" }
            builder.addAction(0, approveLabel, actionPendingIntent(host.deviceId, card, "approve", 100))
            builder.addAction(0, denyLabel, actionPendingIntent(host.deviceId, card, "deny", 101))
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        runCatching {
            NotificationManagerCompat.from(this).notify(NOTIF_ID_PROMPT, builder.build())
        }
    }

    private fun actionPendingIntent(deviceId: String, card: CompanionCard, decision: String, reqCode: Int): PendingIntent {
        val intent = Intent(this, PromptActionReceiver::class.java).apply {
            action = PromptActionReceiver.ACTION_ANSWER_CARD
            putExtra(PromptActionReceiver.EXTRA_DEVICE_ID, deviceId)
            putExtra(PromptActionReceiver.EXTRA_CARD_ID, card.id)
            putExtra(PromptActionReceiver.EXTRA_CARD_SEEN, card.seen)
            putExtra(PromptActionReceiver.EXTRA_CARD_KIND, card.kind)
            putExtra(PromptActionReceiver.EXTRA_DECISION, decision)
        }
        return PendingIntent.getBroadcast(
            this,
            reqCode + card.id.hashCode(),
            intent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
    }

    /** A security alert (malware found, failed security check, critical notice) rings on the phone once. */
    private fun postSecurityAlerts(items: List<DesktopNotification>) {
        val prefs = getSharedPreferences("obuntu_alerts", Context.MODE_PRIVATE)
        val lastSeen = prefs.getInt("security_last_id", -1)
        val newest = items.maxOfOrNull { it.id } ?: return
        if (lastSeen < 0) {                      // first connection: don't ring for old alerts
            prefs.edit().putInt("security_last_id", newest).apply()
            return
        }
        val shown = CompanionStateHolder.notifications.value.map { it.id }.toSet()      // not one already cleared here
        val fresh = items.filter { it.id > lastSeen && it.isSecurity && it.id in shown }.sortedBy { it.id }.takeLast(3)
        prefs.edit().putInt("security_last_id", maxOf(lastSeen, newest)).apply()
        if (fresh.isEmpty()) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return
        for (n in fresh) {
            val b = NotificationCompat.Builder(this, CHANNEL_SECURITY)
                .setSmallIcon(R.drawable.ic_stat_obuntu)
                .setContentTitle(n.title.ifBlank { "Security alert" })
                .setContentText(n.body.ifBlank { n.app })
                .setStyle(NotificationCompat.BigTextStyle().bigText(n.body))
                .setSubText(n.app.ifBlank { "Obuntu" })
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setCategory(NotificationCompat.CATEGORY_ERROR)
                .setColor(BRAND_BLUE)
                .setAutoCancel(true)
                .setContentIntent(openAlert(n.id, ask = false))
                .addAction(0, "Clear", clearAlert(n.id))
                .addAction(0, "Ask AI", openAlert(n.id, ask = true))
            runCatching { NotificationManagerCompat.from(this).notify(alertNotifId(n.id), b.build()) }
        }
    }

    private fun openAlert(id: Int, ask: Boolean): PendingIntent = PendingIntent.getActivity(
        this, alertNotifId(id) * 2 + (if (ask) 1 else 0),
        Intent(this, MainActivity::class.java)
            .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(EXTRA_OPEN_TAB, TAB_ALERTS).putExtra(if (ask) EXTRA_ASK_ALERT else EXTRA_SHOW_ALERT, id),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    )

    private fun clearAlert(id: Int): PendingIntent = PendingIntent.getBroadcast(
        this, alertNotifId(id),
        Intent(this, PromptActionReceiver::class.java).setAction(PromptActionReceiver.ACTION_CLEAR_ALERT).putExtra(EXTRA_SHOW_ALERT, id),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    )

    /** The computer's AI answered: say so, unless the app is open (it shows the answer itself). */
    private fun postAnswer(a: AskAnswer) {
        if (MainActivity.visible) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return
        val open = PendingIntent.getActivity(
            this, 4, Intent(this, MainActivity::class.java).setFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .putExtra(EXTRA_SHOW_ANSWER, a.id),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val b = NotificationCompat.Builder(this, CHANNEL_NOTES)
            .setSmallIcon(R.drawable.ic_stat_obuntu)
            .setColor(BRAND_BLUE)
            .setContentTitle(if (a.state == "done") "Your computer has an answer" else "The AI could not answer")
            .setContentText(a.title)
            .setStyle(NotificationCompat.BigTextStyle().setSummaryText(a.title).bigText(dev.obuntu.companion.model.Markdown.plain(a.text)))
            .setAutoCancel(true)
            .setContentIntent(open)
        runCatching { NotificationManagerCompat.from(this).notify(NOTIF_ID_ANSWER, b.build()) }
    }

    private fun cancelPromptNotification() {
        runCatching { NotificationManagerCompat.from(this).cancel(NOTIF_ID_PROMPT) }
    }

    companion object {
        const val CHANNEL_CONNECTION = "obuntu_connection"
        const val CHANNEL_PROMPTS = "obuntu_prompts"
        const val CHANNEL_NOTES = "obuntu_desktop_notes"
        const val CHANNEL_SECURITY = "obuntu_security_alerts"
        const val NOTIF_ID_SECURITY_BASE = 48000
        const val EXTRA_OPEN_TAB = "extra_open_tab"
        const val EXTRA_SHOW_ALERT = "extra_show_alert"
        const val EXTRA_ASK_ALERT = "extra_ask_alert"
        const val EXTRA_SHOW_ANSWER = "extra_show_answer"
        const val TAB_ALERTS = 1
        const val NOTIF_ID_ANSWER = 47802
        private const val BRAND_BLUE = 0xFF2340E8.toInt()

        fun alertNotifId(id: Int): Int = NOTIF_ID_SECURITY_BASE + (id % 1000)

        /** Takes alerts tidied away in the app out of the notification shade too. */
        fun cancelAlerts(context: Context, ids: Collection<Int>) {
            val nm = NotificationManagerCompat.from(context)
            ids.forEach { nm.cancel(alertNotifId(it)) }
        }
        const val NOTIF_ID_FOREGROUND = 47800
        const val NOTIF_ID_PROMPT = 47801
        const val ACTION_START = "dev.obuntu.companion.action.START"
        const val ACTION_STOP = "dev.obuntu.companion.action.STOP"
        const val EXTRA_CARD_ID = "extra_card_id"
        private const val MAX_BACKOFF_MS = 30_000L

        fun start(context: Context) {
            val intent = Intent(context, CompanionEventService::class.java).apply { action = ACTION_START }
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    context.startForegroundService(intent)
                } else {
                    context.startService(intent)
                }
            } catch (e: RuntimeException) {          // started while Android thinks the app is in the background
                Log.w("ObuntuCompanion", "Could not start the background connection", e)
            }
        }

        fun stop(context: Context) {
            val intent = Intent(context, CompanionEventService::class.java).apply { action = ACTION_STOP }
            context.startService(intent)
        }
    }
}
