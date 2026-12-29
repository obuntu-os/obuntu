package dev.obuntu.companion.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.model.AiFix
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Which fix belongs to which answer, so closing the sheet does not lose it. */
internal object AiFixes {
    val of = mutableMapOf<String, String>()
}

/**
 * Let AI fix it: the steps first, then approve (with the fingerprint), then what the computer found. [onOp] sends one
 * operation (start, show, approve, answer, retry, undo, upstream, post) with the job's id and, for approve and post, the hash of
 * exactly what is on screen.
 */
@Composable
fun AiFixPanel(answerId: String, canFix: Boolean, fixId: String = "", onOp: suspend (String, String, String) -> Result<AiFix>) {
    val scope = rememberCoroutineScope()
    val savedId = AiFixes.of[answerId] ?: fixId.takeIf { it.isNotEmpty() }
    var job by remember(answerId) { mutableStateOf<AiFix?>(null) }
    var error by remember(answerId) { mutableStateOf("") }
    var busy by remember(answerId) { mutableStateOf(false) }
    var showPatch by remember(answerId) { mutableStateOf(false) }

    suspend fun send(op: String, id: String, extra: String = "") {
        onOp(op, id, extra).onSuccess { job = it; AiFixes.of[answerId] = it.id; error = "" }.onFailure { error = it.message ?: "Can't reach your computer" }
    }

    fun press(op: String, extra: String = "") {
        busy = true
        scope.launch {
            send(op, if (op == "start") answerId else job?.id.orEmpty(), extra)
            busy = false
        }
    }
    LaunchedEffect(answerId, savedId) { savedId?.let { if (job == null) send("show", it) } }
    LaunchedEffect(job?.id, job?.working) {
        while (job?.working == true) {
            delay(2_000)
            if (!busy) send("show", job!!.id)
        }
    }
    if (!canFix && job == null && savedId == null) return

    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        HorizontalDivider(color = ObuntuBorder)
        val j = job
        if (j == null) {
            Text("It shows you each step first. Nothing changes until you approve.", style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
            if (error.isNotEmpty()) Text(error, color = ObuntuWarn)
            if (savedId == null) Main("Let AI fix it", !busy) { press("start") }
            return@Column
        }
        val up = j.upstream
        val good = j.stage == "fixed" && !j.working
        if (j.working) Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            Text(j.says())
        } else if (j.says().isNotEmpty()) Text(j.says(), fontWeight = FontWeight.SemiBold, color = if (good) ObuntuOk else if (j.stage == "not_fixed") ObuntuWarn else ObuntuText)
        if (j.cause.isNotEmpty() && j.stage in setOf("plan", "advice")) Text(j.cause)
        if (j.stage == "advice") MarkdownText(j.advice)
        listOf(j.error, error).filter { it.isNotEmpty() }.forEach { Text(it, color = ObuntuWarn) }

        if (j.stage == "plan") {
            j.steps.forEachIndexed { i, s ->
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text("${i + 1}. ${s.title}", fontWeight = FontWeight.SemiBold)
                    if (s.why.isNotEmpty()) Text(s.why, style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
                    listOf(s.note, s.command).filter { it.isNotEmpty() }.joinToString("\n").takeIf { it.isNotEmpty() }?.let { Mono(it) }
                    Text(
                        (if (s.undo) "Can be undone." else "Nothing to undo afterwards.") + (if (s.root) " Asks for your password." else ""),
                        style = MaterialTheme.typography.bodySmall, color = ObuntuMuted
                    )
                }
            }
            Main("Approve and fix", !busy) { press("approve", j.hash) }
        }
        if (j.working || busy || up?.state == "draft") Unit else {
            if (j.stage == "ask") {
                Main("Yes, it's gone", true) { press("answer", "gone") }
                Second("No, still there") { press("answer", "still") }
            }
            if (j.canRetry) Main("Try something else", true) { press("retry") }
            if (j.canUndo && j.stage != "ask") Second("Undo") { press("undo") }
            if (j.canUpstream && up?.state != "posted") Second("Fix it for everyone") { press("upstream") }
        }

        if (up != null) {
            if (up.error.isNotEmpty()) Text(up.error, color = ObuntuWarn)
            if (up.state == "draft") {
                Text("This would be public on github.com/${up.repo}, from your GitHub account, as a draft pull request:", color = ObuntuWarn)
                Text(up.title, fontWeight = FontWeight.SemiBold)
                MarkdownText(up.body)
                TextButton(onClick = { showPatch = !showPatch }) { Text((if (showPatch) "Hide" else "Show") + " every changed line (${up.files} " + (if (up.files == 1) "file)" else "files)")) }
                if (showPatch) Mono(up.patch)
                Main("Post it", !busy) { press("post", up.hash) }
            }
            if (up.state == "posted") {
                val uri = LocalUriHandler.current
                Text("Sent.", color = ObuntuOk, fontWeight = FontWeight.SemiBold)
                if (up.url.startsWith("https://github.com/")) TextButton(onClick = { runCatching { uri.openUri(up.url) } }) { Text("Open the pull request") }
            }
        }
    }
}

@Composable
private fun Main(text: String, on: Boolean, act: () -> Unit) = Button(onClick = act, enabled = on, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(text) }

@Composable
private fun Second(text: String, act: () -> Unit) = OutlinedButton(onClick = act, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(text) }

@Composable
private fun Mono(text: String) = Text(
    text,
    Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).background(ObuntuBg).border(1.dp, ObuntuBorder, RoundedCornerShape(8.dp)).horizontalScroll(rememberScrollState()).padding(10.dp),
    style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, softWrap = false
)
