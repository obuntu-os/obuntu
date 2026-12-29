package dev.obuntu.companion.ui

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.outlined.Notifications
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.model.PairedHost
import dev.obuntu.companion.net.CompanionApi
import dev.obuntu.companion.screen.ScreenActivity
import dev.obuntu.companion.security.BiometricGate
import dev.obuntu.companion.security.CompanionStateHolder
import dev.obuntu.companion.security.DeviceStore
import dev.obuntu.companion.service.CompanionEventService
import kotlinx.coroutines.launch

/** One line at any text size: the bar has four equal places, so very large text stops growing here. */
@Composable
private fun TabLabel(text: String) {
    val d = LocalDensity.current
    CompositionLocalProvider(LocalDensity provides Density(d.density, d.fontScale.coerceAtMost(1.2f))) {
        Text(text, maxLines = 1, softWrap = false)
    }
}

class MainActivity : FragmentActivity() {
    private lateinit var store: DeviceStore
    private var incomingQrUri by mutableStateOf("")
    private var selectedTab by mutableIntStateOf(0)
    private var openAlertId by mutableIntStateOf(-1)
    private var ask by mutableStateOf<AskTarget?>(null)
    private var showPairing by mutableStateOf(false)

    private val qrLauncher = registerForActivityResult(ScanContract()) { result ->
        val contents = result.contents
        if (!contents.isNullOrBlank()) {
            incomingQrUri = contents
            showPairing = true
        }
    }

    private val notifPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { /* Foreground service continues whether granted or not. */ }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        store = DeviceStore(this)
        CompanionStateHolder.restoreCleared(store.loadCleared())
        // Turning the phone starts this again with the same intent: a used pairing link must not come back
        if (savedInstanceState == null) handleIncomingIntent(intent) else {
            selectedTab = savedInstanceState.getInt("tab")
            incomingQrUri = savedInstanceState.getString("pairing", "")        // empty once pairing is done
            showPairing = savedInstanceState.getBoolean("showPairing")
        }
        requestNotificationPermissionIfNeeded()

        if (store.activeHost() != null) {
            CompanionEventService.start(this)
        }

