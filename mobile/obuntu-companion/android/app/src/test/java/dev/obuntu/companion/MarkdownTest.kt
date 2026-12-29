package dev.obuntu.companion

import dev.obuntu.companion.model.Markdown
import dev.obuntu.companion.model.MdBlock
import dev.obuntu.companion.model.MdSpan
import dev.obuntu.companion.model.MdStyle
import org.junit.Assert.assertEquals
import org.junit.Test

class MarkdownTest {
    @Test
    fun numberedStepsKeepTheirNumbersAroundWhatIsInsideThem() {
        val b = Markdown.parse("## Fix\n1. **Open** it:\n   - Settings\n     more words\n\n2. Run:\n   ```bash\n   sudo apt update\n     two\n   ```\n3. Done")
        assertEquals(
            listOf(
                MdBlock.Heading(2, "Fix"), MdBlock.Item(0, "1.", "**Open** it:"), MdBlock.Item(1, "•", "Settings\nmore words"),
                MdBlock.Item(0, "2.", "Run:"), MdBlock.Code("bash", "sudo apt update\n  two", 1), MdBlock.Item(0, "3.", "Done")
            ), b
        )
    }

    @Test
    fun tablesQuotesRulesAndTicks() {
        val b = Markdown.parse("| A | B |\n|---|:-:|\n| 1 | `x` |\n| 2 |\n\n> be **careful**\n> now\n\n---\n- [x] yes\n- [ ] no")
        assertEquals(
            listOf(
                MdBlock.Table(listOf(listOf("A", "B"), listOf("1", "`x`"), listOf("2", ""))), MdBlock.Quote("be **careful**\nnow"), MdBlock.Rule,
                MdBlock.Item(0, "☑", "yes"), MdBlock.Item(0, "☐", "no")
            ), b
        )
    }

    @Test
    fun aWholeAnswerInAFenceIsNotCode() =
        assertEquals(listOf(MdBlock.Heading(1, "Hi"), MdBlock.Paragraph("text")), Markdown.parse("```markdown\n# Hi\n\ntext\n```"))

    @Test
    fun inlineStyles() {
        assertEquals(
            listOf(
                MdSpan("Run ", MdStyle.PLAIN), MdSpan("a*b*c", MdStyle.CODE), MdSpan(", ", MdStyle.PLAIN), MdSpan("now ", MdStyle.BOLD), MdSpan("x", MdStyle.CODE),
                MdSpan(" and ", MdStyle.PLAIN), MdSpan("soft", MdStyle.ITALIC), MdSpan(" snake_case_name 2 * 3 * 4 *", MdStyle.PLAIN)
            ),
            Markdown.inline("Run `a*b*c`, **now `x`** and *soft* snake_case_name 2 * 3 * 4 \\*")
        )
        assertEquals(
            listOf(MdSpan("See ", MdStyle.PLAIN), MdSpan("docs", MdStyle.LINK, "https://a.b/c"), MdSpan(" or ", MdStyle.PLAIN), MdSpan("https://x.y/z", MdStyle.LINK, "https://x.y/z"), MdSpan(".", MdStyle.PLAIN)),
            Markdown.inline("See [docs](https://a.b/c) or https://x.y/z.")
        )
        // Only web links open: anything else stays text
        assertEquals(listOf(MdSpan("[a](javascript:x)", MdStyle.PLAIN)), Markdown.inline("[a](javascript:x)"))
    }

    @Test
    fun notificationsGetTheWordsOnly() =
        assertEquals("Fix\n1. Run sudo now\n  • ok", Markdown.plain("### Fix\n1. Run `sudo` **now**\n   - ok"))
}
