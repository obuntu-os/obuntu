package dev.obuntu.companion.model

/** The parts of an AI's Markdown answer, in order. Text inside them still carries bold, code and links ([inline]). */
sealed interface MdBlock {
    data class Heading(val level: Int, val text: String) : MdBlock
    data class Paragraph(val text: String) : MdBlock
    /** One list entry: [depth] 0 is the outermost, [marker] is "•", "3." or a tick box. */
    data class Item(val depth: Int, val marker: String, val text: String) : MdBlock
    data class Code(val language: String, val text: String, val depth: Int = 0) : MdBlock
    data class Quote(val text: String) : MdBlock
    data class Table(val rows: List<List<String>>) : MdBlock
    data object Rule : MdBlock
}

enum class MdStyle { PLAIN, BOLD, ITALIC, BOLD_ITALIC, CODE, STRIKE, LINK }
data class MdSpan(val text: String, val style: MdStyle, val url: String = "")

object Markdown {
    private val fence = Regex("^(\\s*)(`{3,}|~{3,})\\s*([\\w+#.-]*).*$")
    private val heading = Regex("^\\s{0,3}(#{1,6})\\s+(.+?)\\s*#*\\s*$")
    private val bullet = Regex("^(\\s*)[-*+•]\\s+(.*)$")
    private val number = Regex("^(\\s*)(\\d{1,3})[.)]\\s+(.*)$")
    private val rule = Regex("^\\s*([-*_])(\\s*\\1){2,}\\s*$")
    private val divider = Regex("^\\s*\\|?\\s*:?-+:?\\s*(\\|\\s*:?-+:?\\s*)*\\|?\\s*$")
    private val tick = Regex("^\\[([ xX])]\\s+(.*)$")

    fun parse(answer: String): List<MdBlock> {
        val lines = unwrap(answer.replace("\r\n", "\n").replace("\t", "    ").trim('\n')).lines()
        val out = mutableListOf<MdBlock>()
        val para = mutableListOf<String>()
        val depths = mutableListOf<Int>()                 // how far in each open list level starts
        fun flush() {
            if (para.isNotEmpty()) out += MdBlock.Paragraph(para.joinToString("\n"))
            para.clear()
        }

        fun depthOf(indent: Int): Int {
            while (depths.isNotEmpty() && indent < depths.last()) depths.removeAt(depths.lastIndex)
            if (depths.isEmpty() || indent > depths.last() + 1) depths += indent
            return depths.lastIndex
        }

        var i = 0
        while (i < lines.size) {
            val line = lines[i++]
            val f = fence.find(line)
            if (f != null) {
                flush()
                val inset = f.groupValues[1].length
                val mark = f.groupValues[2]
                val code = mutableListOf<String>()
                while (i < lines.size) {
                    val l = lines[i++]
                    val t = l.trim()
                    if (t.length >= mark.length && t.all { it == mark[0] }) break
                    code += l.drop(l.takeWhile { it == ' ' }.length.coerceAtMost(inset))
                }
                out += MdBlock.Code(f.groupValues[3], code.joinToString("\n").trimEnd(), if (inset > 0) depths.size else 0)
                continue
            }
            if (line.isBlank()) {
                flush()
                continue
            }
            val h = heading.find(line)
            if (h != null) {
                flush(); depths.clear()
                out += MdBlock.Heading(h.groupValues[1].length, h.groupValues[2])
                continue
            }
            if (rule.matches(line)) {
                flush(); depths.clear()
                out += MdBlock.Rule
                continue
            }
            val b = bullet.find(line)
            val n = if (b == null) number.find(line) else null
            if (b != null || n != null) {
                flush()
                val depth = depthOf((b ?: n!!).groupValues[1].length)
                val t = b?.groupValues?.get(2)?.let { tick.find(it) }
                out += when {
                    t != null -> MdBlock.Item(depth, if (t.groupValues[1] == " ") "☐" else "☑", t.groupValues[2])
                    b != null -> MdBlock.Item(depth, "•", b.groupValues[2])
                    else -> MdBlock.Item(depth, n!!.groupValues[2] + ".", n.groupValues[3])
                }
                continue
            }
            if (line.contains('|') && i < lines.size && lines[i].contains('|') && divider.matches(lines[i])) {
                flush()
                val rows = mutableListOf(cells(line))
                i++
                while (i < lines.size && lines[i].contains('|')) rows += cells(lines[i++])
                val wide = rows[0].size
                out += MdBlock.Table(rows.map { r -> List(wide) { r.getOrElse(it) { "" } } })
                continue
            }
            if (line.trimStart().startsWith(">")) {
                flush()
                val q = mutableListOf(line)
                while (i < lines.size && lines[i].trimStart().startsWith(">")) q += lines[i++]
                out += MdBlock.Quote(q.joinToString("\n") { it.trimStart().removePrefix(">").trim() }.trim())
                continue
            }
            // A further line of the list entry above it belongs to that entry, not to a new paragraph
            val last = out.lastOrNull()
            if (line.startsWith("  ") && para.isEmpty() && depths.isNotEmpty() && last is MdBlock.Item) {
                out[out.lastIndex] = last.copy(text = last.text + "\n" + line.trim())
                continue
            }
            if (!line.startsWith(" ")) depths.clear()
            para += line.trim()
        }
        flush()
        return out
    }

