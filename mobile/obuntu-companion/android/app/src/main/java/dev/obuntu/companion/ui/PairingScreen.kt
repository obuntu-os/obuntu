package dev.obuntu.companion.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material3.Icon
import androidx.compose.material3.TextButton
import androidx.compose.ui.Alignment
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.model.PairedHost
import dev.obuntu.companion.model.QrPairingPayload
import dev.obuntu.companion.net.CompanionApi
import kotlinx.coroutines.launch
import java.util.UUID

/**
 * QR Pairing + 2FA computer login password screen.
 * Accepts both native `obp1://pair?...` deep links and existing `https://host:port/pair#t=...&k=...` QRs.
 */
@Composable
fun PairingScreen(
    initialQrText: String,
    onLaunchQrScanner: () -> Unit,
    onPaired: (PairedHost) -> Unit,
    onCancel: (() -> Unit)? = null
) {
    val scope = rememberCoroutineScope()
    var qrInput by remember(initialQrText) { mutableStateOf(initialQrText) }
    var parsedQr by remember(initialQrText) { mutableStateOf(QrPairingPayload.parse(initialQrText)) }
    var verifiedUser by remember { mutableStateOf<String?>(null) }
    var deviceName by remember { mutableStateOf((android.os.Build.MODEL ?: "").take(32).ifBlank { "Android Phone" }) }
    var loginPassword by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var errorMsg by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(qrInput) {
        val parsed = QrPairingPayload.parse(qrInput)
        parsedQr = parsed
        verifiedUser = null
        errorMsg = null
        if (parsed != null) {
            busy = true
            runCatching { CompanionApi.fetchPairKey(parsed) }
                .onSuccess { pk -> verifiedUser = pk.user.ifBlank { "your computer account" } }
                .onFailure { e -> errorMsg = e.message ?: "Could not verify computer key" }
            busy = false
        }
    }

    var showManual by remember { mutableStateOf(initialQrText.isNotBlank() && parsedQr == null) }
    var showDetails by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.safeDrawing)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)
    ) {
        if (onCancel != null) {
            TextButton(onClick = onCancel, enabled = !busy, contentPadding = PaddingValues(0.dp)) { Text("‹ Back") }
        } else {
            Spacer(Modifier.height(24.dp))
        }
        Icon(
            Icons.Default.Computer,
            contentDescription = null,
            tint = ObuntuAccent,
            modifier = Modifier.size(44.dp)
        )

        if (parsedQr == null) {
            // ---- step 1: scan
            Text("Connect to your computer", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
            Text(
                "Answer your computer's password and permission requests from this phone.",
                style = MaterialTheme.typography.bodyLarge,
                color = ObuntuMuted
            )
            Button(
                onClick = onLaunchQrScanner,
                enabled = !busy,
                modifier = Modifier.fillMaxWidth().height(56.dp)
            ) {
                Icon(Icons.Default.QrCodeScanner, contentDescription = null)
                Spacer(Modifier.width(10.dp))
                Text("Scan the code", style = MaterialTheme.typography.titleMedium)
            }
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
                border = BorderStroke(1.dp, ObuntuBorder)
            ) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("How to get the code", style = MaterialTheme.typography.titleMedium)
                    StepRow(1, "On your computer press Super+Space")
                    StepRow(2, "Open Connect → Phone companion")
                    StepRow(3, "Click Pair a phone, then scan it here")
                }
            }
            TextButton(onClick = { showManual = !showManual }, modifier = Modifier.align(Alignment.CenterHorizontally)) {
                Text(if (showManual) "Hide" else "Can't scan? Type the link instead")
            }
            if (showManual) {
                OutlinedTextField(
                    value = qrInput,
                    onValueChange = { qrInput = it.trim() },
                    label = { Text("Pairing link") },
                    placeholder = { Text("https://…/pair#…") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
            }
        } else {
            // ---- step 2: confirm with the computer password
            Text("Confirm it's you", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
                border = BorderStroke(1.dp, ObuntuBorder)
            ) {
                Row(modifier = Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (verifiedUser != null) {
                        Icon(Icons.Default.CheckCircle, contentDescription = null, tint = ObuntuOk)
                    } else if (busy) {
                        CircularProgressIndicator(strokeWidth = 2.dp, modifier = Modifier.size(22.dp))
                    } else {
                        Icon(Icons.Default.ErrorOutline, contentDescription = null, tint = ObuntuDanger)
                    }
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(
                            when {
                                verifiedUser != null -> "Computer found"
                                busy -> "Looking for your computer…"
                                else -> "Can't reach your computer"
                            },
                            style = MaterialTheme.typography.titleMedium
                        )
                        Text(
                            if (verifiedUser != null) "Account: $verifiedUser"
                            else "Make sure this phone is on the same Wi-Fi as the computer, or Tailscale is on.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = ObuntuMuted
                        )
                    }
                }
            }

            OutlinedTextField(
                value = loginPassword,
                onValueChange = { loginPassword = it },
                label = { Text("Computer password") },
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
                singleLine = true,
                enabled = verifiedUser != null && !busy,
                modifier = Modifier.fillMaxWidth()
            )
            Text(
                "Sent end-to-end encrypted to your computer only, and never stored on this phone.",
                style = MaterialTheme.typography.bodySmall,
                color = ObuntuMuted
            )

            Button(
                onClick = {
                    val qr = parsedQr ?: return@Button
                    val pwChars = loginPassword.toCharArray()
                    loginPassword = ""
                    errorMsg = null
                    busy = true
                    scope.launch {
                        try {
                            val alias = "obuntu_dev_${UUID.randomUUID().toString().take(12)}"
                            val host = CompanionApi.pairDevice(qr, deviceName, pwChars, alias)
                            onPaired(host)
                        } catch (e: Exception) {
                            errorMsg = e.message ?: "Pairing failed"
                        } finally {
                            pwChars.fill('\u0000')
                            busy = false
                        }
                    }
                },
                enabled = !busy && verifiedUser != null && loginPassword.isNotEmpty(),
                modifier = Modifier.fillMaxWidth().height(56.dp)
            ) {
                if (busy) CircularProgressIndicator(strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
                else Text("Connect", style = MaterialTheme.typography.titleMedium)
            }

            TextButton(onClick = { showDetails = !showDetails }) {
                Text(if (showDetails) "Hide details" else "Details")
            }
            if (showDetails) {
                OutlinedTextField(
                    value = deviceName,
                    onValueChange = { deviceName = it.take(32) },
                    label = { Text("Name this phone") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
                Text("Computer: ${parsedQr!!.baseUrl}", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                Text("Security key: ${parsedQr!!.identityFingerprint}", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
            }
            TextButton(onClick = { qrInput = ""; showManual = false }, enabled = !busy) { Text("Scan a different code") }
        }

        if (errorMsg != null) {
            Text(errorMsg!!, color = ObuntuDanger, style = MaterialTheme.typography.bodyMedium)
        }
        Spacer(modifier = Modifier.height(16.dp))
    }
}

@Composable
private fun StepRow(n: Int, text: String) {
    Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(
            modifier = Modifier.size(28.dp).background(ObuntuSurfaceAlt, CircleShape),
            contentAlignment = Alignment.Center
        ) { Text("$n", style = MaterialTheme.typography.labelLarge, color = ObuntuAccent) }
        Text(text, style = MaterialTheme.typography.bodyMedium, color = ObuntuText, modifier = Modifier.padding(top = 4.dp))
    }
}
