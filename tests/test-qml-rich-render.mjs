#!/usr/bin/env node
// Unit tests for overlay/usr/share/obuntu/quickshell/controls/RichTextRender.js
// Covers Markdown parsing, GFM tables, fenced code + HTML preview, and strict HTML/URL/CSS sanitization.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const jsPath = path.resolve(__dirname, "../overlay/usr/share/obuntu/quickshell/controls/RichTextRender.js");
const src = fs.readFileSync(jsPath, "utf8").replace(/^\.pragma\s+library\s*\n/, "");

const sandbox = {};
vm.createContext(sandbox);
vm.runInContext(
    src + "\nthis.__exports = { escapeHtml, isSafeUrl, isBrowserSafeUrl, sanitizeStyle, sanitizeHtml, buildStandaloneHtmlPreview, renderInline, parseBlocks, plainText, words };",
    sandbox,
    { filename: jsPath }
);
const RT = sandbox.__exports;

let passed = 0;
function test(name, fn) {
    fn();
    passed++;
}

test("safe URL validation blocks javascript:, data:, vbscript: and control-char obfuscation", () => {
    assert.equal(RT.isSafeUrl("https://obuntu.dev/docs"), true);
    assert.equal(RT.isSafeUrl("http://localhost:8080"), true);
    assert.equal(RT.isSafeUrl("file:///tmp/demo.html"), true);
    assert.equal(RT.isSafeUrl("mailto:team@example.com"), true);
    assert.equal(RT.isSafeUrl("javascript:alert(1)"), false);
    assert.equal(RT.isSafeUrl("  java\tscript:alert(1)"), false);
    assert.equal(RT.isSafeUrl("JAVASCRIPT:alert(1)"), false);
    assert.equal(RT.isSafeUrl("data:text/html,<script>alert(1)</script>"), false);
    assert.equal(RT.isSafeUrl("vbscript:msgbox(1)"), false);

    assert.equal(RT.isBrowserSafeUrl("https://example.org"), true);
    assert.equal(RT.isBrowserSafeUrl("file:///tmp/x.html"), true);
    assert.equal(RT.isBrowserSafeUrl("mailto:a@b.c"), false);
    assert.equal(RT.isBrowserSafeUrl("javascript:void(0)"), false);
});