    /** Small models often wrap the whole answer in one ```markdown fence. */
    private fun unwrap(s: String): String {
        val m = Regex("^\\s*```(?:markdown|md)\\s*\\n([\\s\\S]*?)\\n?```\\s*$").find(s) ?: return s
        return m.groupValues[1]
    }

    private fun cells(line: String): List<String> =
        line.trim().removePrefix("|").removeSuffix("|").split(Regex("(?<!\\\\)\\|")).map { it.trim().replace("\\|", "|") }

    private val marks = Regex(
        "(`+)(.+?)\\1(?!`)" +                                                     // 1,2 code
            "|\\[([^\\]]+)]\\((https?://[^)\\s]+)\\)" +                           // 3,4 link
            "|(https?://[^\\s<>)\\]]*[^\\s<>)\\].,;:!?'\"])" +                    // 5 bare link
            "|\\*\\*\\*(\\S(?:.*?\\S)?)\\*\\*\\*" +                               // 6 both
            "|\\*\\*(\\S(?:.*?\\S)?)\\*\\*|(?<!\\w)__(\\S(?:.*?\\S)?)__(?!\\w)" + // 7,8 bold
            "|~~(\\S(?:.*?\\S)?)~~" +                                             // 9 strike
            "|(?<![\\w*])\\*([^\\s*](?:[^*\\n]*[^\\s*])?)\\*(?![\\w*])" +         // 10 italic
            "|(?<!\\w)_([^\\s_](?:[^_\\n]*[^\\s_])?)_(?!\\w)" +                   // 11 italic
            "|\\\\([\\\\`*_{}\\[\\]()#+.!|>~-])"                                  // 12 escaped
    )

    fun inline(text: String, inside: MdStyle = MdStyle.PLAIN): List<MdSpan> {
        val out = mutableListOf<MdSpan>()
        fun put(s: String, style: MdStyle, url: String = "") {
            if (s.isEmpty()) return
            val last = out.lastOrNull()
            if (last != null && last.style == style && last.url == url) out[out.lastIndex] = last.copy(text = last.text + s) else out += MdSpan(s, style, url)
        }
        var at = 0
        for (m in marks.findAll(text)) {
            put(text.substring(at, m.range.first), inside)
            val g = m.groupValues
            when {
                g[2].isNotEmpty() -> put(g[2].let { if (it.length > 2 && it.startsWith(' ') && it.endsWith(' ')) it.trim() else it }, MdStyle.CODE)
                g[4].isNotEmpty() -> put(g[3].replace("**", "").replace("`", ""), MdStyle.LINK, g[4])
                g[5].isNotEmpty() -> put(g[5], MdStyle.LINK, g[5])
                g[6].isNotEmpty() -> out += inline(g[6], MdStyle.BOLD_ITALIC)
                g[7].isNotEmpty() -> out += inline(g[7], if (inside == MdStyle.ITALIC) MdStyle.BOLD_ITALIC else MdStyle.BOLD)
                g[8].isNotEmpty() -> out += inline(g[8], if (inside == MdStyle.ITALIC) MdStyle.BOLD_ITALIC else MdStyle.BOLD)
                g[9].isNotEmpty() -> put(g[9], MdStyle.STRIKE)
                g[10].isNotEmpty() -> out += inline(g[10], if (inside == MdStyle.BOLD) MdStyle.BOLD_ITALIC else MdStyle.ITALIC)
                g[11].isNotEmpty() -> out += inline(g[11], if (inside == MdStyle.BOLD) MdStyle.BOLD_ITALIC else MdStyle.ITALIC)
                g[12].isNotEmpty() -> put(g[12], inside)
            }
            at = m.range.last + 1
        }
        put(text.substring(at), inside)
        return out
    }

    /** For a notification, which can't show any of it: the same words without the marks. */
    fun plain(answer: String): String = parse(answer).joinToString("\n") { b ->
        fun t(s: String) = inline(s).joinToString("") { it.text }
        when (b) {
            is MdBlock.Heading -> t(b.text)
            is MdBlock.Paragraph -> t(b.text)
            is MdBlock.Item -> "  ".repeat(b.depth) + b.marker + " " + t(b.text)
            is MdBlock.Code -> b.text
            is MdBlock.Quote -> t(b.text)
            is MdBlock.Table -> b.rows.joinToString("\n") { r -> r.joinToString("  ·  ") { t(it) } }
            MdBlock.Rule -> ""
        }
    }.trim()
}
