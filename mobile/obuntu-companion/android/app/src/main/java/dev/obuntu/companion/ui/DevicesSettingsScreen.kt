package dev.obuntu.companion.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DesktopWindows
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.BuildConfig
import dev.obuntu.companion.model.ConnectionStatus
import dev.obuntu.companion.model.NativeInfo
import dev.obuntu.companion.model.PairedHost
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** What the computer lets this phone do about its screen, in plain words. */
internal fun screenHelp(info: NativeInfo?): String = when (info?.view) {
    null -> "Waiting for the computer…"
    "control" -> "See your computer's screen here, and tap and type on it. Chat, mail and password windows stay black."
    "watch" -> "See your computer's screen here. Chat, mail and password windows stay black. To use it too, choose \"Sees and uses screen\" for this phone on the computer."
    "off" -> when {
        info.viewAsk == "waiting" -> "Look at your computer: it is asking whether to allow this."
        info.canAskView -> "See your computer's screen here, and tap and type on it. The first time, someone at the computer has to allow it."
        else -> "Off. To turn it on: on the computer open Super + Space, Connect, Phone companion, then press \"Screen off\" next to this phone until it says what you want."
    }
    else -> "Update Obuntu on the computer to use this."
}

/** My PC: the connected computer, seeing its screen, what this phone may do, and other paired computers. */
@Composable
fun DevicesSettingsScreen(
    hosts: List<PairedHost>,
    activeHost: PairedHost?,
    nativeInfo: NativeInfo?,
    status: ConnectionStatus,
    onSelectHost: (PairedHost) -> Unit,
    onPairAnother: () -> Unit,
    onUnpair: (PairedHost) -> Unit,
    onRestartService: () -> Unit,
    onSeeScreen: () -> Unit,
    onAskScreen: suspend () -> Result<Unit>,
    onLook: suspend () -> Unit
) {
    val scope = rememberCoroutineScope()
    var askError by remember { mutableStateOf("") }
    var showTech by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<PairedHost?>(null) }
    val connected = status == ConnectionStatus.CONNECTED

    // A switch turned on at the computer shows here within moments, while this tab is open
    LaunchedEffect(activeHost?.deviceId) {
        while (true) {
            onLook()
            delay(4_000)
        }
    }

    Column(
        modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(nativeInfo?.computer?.ifEmpty { null } ?: "Your computer", style = MaterialTheme.typography.headlineSmall)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Dot(if (connected) ObuntuOk else ObuntuWarn)
                    Spacer(Modifier.width(8.dp))
                    Text(
                        when {
                            !connected -> "Not connected"
                            nativeInfo?.screenLocked == true -> "Connected, locked"
                            else -> "Connected"
                        },
                        color = ObuntuMuted
                    )
                }
            }
            if (!connected) OutlinedButton(onClick = onRestartService) { Text("Reconnect") }
        }

        Section("Its screen") {
            Text(screenHelp(nativeInfo), color = ObuntuMuted)
            val waiting = nativeInfo?.viewAsk == "waiting"
            if (askError.isNotEmpty() && !waiting) Text(askError, color = ObuntuWarn)
            if (nativeInfo?.view == "off" && nativeInfo.canAskView) Button(
                onClick = { askError = ""; scope.launch { onAskScreen().onFailure { askError = it.message ?: "Could not ask" } } },
                enabled = connected && !waiting,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
            ) {
                if (waiting) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) else Icon(Icons.Outlined.DesktopWindows, contentDescription = null, modifier = Modifier.size(20.dp))
                Spacer(Modifier.width(10.dp))
                Text(if (waiting) "Waiting for the computer" else "Ask to use this screen")
            } else Button(
                onClick = onSeeScreen,
                enabled = connected && (nativeInfo?.view == "watch" || nativeInfo?.view == "control"),
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
            ) {
                Icon(Icons.Outlined.DesktopWindows, contentDescription = null, modifier = Modifier.size(20.dp))
                Spacer(Modifier.width(10.dp))
                Text(if (nativeInfo?.view == "control") "See and use this screen" else "See this screen")
            }
        }

        if (nativeInfo != null) Section("This phone can") {
            Can("Approve password requests", nativeInfo.polkitEnabled)
            Can("Answer while the computer is locked", nativeInfo.allowWhileLocked)
            Can("See the screen", nativeInfo.view == "watch" || nativeInfo.view == "control")
            Can("Use the mouse and keyboard", nativeInfo.view == "control")
            Text("Change these on the computer, in Phone companion.", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
        }

        if (hosts.size > 1) Section("Other computers") {
            hosts.filter { it.deviceId != activeHost?.deviceId }.forEach { h ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(h.baseUrl.substringAfter("://").substringBefore(":"), Modifier.weight(1f))
                    TextButton(onClick = { removing = h }) { Text("Remove", color = ObuntuDanger) }
                    OutlinedButton(onClick = { onSelectHost(h) }) { Text("Switch") }
                }
            }
        }

        OutlinedButton(onClick = onPairAnother, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text("Add another computer") }
        activeHost?.let { h ->
            TextButton(onClick = { removing = h }, modifier = Modifier.fillMaxWidth()) { Text("Remove this computer", color = ObuntuDanger) }
        }

        TextButton(onClick = { showTech = !showTech }) { Text(if (showTech) "Hide details" else "Details") }
        if (showTech && activeHost != null) SelectionContainer {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Fact("App version", BuildConfig.VERSION_NAME)
                Fact("Address", activeHost.baseUrl)
                Fact("This phone is called", activeHost.deviceName)
                Fact("Passwords are sealed with", if (activeHost.quantumSafe) "ML-KEM-768 + P-256 (post-quantum)" else "P-256 (the computer offers no post-quantum key yet)")
                Fact("The screen is sealed with", "ML-KEM-768 + P-256, new keys every time")
                if (activeHost.tlsCertSha256.isNotBlank()) Fact("Certificate", activeHost.tlsCertSha256)
            }
        }
    }

    removing?.let { h ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text("Remove this computer?") },
            text = { Text("This phone will stop getting its requests and alerts. To use it again you scan the computer's code once more.") },
            confirmButton = { TextButton(onClick = { removing = null; onUnpair(h) }) { Text("Remove", color = ObuntuDanger) } },
            dismissButton = { TextButton(onClick = { removing = null }) { Text("Keep it") } }
        )
    }
}

@Composable
private fun Section(title: String, content: @Composable ColumnScope.() -> Unit) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
        border = BorderStroke(1.dp, ObuntuBorder)
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            content()
        }
    }
}

@Composable
private fun Dot(color: Color) = Surface(color = color, shape = CircleShape, modifier = Modifier.size(8.dp)) {}

@Composable
private fun Can(what: String, on: Boolean) = Row(verticalAlignment = Alignment.CenterVertically) {
    Text(what, Modifier.weight(1f))
    Text(if (on) "On" else "Off", color = if (on) ObuntuOk else ObuntuMuted)
}

@Composable
private fun Fact(name: String, value: String) = Column {
    Text(name, style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
    Text(value, style = MaterialTheme.typography.bodyMedium)
}
