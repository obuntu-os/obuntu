package dev.obuntu.companion.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import dev.obuntu.companion.model.CompanionCard
import dev.obuntu.companion.model.ConnectionStatus
import dev.obuntu.companion.model.NativeInfo
import dev.obuntu.companion.security.BiometricGate
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Live Prompts & Root Auth screen.
 * Handles `system-auth` (polkit / sudo root password), `usb-auth`, `os-permission`,
 * `access` (scoped permissions), `approval`/`plain`, and `password`/`secret` cards.
 */
@Composable
fun PromptsScreen(
    activity: FragmentActivity,
    status: ConnectionStatus,
    statusDetail: String,
    nativeInfo: NativeInfo?,
    card: CompanionCard?,
    onAnswer: suspend (CompanionCard, String, List<String>?, String?) -> Result<Unit>,
    onSendPassword: suspend (CompanionCard, CharArray) -> Result<Unit>,
    onRefresh: () -> Unit
) {
    val scope = rememberCoroutineScope()
    var feedback by remember(card?.id) { mutableStateOf<String?>(null) }
    var sending by remember(card?.id) { mutableStateOf(false) }
    // Anti-tapjacking guard: primary action unlocks 900ms after a new card appears.
    var guardElapsed by remember(card?.id) { mutableStateOf(false) }
    var passwordText by remember(card?.id) { mutableStateOf("") }
    var rememberAlways by remember(card?.id) { mutableStateOf(false) }
    val selectedScopes = remember(card?.id) {
        mutableStateMapOf<String, Boolean>().apply {
            card?.scopes?.forEach { put(it.id, it.checked) }
        }
    }

    LaunchedEffect(card?.id) {
        guardElapsed = false
        if (card != null) {
            delay(900L)
            guardElapsed = true
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        ConnectionBanner(status = status, detail = statusDetail, nativeInfo = nativeInfo, onRefresh = onRefresh)

        if (card == null) {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
                border = BorderStroke(1.dp, ObuntuBorder)
            ) {
                Column(modifier = Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Nothing to approve", style = MaterialTheme.typography.titleMedium)
                    Text(
                        "When your computer needs your password or your OK, it shows up here and as a notification. You can answer here or at the computer — whichever is first.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = ObuntuMuted
                    )
                }
            }
            return@Column
        }

        val borderColor = when {
            card.kind == "system-auth" -> ObuntuWarn
            card.kind == "usb-auth" -> ObuntuAccent
            else -> ObuntuBorder
        }

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
            border = BorderStroke(1.5.dp, borderColor)
        ) {
            Column(modifier = Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    text = card.displayTitle,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = if (card.isOsPrompt) ObuntuWarn else ObuntuText
                )
                Text(card.summary, style = MaterialTheme.typography.bodyLarge)

                if (card.program.isNotBlank()) FactRow("Asked by", card.program)
                if (card.account.isNotBlank()) FactRow("Account", card.account)
                if (card.actionId.isNotBlank()) FactRow("Action", card.actionId)
                if (card.reason.isNotBlank()) FactRow("Reason", card.reason)
                if (card.agentReason.isNotBlank()) FactRow("Details", card.agentReason)
                card.details.forEach { FactRow(it.label, it.value) }

                if (card.warn.isNotBlank()) {
                    Text(card.warn, color = ObuntuDanger, style = MaterialTheme.typography.bodyMedium)
                }
                if (card.notice.isNotBlank()) {
                    Text(card.notice, color = ObuntuWarn, style = MaterialTheme.typography.bodyMedium)
                }

                // Scoped access checkboxes
                if (card.kind == "access") {
                    card.scopes.forEach { s ->
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Checkbox(
                                checked = selectedScopes[s.id] == true,
                                onCheckedChange = { selectedScopes[s.id] = it }
                            )
                            Column {
                                Text(s.label, style = MaterialTheme.typography.bodyMedium)
                                if (s.detail.isNotBlank()) {
                                    Text(s.detail, style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                                }
                            }
                        }
                    }
                    if (card.canRemember) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Checkbox(checked = rememberAlways, onCheckedChange = { rememberAlways = it })
                            Text("Always allow this app", style = MaterialTheme.typography.bodyMedium)
                        }
                    } else if (card.rememberNote.isNotBlank()) {
                        Text(card.rememberNote, style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                    }
                }

                // Password entry for system-auth (polkit / sudo) and secret / password cards
                if (card.isPasswordCard) {
                    val pwLabel = if (card.kind == "system-auth") {
                        "Password for ${card.account.ifBlank { "administrator" }}"
                    } else {
                        "Password for ${card.label.ifBlank { "this request" }}"
                    }
                    OutlinedTextField(
                        value = passwordText,
                        onValueChange = { passwordText = it },
                        label = { Text(pwLabel) },
                        visualTransformation = PasswordVisualTransformation(),
                        keyboardOptions = KeyboardOptions(
                            keyboardType = KeyboardType.Password,
                            autoCorrectEnabled = false
                        ),
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Text(
                        "End-to-end encrypted (ECDH P-256 + AES-256-GCM, AAD-bound to this prompt). Never stored on this phone. Screen lock stays locked.",
                        style = MaterialTheme.typography.bodySmall,
                        color = ObuntuMuted
                    )
                }

                Spacer(modifier = Modifier.height(4.dp))

                Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.fillMaxWidth()) {
                    if (card.isPasswordCard) {
                        Button(
                            onClick = {
                                val chars = passwordText.toCharArray()
                                passwordText = ""
                                scope.launch {
                                    sending = true
                                    feedback = null
                                    try {
                                        if (BiometricGate.isAvailable(activity)) {
                                            val bio = BiometricGate.authenticate(
                                                activity,
                                                title = card.displayTitle,
                                                subtitle = "Verify your identity before sending encrypted credentials"
                                            )
                                            if (bio.isFailure) {
                                                feedback = bio.exceptionOrNull()?.message ?: "Biometric check cancelled"
                                                return@launch
                                            }
                                        }
                                        val res = onSendPassword(card, chars)
                                        if (res.isFailure) {
                                            feedback = res.exceptionOrNull()?.message ?: "Failed to send password"
                                        }
                                    } finally {
                                        chars.fill('\u0000')
                                        sending = false
                                    }
                                }
                            },
                            enabled = guardElapsed && !sending && passwordText.isNotEmpty(),
                            modifier = Modifier.weight(1f)
                        ) {
                            Text(if (card.kind == "system-auth") "Authenticate" else "Send Privately")
                        }
                    } else {
                        val approveLabel = when {
                            card.allowLabel.isNotBlank() -> card.allowLabel
                            card.kind == "usb-auth" || card.kind == "access" -> "Allow"
                            else -> "Approve"
                        }
                        Button(
                            onClick = {
                                scope.launch {
                                    sending = true
                                    feedback = null
                                    try {
                                        if (card.requiresBiometric && BiometricGate.isAvailable(activity)) {
                                            val bio = BiometricGate.authenticate(
                                                activity,
                                                title = card.displayTitle,
                                                subtitle = "Confirm before approving sensitive request"
                                            )
                                            if (bio.isFailure) {
                                                feedback = bio.exceptionOrNull()?.message ?: "Biometric check cancelled"
                                                return@launch
                                            }
                                        }
                                        val scopesArg = if (card.kind == "access") {
                                            selectedScopes.filterValues { it }.keys.toList()
                                        } else null
                                        val remArg = if (card.kind == "access") {
                                            if (rememberAlways) "always" else "once"
                                        } else null
                                        val res = onAnswer(card, "approve", scopesArg, remArg)
                                        if (res.isFailure) {
                                            feedback = res.exceptionOrNull()?.message ?: "Could not send answer"
                                        }
                                    } finally {
                                        sending = false
                                    }
                                }
                            },
                            enabled = guardElapsed && !sending,
                            modifier = Modifier.weight(1f)
                        ) {
                            Text(approveLabel)
                        }
                    }

                    val denyLabel = when {
                        card.denyLabel.isNotBlank() -> card.denyLabel
                        card.kind == "system-auth" -> "Cancel"
                        card.kind == "usb-auth" -> "Block"
                        else -> "Deny"
                    }
                    OutlinedButton(
                        onClick = {
                            passwordText = ""
                            scope.launch {
                                sending = true
                                feedback = null
                                val res = onAnswer(card, "deny", null, null)
                                if (res.isFailure) feedback = res.exceptionOrNull()?.message
                                sending = false
                            }
                        },
                        enabled = !sending,
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = ObuntuDanger)
                    ) {
                        Text(denyLabel)
                    }
                }

                if (!card.isOsPrompt) {
                    OutlinedButton(
                        onClick = {
                            passwordText = ""
                            scope.launch {
                                sending = true
                                val res = onAnswer(card, "abort", null, null)
                                if (res.isFailure) feedback = res.exceptionOrNull()?.message
                                sending = false
                            }
                        },
                        enabled = !sending,
                        modifier = Modifier.fillMaxWidth(),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = ObuntuDanger)
                    ) {
                        Text("Stop Action")
                    }
                }

                if (feedback != null) {
                    Text(feedback!!, color = ObuntuDanger, style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
    }
}