        setContent {
            ObuntuCompanionTheme {
                val scope = rememberCoroutineScope()
                var hosts by remember { mutableStateOf(store.listHosts()) }
                var activeHost by remember { mutableStateOf(store.activeHost()) }
                val answers by CompanionStateHolder.answers.collectAsState()
                val insightTick by CompanionStateHolder.insightTick.collectAsState()

                val status by CompanionStateHolder.status.collectAsState()
                val statusDetail by CompanionStateHolder.statusDetail.collectAsState()
                val activeCard by CompanionStateHolder.activeCard.collectAsState()
                val notifications by CompanionStateHolder.notifications.collectAsState()
                val nativeInfo by CompanionStateHolder.nativeInfo.collectAsState()

                if (showPairing || activeHost == null) {
                    PairingScreen(
                        initialQrText = incomingQrUri,
                        onLaunchQrScanner = { launchQrScanner() },
                        onPaired = { host ->
                            store.saveHost(host, setActive = true)
                            hosts = store.listHosts()
                            activeHost = host
                            incomingQrUri = ""
                            showPairing = false
                            selectedTab = 0
                            CompanionEventService.start(this@MainActivity)
                        },
                        onCancel = if (activeHost != null) {
                            { showPairing = false }
                        } else null
                    )
                } else {
                    val host = activeHost!!
                    Scaffold(
                        bottomBar = {
                            NavigationBar(containerColor = ObuntuSurface) {
                                NavigationBarItem(
                                    selected = selectedTab == 0,
                                    onClick = { selectedTab = 0 },
                                    icon = {
                                        BadgedBox(badge = { if (activeCard != null) Badge { Text("1") } }) {
                                            Icon(Icons.Outlined.Fingerprint, contentDescription = null)
                                        }
                                    },
                                    label = { TabLabel("Approve") }
                                )
                                NavigationBarItem(
                                    selected = selectedTab == 1,
                                    onClick = { selectedTab = 1 },
                                    icon = {
                                        BadgedBox(badge = { if (notifications.isNotEmpty()) Badge { Text(if (notifications.size > 99) "99+" else "${notifications.size}") } }) {
                                            Icon(Icons.Outlined.Notifications, contentDescription = null)
                                        }
                                    },
                                    label = { TabLabel("Alerts") }
                                )
                                NavigationBarItem(
                                    selected = selectedTab == 2,
                                    onClick = { selectedTab = 2 },
                                    icon = { Icon(Icons.Outlined.Shield, contentDescription = null) },
                                    label = { TabLabel("Security") }
                                )
                                NavigationBarItem(
                                    selected = selectedTab == 3,
                                    onClick = { selectedTab = 3 },
                                    icon = { Icon(Icons.Outlined.Computer, contentDescription = null) },
                                    label = { TabLabel("My PC") }
                                )
                            }
                        }
                    ) { innerPadding ->
                        androidx.compose.foundation.layout.Box(modifier = Modifier.padding(innerPadding)) {
                            when (selectedTab) {
                                0 -> PromptsScreen(
                                    activity = this@MainActivity,
                                    status = status,
                                    statusDetail = statusDetail,
                                    nativeInfo = nativeInfo,
                                    card = activeCard,
                                    hostId = host.deviceId,
                                    onAnswer = { card, decision, scopes, rememberChoice ->
                                        runCatching {
                                            val api = buildApi(host)
                                            api.answerCard(card, decision, scopes, rememberChoice)
                                            CompanionStateHolder.clearCardIfMatches(card.id)
                                        }
                                    },
                                    onSendPassword = { card, pwChars ->
                                        runCatching {
                                            val api = buildApi(host)
                                            api.sendPassword(card, pwChars)
                                            CompanionStateHolder.clearCardIfMatches(card.id)
                                        }
                                    },
                                    onRefresh = {
                                        scope.launch {
                                            runCatching {
                                                val api = buildApi(host)
                                                CompanionStateHolder.setNativeInfo(api.fetchNativeInfo())
                                                CompanionStateHolder.setCard(api.fetchCard())
                                                CompanionStateHolder.setNotifications(api.fetchNotifications())
                                            }
                                        }
                                    }
                                )
                                1 -> {
                                    val archived by CompanionStateHolder.archived.collectAsState()
                                    // Every change is saved at once, so a deleted or archived alert stays that way after a restart
                                    fun tidy(action: () -> Unit) {
                                        val before = notifications.map { it.id }.toSet()
                                        action()
                                        store.saveCleared(CompanionStateHolder.clearedState())
                                        val now = CompanionStateHolder.notifications.value.map { it.id }.toSet()
                                        CompanionEventService.cancelAlerts(this@MainActivity, before - now)
                                    }
                                    NotificationsScreen(
                                        items = notifications,
                                        archived = archived,
                                        onClearAll = { tidy { CompanionStateHolder.clearAll() } },
                                        onDelete = { id -> tidy { CompanionStateHolder.delete(id) } },
                                        onArchive = { id -> tidy { CompanionStateHolder.archive(id) } },
                                        onUnarchive = { id -> tidy { CompanionStateHolder.unarchive(id) } },
                                        onDeleteArchived = { tidy { CompanionStateHolder.deleteAllArchived() } },
                                        onUndo = { tidy { CompanionStateHolder.undo() } },
                                        onAsk = if (nativeInfo?.hasSecurity == true) ({ n -> ask = AskTarget("alert", n.id, n.title) }) else null,
                                        openId = openAlertId
                                    )
                                }
                                2 -> SecurityScreen(
                                    supported = nativeInfo?.hasSecurity != false,
                                    tick = insightTick,
                                    onLoad = { runCatching { buildApi(host).fetchSecurity() } },
                                    onFix = { id -> runCatching { buildApi(host).startFix(id) } },
                                    onAsk = { f -> ask = AskTarget("check", f.id, f.title) }
                                )
                                3 -> DevicesSettingsScreen(
                                    hosts = hosts,
                                    activeHost = host,
                                    nativeInfo = nativeInfo,
                                    status = status,
                                    onSeeScreen = { ScreenActivity.open(this@MainActivity) },
                                    onAskScreen = { runCatching { buildApi(host).askForView(); CompanionStateHolder.setNativeInfo(look(host)) } },
                                    onLook = { runCatching { CompanionStateHolder.setNativeInfo(look(host)) } },
                                    onSelectHost = { chosen ->
                                        store.setActiveHost(chosen.deviceId)
                                        activeHost = chosen
                                        CompanionEventService.start(this@MainActivity)
                                    },
                                    onPairAnother = { showPairing = true },
                                    onUnpair = { target ->
                                        scope.launch {
                                            runCatching { buildApi(target).unpair() }
                                            store.removeHost(target.deviceId)
                                            hosts = store.listHosts()
                                            activeHost = store.activeHost()
                                            if (activeHost == null) {
                                                CompanionEventService.stop(this@MainActivity)
                                            } else {
                                                CompanionEventService.start(this@MainActivity)
                                            }
                                        }
                                    },
                                    onRestartService = { CompanionEventService.start(this@MainActivity) }
                                )
                            }
                        }
                    }
                    ask?.let { t ->
                        AskSheet(
                            target = t,
                            answers = answers,
                            onPreview = { key, id -> runCatching { buildApi(host).askPreview(key, id) } },
                            onSend = { id -> runCatching { buildApi(host).askSend(id); CompanionStateHolder.setAnswers(buildApi(host).fetchAnswers()) } },
                            onFix = { op, id, extra ->
                                // Changing the computer, or posting in this person's name, takes their fingerprint
                                val words = when (op) { "approve" -> "Let AI make this change"; "post" -> "Post this on GitHub"; else -> "" }
                                val ok = if (words.isEmpty()) Result.success(Unit)
                                    else if (!BiometricGate.isAvailable(this@MainActivity)) Result.failure(SecurityException("Set a screen lock on this phone first."))
                                    else BiometricGate.authenticate(this@MainActivity, words, "Confirm it's you")
                                ok.fold({ runCatching { buildApi(host).aiFix(op, id, extra) } }, { Result.failure(it) })
                            },
                            onClose = { ask = null }
                        )
                        // Opened from the notification after the app was closed: fetch the answer once
                        LaunchedEffect(t) {
                            if (t.answerId.isNotEmpty() && answers.none { it.id == t.answerId }) {
                                runCatching { CompanionStateHolder.setAnswers(buildApi(host).fetchAnswers()) }
                            }
                        }
                    }
                }
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putInt("tab", selectedTab)
        outState.putString("pairing", incomingQrUri)
        outState.putBoolean("showPairing", showPairing)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        intent?.let { i ->
            selectedTab = i.getIntExtra(CompanionEventService.EXTRA_OPEN_TAB, selectedTab)
            i.getIntExtra(CompanionEventService.EXTRA_SHOW_ALERT, -1).takeIf { it >= 0 }?.let { openAlertId = it }
            i.getIntExtra(CompanionEventService.EXTRA_ASK_ALERT, -1).takeIf { it >= 0 }?.let { ask = AskTarget("alert", it) ; CompanionEventService.cancelAlerts(this, listOf(it)) }
            i.getStringExtra(CompanionEventService.EXTRA_SHOW_ANSWER)?.let { ask = AskTarget(answerId = it) }
        }
        val data = intent?.dataString
        if (!data.isNullOrBlank() && data.startsWith("obp1://")) {
            incomingQrUri = data
            showPairing = true
        }
    }

    override fun onResume() {
        super.onResume()
        visible = true
    }

    override fun onPause() {
        visible = false
        super.onPause()
    }

    companion object {
        /** On screen now: an AI answer shows here, so it does not also ring. */
        @Volatile var visible = false
            private set
    }

    /** One signed-in connection for the My PC tab's regular look, rebuilt whenever the stored host address changes. */
    private var looker: Pair<Pair<String, String>, CompanionApi>? = null
    private suspend fun look(host: PairedHost): dev.obuntu.companion.model.NativeInfo {
        val fresh = store.listHosts().find { it.deviceId == host.deviceId } ?: host
        val key = fresh.deviceId to fresh.baseUrl
        val api = looker?.takeIf { it.first == key }?.second ?: buildApi(fresh).also { looker = key to it }
        return api.fetchNativeInfo()
    }

    private fun buildApi(host: PairedHost): CompanionApi {
        val kp = ObuntuCrypto.generateOrLoadKeystoreKey(host.keyAlias)
        return CompanionApi(host, kp)
    }

    private fun launchQrScanner() {
        val opts = ScanOptions().apply {
            setDesiredBarcodeFormats(ScanOptions.QR_CODE)
            setPrompt("Scan the Obuntu pairing QR code")
            setBeepEnabled(false)
            setOrientationLocked(true)
        }
        qrLauncher.launch(opts)
    }

    private fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notifPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
    }
}