test("sanitizeStyle keeps safe inline styles and strips url()/expression()/javascript:", () => {
    const clean = RT.sanitizeStyle("color: #22d3ee; font-weight: bold; background-image: url(https://evil.test/x); width: expression(alert(1)); padding: 4px");
    assert.match(clean, /color: #22d3ee/);
    assert.match(clean, /font-weight: bold/);
    assert.match(clean, /padding: 4px/);
    assert.doesNotMatch(clean, /url\(/i);
    assert.doesNotMatch(clean, /expression/i);
    assert.doesNotMatch(clean, /background-image/i);
});

test("sanitizeHtml strips scripts, iframes, objects, embeds, event handlers, and javascript: hrefs", () => {
    const evil = `
        <div onclick="alert(1)" style="color: red; background: url(javascript:alert(2))">
            <h2>Hello</h2>
            <script>alert("xss")</script>
            <iframe src="https://evil.test">bad</iframe>
            <object data="x.swf">obj</object>
            <embed src="x.swf"/>
            <a href="javascript:alert(3)" onmouseover="steal()">Bad Link</a>
            <a href="https://obuntu.dev">Good Link</a>
            <p><strong>Bold</strong> and <em>italic</em> and <code>fn()</code></p>
        </div>
    `;
    const safe = RT.sanitizeHtml(evil);
    assert.doesNotMatch(safe, /<script/i);
    assert.doesNotMatch(safe, /alert\(/i);
    assert.doesNotMatch(safe, /<iframe/i);
    assert.doesNotMatch(safe, /<object/i);
    assert.doesNotMatch(safe, /<embed/i);
    assert.doesNotMatch(safe, /onclick/i);
    assert.doesNotMatch(safe, /onmouseover/i);
    assert.doesNotMatch(safe, /javascript:/i);
    assert.match(safe, /<h2>Hello<\/h2>/);
    assert.match(safe, /href="https:\/\/obuntu\.dev"/);
    assert.match(safe, /<strong>Bold<\/strong>/);
    assert.match(safe, /<em>italic<\/em>/);
    assert.match(safe, /<code\b[^>]*>fn\(\)<\/code>/);
});

test("renderInline formats bold, italic, strikethrough, inline code, links, and escapes generics", () => {
    const html = RT.renderInline("Use `Vec<String>` for **fast** *typed* ~~old~~ [docs](https://obuntu.dev) and [bad](javascript:alert(1))");
    assert.match(html, /Vec&lt;String&gt;/);
    assert.match(html, /<b>fast<\/b>/);
    assert.match(html, /<i>typed<\/i>/);
    assert.match(html, /<s>old<\/s>/);
    assert.match(html, /<a href="https:\/\/obuntu\.dev"/);
    assert.doesNotMatch(html, /javascript:/);
});

test("parseBlocks handles headings, lists, blockquotes, hr, tables, code blocks, and HTML blocks", () => {
    const md = [
        "# Title",
        "",
        "Intro with **bold** and <u>underline</u>.",
        "",
        "- First item",
        "- [x] Done task",
        "",
        "1. Step one",
        "2. Step two",
        "",
        "> Quoted *thought*",
        "",
        "---",
        "",
        "| Feature | Status |",
        "| :--- | ---: |",
        "| Markdown | **Ready** |",
        "| HTML | `Safe` |",
        "",
        "```rust",
        "fn main() { println!(\"hi\"); }",
        "```",
        "",
        "```html",
        "<div style=\"color: green\"><b>Hi</b><script>bad()</script></div>",
        "```",
        "",
        "<table><tr><th>A</th></tr><tr><td>1</td></tr></table>"
    ].join("\n");

    const blocks = RT.parseBlocks(md);
    const types = Array.from(blocks, b => b.type);
    assert.deepEqual(types, ["rich", "item", "item", "item", "item", "quote", "hr", "table", "code", "code", "html"]);
    assert.deepEqual(Array.from(blocks.slice(1, 5), b => b.marker), ["•", "☑", "1.", "2."]);
    blocks.splice(1, 4);

    // Rich prose block contains heading, bold, underline
    assert.match(blocks[0].html, /Title/);
    assert.match(blocks[0].html, /<b>bold<\/b>/);
    assert.match(blocks[0].html, /<u>underline<\/u>/);

    // Blockquote
    assert.match(blocks[1].html, /<i>thought<\/i>/);

    // Table
    assert.equal(blocks[3].headers.length, 2);
    assert.deepEqual(Array.from(blocks[3].alignments), ["left", "right"]);
    assert.equal(blocks[3].rows.length, 2);
    assert.match(blocks[3].rows[0][1], /<b>Ready<\/b>/);

    // Rust code block
    assert.equal(blocks[4].lang, "rust");
    assert.equal(blocks[4].isHtml, false);
    assert.match(blocks[4].code, /fn main/);

    // HTML code block with sanitized preview
    assert.equal(blocks[5].lang, "html");
    assert.equal(blocks[5].isHtml, true);
    assert.match(blocks[5].safePreviewHtml, /<b>Hi<\/b>/);
    assert.doesNotMatch(blocks[5].safePreviewHtml, /<script|bad\(/);

    // Raw standalone HTML block
    assert.equal(blocks[6].isComplex, true);
    assert.match(blocks[6].safeHtml, /<table\b/);
    assert.match(blocks[6].safeHtml, /<th\b[^>]*>A<\/th>/);
});

test("numbered steps keep their numbers around nested points and code, and code loses the step's indent", () => {
    const b = RT.parseBlocks("1. **One**:\n   - a\n     more\n     - deep\n\n2. Run:\n   ```bash\n   ls\n     -l\n   ```\n3. Done");
    assert.deepEqual(Array.from(b, x => [x.type, x.depth, x.marker || x.code]), [
        ["item", 0, "1."], ["item", 1, "◦"], ["item", 2, "•"], ["item", 0, "2."], ["code", 1, "ls\n  -l"], ["item", 0, "3."]
    ]);
    assert.match(b[1].html, /a<br\/>more/);
});

test("one-dash tables, every heading size, and a whole answer in a markdown fence", () => {
    assert.deepEqual(Array.from(RT.parseBlocks("| A | B |\n|:-|-:|\n| 1 | x\\|y |")[0].rows[0]), ["1", "x|y"]);
    assert.doesNotMatch(RT.parseBlocks("##### Small")[0].html, /#####/);
    assert.deepEqual(Array.from(RT.parseBlocks("```markdown\n# Hi\n\n- x\n```"), x => x.type), ["rich", "item"]);
});

test("marks only count when they hug the words", () => {
    assert.equal(RT.renderInline("2 * 3 * 4 and snake_case_name"), "2 * 3 * 4 and snake_case_name");
    assert.equal(RT.renderInline("\\*not\\* **a *b* c**"), "*not* <b>a <i>b</i> c</b>");
    assert.equal(RT.renderInline("(*yes*), **no**."), "(<i>yes</i>), <b>no</b>.");
});

test("screen readers get words, not tags", () => {
    assert.equal(RT.words(RT.parseBlocks("**Let AI** fix `it` & <b>go</b>")[0].html), "Let AI fix it & go");
});

test("plainText drops the marks and keeps the words", () => {
    assert.equal(RT.plainText("## Fix\n1. Run `sudo` **now** & go\n\n| A | B |\n|-|-|\n| 1 | 2 |"), "Fix\n1. Run sudo now & go\nA  ·  B\n1  ·  2");
});

test("buildStandaloneHtmlPreview includes strict CSP and strips scripts", () => {
    const doc = RT.buildStandaloneHtmlPreview("<h1>Hi</h1><script>evil()</script>");
    assert.match(doc, /Content-Security-Policy/);
    assert.match(doc, /default-src 'none'/);
    assert.match(doc, /<h1>Hi<\/h1>/);
    assert.doesNotMatch(doc, /<script|evil/);
});

console.log(`qml rich render tests ok (${passed} passed)`);