@Composable
private fun ConnectionBanner(
    status: ConnectionStatus,
    detail: String,
    nativeInfo: NativeInfo?,
    onRefresh: () -> Unit
) {
    val dotColor = when (status) {
        ConnectionStatus.CONNECTED -> ObuntuOk
        ConnectionStatus.CONNECTING -> ObuntuWarn
        else -> ObuntuDanger
    }
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
        border = BorderStroke(1.dp, ObuntuBorder)
    ) {
        Row(
            modifier = Modifier.padding(14.dp).fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    when (status) {
                        ConnectionStatus.CONNECTED -> "Connected to your computer"
                        ConnectionStatus.CONNECTING -> "Connecting…"
                        else -> "Not connected"
                    },
                    color = dotColor, fontWeight = FontWeight.SemiBold
                )
                Text(detail, style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                if (nativeInfo != null && !nativeInfo.promptsActive && nativeInfo.promptsReason.isNotBlank()) {
                    Text(nativeInfo.promptsReason, style = MaterialTheme.typography.bodySmall, color = ObuntuWarn)
                }
            }
            OutlinedButton(onClick = onRefresh) {
                Text("Refresh")
            }
        }
    }
}

@Composable
private fun FactRow(label: String, value: String) {
    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("$label:", style = MaterialTheme.typography.labelMedium, color = ObuntuMuted)
        Text(value, style = MaterialTheme.typography.bodyMedium)
    }
}
