package dev.obuntu.companion.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.model.AskAnswer
import dev.obuntu.companion.model.AskPreview
import kotlinx.coroutines.launch

/** What the person asked about: an alert or a security check (or an answer that is already there, by its id). */
data class AskTarget(val key: String = "", val id: Any = "", val title: String = "", val answerId: String = "")

/** Bold, code and headings from the AI's Markdown; everything else as it is. */
internal fun plainMarkdown(text: String): AnnotatedString = buildAnnotatedString {
    text.trim().lines().filterNot { it.trim().startsWith("```") }.forEachIndexed { i, raw ->
        if (i > 0) append("\n")
        val heading = raw.trimStart().startsWith("#")
        val line = if (heading) raw.trimStart().trimStart('#').trim() else raw.replace(Regex("^(\\s*)[-*] "), "$1• ")
        var rest = line
        val bold = SpanStyle(fontWeight = FontWeight.SemiBold)
        fun part(s: String) {
            var r = s
            while (true) {
                val m = Regex("\\*\\*(.+?)\\*\\*|`([^`]+)`").find(r) ?: break
                append(r.substring(0, m.range.first))
                if (m.groupValues[1].isNotEmpty()) withStyle(bold) { append(m.groupValues[1]) }
                else withStyle(SpanStyle(fontFamily = FontFamily.Monospace)) { append(m.groupValues[2]) }
                r = r.substring(m.range.last + 1)
            }
            append(r)
        }
        if (heading) { withStyle(bold) { append(rest.replace("**", "")) }; rest = "" } else part(rest)
    }
}

/**
 * Ask the computer's AI. First: where the question goes and, on request, exactly what is in it. Only "Ask" sends it.
 * Then the answer, which also arrives as a notification when the app is closed.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AskSheet(
    target: AskTarget,
    answers: List<AskAnswer>,
    onPreview: suspend (String, Any) -> Result<AskPreview>,
    onSend: suspend (String) -> Result<Unit>,
    onClose: () -> Unit
) {
    val scope = rememberCoroutineScope()
    var preview by remember(target) { mutableStateOf<AskPreview?>(null) }
    var askId by remember(target) { mutableStateOf(target.answerId) }
    var error by remember(target) { mutableStateOf<String?>(null) }
    var showText by remember(target) { mutableStateOf(false) }
    var sending by remember(target) { mutableStateOf(false) }

    LaunchedEffect(target) {
        if (target.answerId.isEmpty()) onPreview(target.key, target.id).onSuccess { preview = it }.onFailure { error = it.message ?: "Can't reach your computer" }
    }

    ModalBottomSheet(onDismissRequest = onClose, containerColor = ObuntuSurfaceAlt, contentColor = ObuntuText,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding().padding(start = 20.dp, end = 20.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            val answer = answers.firstOrNull { it.id == askId && askId.isNotEmpty() }
            val p = preview
            Text(answer?.title?.removePrefix("Fix: ") ?: target.title.ifBlank { "Ask AI" }, style = MaterialTheme.typography.titleLarge)
            when {
                answer != null && answer.state == "thinking" || (askId.isNotEmpty() && answer == null && error == null) -> {
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        Text("Your computer is working on it. You can close this: the answer comes as a notification.", style = MaterialTheme.typography.bodyMedium)
                    }
                }
                answer != null -> {
                    SelectionContainer { Text(plainMarkdown(answer.text), style = MaterialTheme.typography.bodyLarge) }
                    Text("Written by AI. Check a step before you follow it.", style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
                }
                error != null -> Text(error!!, style = MaterialTheme.typography.bodyMedium, color = ObuntuWarn)
                p == null -> CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                else -> {
                    Text(p.note, style = MaterialTheme.typography.bodyLarge)
                    if (p.ready) Text("Names, addresses and passwords are hidden first.", style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
                    TextButton(onClick = { showText = !showText }) { Text(if (showText) "Hide what is sent" else "See what is sent") }
                    if (showText) SelectionContainer {
                        Text(p.text, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, color = ObuntuMuted)
                    }
                    if (p.ready) Button(
                        onClick = {
                            sending = true
                            scope.launch {
                                onSend(p.id).onSuccess { askId = p.id }.onFailure { error = it.message ?: "Could not ask" }
                                sending = false
                            }
                        },
                        enabled = !sending, modifier = Modifier.fillMaxWidth()
                    ) { Text(if (p.local) "Ask" else "Send and ask") }
                }
            }
        }
    }
}
