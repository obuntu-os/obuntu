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
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Security
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.model.PairedHost
import dev.obuntu.companion.net.CompanionApi
import dev.obuntu.companion.security.CompanionStateHolder
import dev.obuntu.companion.security.DeviceStore
import dev.obuntu.companion.service.CompanionEventService
import kotlinx.coroutines.launch

class MainActivity : FragmentActivity() {
    private lateinit var store: DeviceStore
    private var incomingQrUri by mutableStateOf("")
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
        handleIncomingIntent(intent)
        requestNotificationPermissionIfNeeded()

        if (store.activeHost() != null) {
            CompanionEventService.start(this)
        }

        setContent {
            ObuntuCompanionTheme {
                val scope = rememberCoroutineScope()
                var hosts by remember { mutableStateOf(store.listHosts()) }
                var activeHost by remember { mutableStateOf(store.activeHost()) }
                var selectedTab by remember { mutableIntStateOf(intent?.getIntExtra(dev.obuntu.companion.service.CompanionEventService.EXTRA_OPEN_TAB, 0) ?: 0) }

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
                                            Icon(Icons.Default.Security, contentDescription = "Prompts")
                                        }
                                    },
                                    label = { Text("Prompts") }
                                )
                                NavigationBarItem(
                                    selected = selectedTab == 1,
                                    onClick = { selectedTab = 1 },
                                    icon = { Icon(Icons.Default.Notifications, contentDescription = "Notifications") },
                                    label = { Text("Alerts") }
                                )
                                NavigationBarItem(
                                    selected = selectedTab == 2,
                                    onClick = { selectedTab = 2 },
                                    icon = { Icon(Icons.Default.Settings, contentDescription = "Devices") },
                                    label = { Text("Devices") }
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
                                        action()
                                        store.saveCleared(CompanionStateHolder.clearedState())
                                    }
                                    NotificationsScreen(
                                        items = notifications,
                                        archived = archived,
                                        onClearAll = { tidy { CompanionStateHolder.clearAll() } },
                                        onDelete = { id -> tidy { CompanionStateHolder.delete(id) } },
                                        onArchive = { id -> tidy { CompanionStateHolder.archive(id) } },
                                        onUnarchive = { id -> tidy { CompanionStateHolder.unarchive(id) } },
                                        onDeleteArchived = { tidy { CompanionStateHolder.deleteAllArchived() } },
                                        onUndo = { tidy { CompanionStateHolder.undo() } }
                                    )
                                }
                                2 -> DevicesSettingsScreen(
                                    hosts = hosts,
                                    activeHost = host,
                                    nativeInfo = nativeInfo,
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
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        val data = intent?.dataString
        if (!data.isNullOrBlank() && data.startsWith("obp1://")) {
            incomingQrUri = data
            showPairing = true
        }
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
