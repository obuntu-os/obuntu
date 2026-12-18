package dev.obuntu.companion.ui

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

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        Text("Pair with Obuntu", style = MaterialTheme.typography.headlineSmall)
        Text(
            "Open Super+Space → Connect → Phone companion → Pair a phone on your Obuntu computer, then scan the QR code.",
            style = MaterialTheme.typography.bodyMedium,
            color = ObuntuMuted
        )

        Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.fillMaxWidth()) {
            Button(onClick = onLaunchQrScanner, modifier = Modifier.weight(1f), enabled = !busy) {
                Text("Scan QR Code")
            }
            if (onCancel != null) {
                OutlinedButton(onClick = onCancel, enabled = !busy) {
                    Text("Cancel")
                }
            }
        }

        OutlinedTextField(
            value = qrInput,
            onValueChange = { qrInput = it },
            label = { Text("QR URI (obp1:// or https://.../pair#...)") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth()
        )

        if (parsedQr != null) {
            Card(colors = CardDefaults.cardColors(containerColor = ObuntuSurface)) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("Computer verified via fingerprint", style = MaterialTheme.typography.labelLarge, color = ObuntuOk)
                    Text("Host: ${parsedQr!!.baseUrl}", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                    Text("Key pin: ${parsedQr!!.identityFingerprint}", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                    if (verifiedUser != null) {
                        Text("Account: $verifiedUser", style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }

            OutlinedTextField(
                value = deviceName,
                onValueChange = { deviceName = it.take(32) },
                label = { Text("Phone name") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth()
            )

            OutlinedTextField(
                value = loginPassword,
                onValueChange = { loginPassword = it },
                label = { Text("Computer login password (${verifiedUser ?: "2FA"})") },
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(
                    keyboardType = KeyboardType.Password,
                    autoCorrectEnabled = false
                ),
                singleLine = true,
                modifier = Modifier.fillMaxWidth()
            )

            Text(
                "Encrypted on this phone with ECDH P-256 + AES-256-GCM for your computer only. Cleared immediately from memory.",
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
                modifier = Modifier.fillMaxWidth()
            ) {
                if (busy) {
                    CircularProgressIndicator(strokeWidth = 2.dp, modifier = Modifier.size(18.dp))
                } else {
                    Text("Pair & Pin TLS Certificate")
                }
            }
        }

        if (errorMsg != null) {
            Text(errorMsg!!, color = ObuntuDanger, style = MaterialTheme.typography.bodyMedium)
        }
        Spacer(modifier = Modifier.height(16.dp))
    }
}
