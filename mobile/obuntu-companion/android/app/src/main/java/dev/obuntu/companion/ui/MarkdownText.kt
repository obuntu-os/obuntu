package dev.obuntu.companion.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import dev.obuntu.companion.model.Markdown
import dev.obuntu.companion.model.MdBlock
import dev.obuntu.companion.model.MdStyle

private fun styled(text: String): AnnotatedString = buildAnnotatedString {
    Markdown.inline(text).forEach { s ->
        when (s.style) {
            MdStyle.PLAIN -> append(s.text)
            MdStyle.BOLD -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(s.text) }
            MdStyle.ITALIC -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { append(s.text) }
            MdStyle.BOLD_ITALIC -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold, fontStyle = FontStyle.Italic)) { append(s.text) }
            MdStyle.CODE -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, fontSize = 0.9.em, color = ObuntuAccent)) { append(s.text) }
            MdStyle.STRIKE -> withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) { append(s.text) }
            MdStyle.LINK -> withLink(LinkAnnotation.Url(s.url, TextLinkStyles(SpanStyle(color = ObuntuAccent, textDecoration = TextDecoration.Underline)))) { append(s.text) }
        }
    }
}

/** An AI's answer the way it was meant: headings, numbered steps, code to copy, tables. */
@Composable
fun MarkdownText(text: String, modifier: Modifier = Modifier) {
    val blocks = remember(text) { Markdown.parse(text) }
    val type = MaterialTheme.typography
    Column(modifier.fillMaxWidth()) {
        blocks.forEachIndexed { i, b ->
            val before = blocks.getOrNull(i - 1)
            val gap = when {
                before == null -> 0.dp
                b is MdBlock.Heading -> 18.dp
                b is MdBlock.Item && before is MdBlock.Item -> 6.dp
                before is MdBlock.Heading -> 6.dp
                else -> 10.dp
            }
            val m = Modifier.padding(top = gap)
            when (b) {
                is MdBlock.Heading -> Text(styled(b.text), m, style = if (b.level <= 2) type.titleLarge else type.titleMedium, fontWeight = FontWeight.SemiBold)
                is MdBlock.Paragraph -> Text(styled(b.text), m, style = type.bodyLarge)
                is MdBlock.Item -> Row(m.padding(start = (b.depth * 20).dp)) {
                    Text(b.marker, Modifier.widthIn(min = 22.dp).padding(end = 6.dp), style = type.bodyLarge, color = ObuntuMuted)
                    Text(styled(b.text), Modifier.weight(1f), style = type.bodyLarge)
                }
                is MdBlock.Quote -> Row(m.height(IntrinsicSize.Min)) {
                    Box(Modifier.width(3.dp).fillMaxHeight().background(ObuntuAccent))
                    Text(styled(b.text), Modifier.padding(start = 12.dp), style = type.bodyLarge, color = ObuntuMuted)
                }
                is MdBlock.Code -> CodeBox(b, m.padding(start = (b.depth * 20).dp), type.bodyMedium)
                is MdBlock.Table -> Table(b, m, type.bodyMedium)
                MdBlock.Rule -> HorizontalDivider(m, color = ObuntuBorder)
            }
        }
    }
}

@Composable
private fun CodeBox(b: MdBlock.Code, modifier: Modifier, style: TextStyle) {
    val clipboard = LocalClipboardManager.current
    var copied by remember(b) { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            kotlinx.coroutines.delay(1600)
            copied = false
        }
    }
    Column(modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(ObuntuBg).border(1.dp, ObuntuBorder, RoundedCornerShape(10.dp))) {
        Row(Modifier.fillMaxWidth().padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Text(b.language.ifEmpty { "Code" }, style = MaterialTheme.typography.bodySmall, color = ObuntuMuted)
            TextButton(onClick = { clipboard.setText(AnnotatedString(b.text)); copied = true }) { Text(if (copied) "Copied" else "Copy") }
        }
        Text(
            b.text, Modifier.horizontalScroll(rememberScrollState()).padding(start = 12.dp, end = 12.dp, bottom = 12.dp),
            style = style, fontFamily = FontFamily.Monospace, softWrap = false
        )
    }
}

@Composable
private fun Table(t: MdBlock.Table, modifier: Modifier, style: TextStyle) {
    val shape = RoundedCornerShape(10.dp)
    Column(modifier.fillMaxWidth().clip(shape).border(1.dp, ObuntuBorder, shape)) {
        t.rows.forEachIndexed { i, r ->
            if (i > 0) HorizontalDivider(color = ObuntuBorder)
            Row(Modifier.fillMaxWidth().background(if (i == 0) ObuntuSurface else ObuntuBg).padding(horizontal = 10.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                r.forEach { Text(styled(it), Modifier.weight(1f), style = style, fontWeight = if (i == 0) FontWeight.SemiBold else FontWeight.Normal) }
            }
        }
    }
}
