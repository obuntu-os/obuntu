package dev.obuntu.companion.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Autorenew
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.ExpandLess
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.GppMaybe
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.RestartAlt
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.model.Finding
import dev.obuntu.companion.model.SecurityArea
import dev.obuntu.companion.model.SecurityReport
import kotlinx.coroutines.launch

private data class Look(val icon: ImageVector, val color: Color, val label: String)

private fun lookOf(state: String): Look = when (state) {
    "action" -> Look(Icons.Outlined.ErrorOutline, ObuntuWarn, "Needs you")
    "auto" -> Look(Icons.Outlined.Autorenew, ObuntuAccent, "Being handled")
    "info" -> Look(Icons.Outlined.Info, ObuntuMuted, "Note")
    else -> Look(Icons.Outlined.CheckCircle, ObuntuOk, "Good")
}

/** "just now", "5 min ago", "3 h ago": how old the report is. */
internal fun ago(then: Long, now: Long): String {
    val s = (now - then).coerceAtLeast(0)
    return when {
        s < 60 -> "just now"
        s < 3600 -> "${s / 60} min ago"
        s < 86_400 -> "${s / 3600} h ago"
        else -> "${s / 86_400} days ago"
    }
}

/**
 * The computer's Security Center on the phone: one answer at the top, then only what needs you, then every check for those
 * who want it. A fix says what it changes first; the computer still asks for the administrator's approval.
 */
@Composable
fun SecurityScreen(
    supported: Boolean,
    tick: Int,
    onLoad: suspend () -> Result<SecurityReport>,
    onFix: suspend (String) -> Result<Unit>,
    onAsk: (Finding) -> Unit
) {
    val scope = rememberCoroutineScope()
    var report by remember { mutableStateOf<SecurityReport?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(false) }
    var confirm by remember { mutableStateOf<Finding?>(null) }

    suspend fun load() {
        loading = true
        onLoad().onSuccess { report = it; error = null }.onFailure { error = it.message ?: "Can't reach your computer right now" }
        loading = false
    }
    LaunchedEffect(tick, supported) { if (supported) load() }

    Column(
        modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Security", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f).semantics { heading() })
            if (supported) IconButton(onClick = { scope.launch { load() } }, enabled = !loading) {
                if (loading) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                else Icon(Icons.Outlined.Refresh, contentDescription = "Check again")
            }
        }
        val r = report
        if (!supported) {
            Text("Update Obuntu on your computer to see its security here.", style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
            return@Column
        }
        if (r == null) {
            Text(error ?: "Checking your computer…", style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
            return@Column
        }

        Hero(r)
        error?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = ObuntuWarn) }

        if (r.needsYou.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                r.needsYou.forEach { f ->
                    NeedsYouCard(f, r, onFix = { confirm = f }, onAsk = { onAsk(f) })
                }
            }
        }

        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("What is checked", style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(ObuntuSurface)) {
                r.areas.forEachIndexed { i, a ->
                    if (i > 0) HorizontalDivider(color = ObuntuBorder, modifier = Modifier.padding(start = 52.dp))
                    AreaRow(a, onAsk)
                }
            }
        }
    }

    confirm?.let { f ->
        AlertDialog(
            onDismissRequest = { confirm = null },
            containerColor = ObuntuSurfaceAlt,
            title = { Text("Fix ${f.title.lowercase()}?") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    f.fix?.changes?.forEach { Bullet(it) }
                    Text("Your computer asks for approval next. You can approve it here.", color = ObuntuMuted, style = MaterialTheme.typography.bodyMedium)
                }
            },
            confirmButton = {
                Button(onClick = {
                    confirm = null
                    scope.launch { onFix(f.id).onFailure { error = it.message }; load() }
                }) { Text("Fix it") }
            },
            dismissButton = { TextButton(onClick = { confirm = null }) { Text("Not now") } }
        )
    }
}

@Composable
private fun Hero(r: SecurityReport) {
    val (icon, color) = when (r.state) {
        "action" -> Icons.Outlined.GppMaybe to ObuntuWarn
        "reboot" -> Icons.Outlined.RestartAlt to ObuntuAccent
        else -> Icons.Outlined.VerifiedUser to ObuntuOk
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        Box(Modifier.size(64.dp).background(color.copy(alpha = 0.14f), CircleShape), contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(34.dp))
        }
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(r.headline, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.SemiBold)
            Text(r.subline, style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
            Text("Checked ${ago(r.checked, System.currentTimeMillis() / 1000)}", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
        }
    }
}

@Composable
private fun NeedsYouCard(f: Finding, r: SecurityReport, onFix: () -> Unit, onAsk: () -> Unit) {
    val mine = r.fixingId == f.id
    val running = mine && r.fixingState == "running"
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(ObuntuSurface).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Text(f.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        if (f.text.isNotBlank()) Text(f.text, style = MaterialTheme.typography.bodyMedium)
        if (f.why.isNotBlank()) Text(f.why, style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
        if (mine && r.fixingState == "failed") {
            Text("The last fix was cancelled or did not finish.", style = MaterialTheme.typography.bodyMedium, color = ObuntuWarn)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 4.dp)) {
            if (f.fix != null && r.canFix) {
                Button(onClick = onFix, enabled = r.fixingState != "running") { Text(if (running) "Fixing…" else "Fix it") }
            }
            OutlinedButton(onClick = onAsk) { Text("Ask AI") }
        }
        if (f.fix != null && !r.canFix) {
            Text("To fix it from here, turn on password prompts for this phone on the computer.", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
        }
    }
}

@Composable
private fun AreaRow(a: SecurityArea, onAsk: (Finding) -> Unit) {
    var open by rememberSaveable(a.id) { mutableStateOf(false) }
    val look = lookOf(a.state)
    Column {
        Row(
            Modifier.fillMaxWidth().clickable(onClickLabel = if (open) "Hide details" else "Show details") { open = !open }.padding(16.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Icon(look.icon, contentDescription = look.label, tint = look.color, modifier = Modifier.size(22.dp))
            Column(Modifier.weight(1f)) {
                Text(a.title, style = MaterialTheme.typography.bodyLarge)
                Text(a.summary, style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
            }
            Icon(if (open) Icons.Outlined.ExpandLess else Icons.Outlined.ExpandMore, contentDescription = null, tint = ObuntuMuted)
        }
        AnimatedVisibility(open) {
            Column(Modifier.padding(start = 52.dp, end = 16.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                a.findings.forEach { FindingDetail(it, onAsk) }
            }
        }
    }
}

@Composable
private fun FindingDetail(f: Finding, onAsk: (Finding) -> Unit) {
    val look = lookOf(f.state)
    var commands by remember(f.id) { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(f.title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f, fill = false))
            if (f.state != "ok") Text(look.label, style = MaterialTheme.typography.bodySmall, color = look.color)
        }
        Text(f.text.ifBlank { f.why }, style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
        // A check that passed needs no technical line ("reboot_required=False")
        if (f.detail.isNotBlank() && f.state != "ok") Text(f.detail, style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
        f.fix?.let { fx ->
            fx.changes.forEach { Bullet(it) }
            if (fx.commands.isNotEmpty()) TextButton(onClick = { commands = !commands }) { Text(if (commands) "Hide commands" else "Show commands") }
            if (commands) Text(fx.commands.joinToString("\n"), style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace)
        }
        if (f.state == "info") TextButton(onClick = { onAsk(f) }) { Text("Ask AI about this") }
    }
}

@Composable
internal fun Bullet(text: String) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("•", color = ObuntuMuted)
        Text(text, style = MaterialTheme.typography.bodyMedium)
    }
}
