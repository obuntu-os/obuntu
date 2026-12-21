package dev.obuntu.companion.ui

import android.content.Intent
import android.provider.Settings
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.model.NativeInfo
import dev.obuntu.companion.model.PairedHost

/**
 * Paired Devices & Settings screen: host management, TLS certificate pin inspection,
 * polkit/lock-screen capability view, and Wireless ADB / DeX quick-connect helper.
 */
@Composable
fun DevicesSettingsScreen(
    hosts: List<PairedHost>,
    activeHost: PairedHost?,
    nativeInfo: NativeInfo?,
    onSelectHost: (PairedHost) -> Unit,
    onPairAnother: () -> Unit,
    onUnpair: (PairedHost) -> Unit,
    onRestartService: () -> Unit
) {
    val context = LocalContext.current
    var showTech by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        Text("Your computers", style = MaterialTheme.typography.titleLarge)

        hosts.forEach { host ->
            val isActive = host.deviceId == activeHost?.deviceId
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
                border = BorderStroke(1.dp, if (isActive) ObuntuAccent else ObuntuBorder)
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        "${host.deviceName}${if (isActive) " (Active)" else ""}",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold
                    )
                    if (showTech) Text("Address: ${host.baseUrl}", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                    if (showTech) Text("Device ID: ${host.deviceId}", style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, color = ObuntuMuted)
                    Text(
                        if (host.quantumSafe) "Passwords: quantum-safe (ML-KEM-768 + P-256)" else "Passwords: P-256 + AES-GCM (the computer offers no post-quantum key yet)",
                        style = MaterialTheme.typography.bodySmall,
                        color = ObuntuMuted
                    )
                    if (showTech && host.tlsSpkiPin.isNotBlank()) {
                        Text("TLS SPKI Pin: ${host.tlsSpkiPin.take(36)}...", style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, color = ObuntuMuted)
                    }
                    if (showTech && host.tlsCertSha256.isNotBlank()) {
                        Text("Leaf SHA-256: ${host.tlsCertSha256.take(24)}...", style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, color = ObuntuMuted)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (!isActive) {
                            Button(onClick = { onSelectHost(host) }) { Text("Connect") }
                        } else {
                            OutlinedButton(onClick = onRestartService) { Text("Reconnect") }
                        }
                        OutlinedButton(
                            onClick = { onUnpair(host) },
                            colors = ButtonDefaults.outlinedButtonColors(contentColor = ObuntuDanger)
                        ) {
                            Text("Unpair")
                        }
                    }
                }
            }
        }

        Button(onClick = onPairAnother, modifier = Modifier.fillMaxWidth()) {
            Text("Pair Another Computer")
        }

        if (nativeInfo != null) {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
                border = BorderStroke(1.dp, ObuntuBorder)
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text("What this phone can answer", style = MaterialTheme.typography.titleMedium)
                    Text("Password and admin requests: ${if (nativeInfo.polkitEnabled) "On" else "Off (turn on in the computer's Phone companion panel)"}", style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
                    Text("While the computer is locked: ${if (nativeInfo.allowWhileLocked) "Yes" else "No"}", style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
                    if (showTech) {
                        Text("Events: ${nativeInfo.ssePath}", style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, color = ObuntuMuted)
                        Text("Card kinds: ${nativeInfo.supportedCardKinds.joinToString(", ")}", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                    }
                }
            }
        }

        TextButton(onClick = { showTech = !showTech }) { Text(if (showTech) "Hide technical details" else "Technical details") }

        // Wireless ADB / Samsung DeX / scrcpy quick-connect helper (advanced)
        if (showTech) Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
            border = BorderStroke(1.dp, ObuntuBorder)
        ) {
            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Wireless ADB & DeX Quick-Connect", style = MaterialTheme.typography.titleMedium)
                Text(
                    "Mirror or control your Android screen or Samsung DeX desktop directly inside Obuntu over your local Wi-Fi or Tailscale network:",
                    style = MaterialTheme.typography.bodySmall,
                    color = ObuntuMuted
                )
                Text(
                    "1. Open Developer options → Wireless debugging.\n" +
                        "2. Tap 'Pair device with pairing code' and note IP:PORT + code.\n" +
                        "3. On Obuntu run: adb pair <ip>:<port> && scrcpy --tcpip=<ip>:<port>\n" +
                        "4. For DeX-style virtual display: scrcpy --new-display=1920x1080",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = ObuntuText
                )
                OutlinedButton(
                    onClick = {
                        runCatching {
                            context.startActivity(Intent(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS))
                        }.onFailure {
                            context.startActivity(Intent(Settings.ACTION_SETTINGS))
                        }
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("Open Developer / Wireless Debugging Settings")
                }
            }
        }
    }
}
