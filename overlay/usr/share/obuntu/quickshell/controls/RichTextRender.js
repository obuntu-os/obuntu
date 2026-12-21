.pragma library

// Shared Markdown & safe HTML renderer for Obuntu AI messages (Quickshell Qt6 Text.RichText).
// Pure JS (no QML globals) so it can be unit-tested directly under Node.js as well as Qt6 QML.

const SAFE_TAGS = {
    p: true, br: true, hr: true, div: true, span: true,
    b: true, strong: true, i: true, em: true, u: true,
    s: true, del: true, strike: true, sub: true, sup: true,
    small: true, mark: true, code: true, pre: true, blockquote: true,
    h1: true, h2: true, h3: true, h4: true, h5: true, h6: true,
    ul: true, ol: true, li: true, dl: true, dt: true, dd: true,
    table: true, thead: true, tbody: true, tfoot: true, tr: true, th: true, td: true,
    a: true, caption: true, details: true, summary: true
};

const VOID_TAGS = { br: true, hr: true };

const SAFE_CSS_PROPS = {
    "color": true,
    "background-color": true,
    "font-weight": true,
    "font-style": true,
    "text-decoration": true,
    "text-align": true,
    "font-size": true,
    "font-family": true,
    "padding": true,
    "padding-left": true,
    "padding-right": true,
    "padding-top": true,
    "padding-bottom": true,
    "margin": true,
    "margin-top": true,
    "margin-bottom": true,
    "margin-left": true,
    "margin-right": true,
    "border": true,
    "border-top": true,
    "border-bottom": true,
    "border-left": true,
    "border-right": true,
    "border-color": true,
    "white-space": true,
    "vertical-align": true
};

const BLOCK_HTML_START = /^<(?:!doctype|html|head|body|div|section|article|header|footer|nav|main|aside|figure|figcaption|table|thead|tbody|tfoot|tr|ul|ol|dl|blockquote|pre|h[1-6]|p|hr|details|summary|style|script|iframe|object|embed)\b/i;

function defaultPalette(p) {
    p = p || {};
    return {
        fg: p.fg || "#edf2f7",
        muted: p.muted || "#8b98ad",
        accent: p.accent || "#3b6dff",
        bg: p.bg || "#0b0e14",
        surface: p.surface || "#141a24",
        border: p.border || "#263145",
        codeBg: p.codeBg || p.surface || "#141a24",
        linkColor: p.linkColor || p.accent || "#3b6dff",
        font: p.font || "Inter",
        mono: p.mono || "JetBrains Mono",
        textSize: p.textSize || 13,
        monoSize: p.monoSize || 12
    };
}

function escapeHtml(s) {
    return String(s == null ? "" : s)
        .replace(/&/g, "&amp;")
        .replace(/</g, "&lt;")
        .replace(/>/g, "&gt;")
        .replace(/"/g, "&quot;")
        .replace(/'/g, "&#39;");
}

function unescapeBasicEntities(s) {
    return String(s || "")
        .replace(/&quot;/gi, "\"")
        .replace(/&#39;|&apos;/gi, "'")
        .replace(/&lt;/gi, "<")
        .replace(/&gt;/gi, ">")
        .replace(/&amp;/gi, "&");
}

function isSafeUrl(url) {
    if (!url) return false;
    const cleaned = unescapeBasicEntities(String(url))
        .replace(/[\u0000-\u001f\u007f\s]+/g, "");
    return /^(?:https?:\/\/|file:\/\/|mailto:)/i.test(cleaned);
}

function isBrowserSafeUrl(url) {
    if (!url) return false;
    const cleaned = unescapeBasicEntities(String(url))
        .replace(/[\u0000-\u001f\u007f\s]+/g, "");
    return /^(?:https?:\/\/|file:\/\/)/i.test(cleaned);
}

function sanitizeStyle(styleStr) {
    if (!styleStr) return "";
    const parts = String(styleStr).split(";");
    const kept = [];
    for (let i = 0; i < parts.length; i++) {
        const decl = parts[i].trim();
        if (!decl) continue;
        const colon = decl.indexOf(":");
        if (colon <= 0) continue;
        const prop = decl.slice(0, colon).trim().toLowerCase();
        const val = decl.slice(colon + 1).trim();
        if (!SAFE_CSS_PROPS[prop]) continue;
        if (/(?:url\s*\(|expression\s*\(|javascript:|vbscript:|data:|@import|behavior\s*:|[<>\\])/i.test(val)) {
            continue;
        }
        kept.push(prop + ": " + val.replace(/"/g, "'"));
    }
    return kept.join("; ");
}

function stripDangerousContainers(html) {
    let out = String(html || "");
    // Strip HTML comments
    out = out.replace(/<!--[\s\S]*?-->/g, "");
    // Strip dangerous container tags along with their entire inner content (repeat to catch nested tricks)
    const containerRx = /<(script|style|iframe|object|embed|applet|noscript|template|form|textarea|select|svg|math)\b[^>]*>[\s\S]*?<\/\1\s*>/gi;
    let prev;
    let guard = 0;
    do {
        prev = out;
        out = out.replace(containerRx, "");
        guard++;
    } while (out !== prev && guard < 6);
    // Also strip unclosed / self-closing dangerous tags & head/meta/link/base/input/button
    out = out.replace(/<\/?(?:script|style|iframe|object|embed|applet|noscript|template|form|input|button|textarea|select|meta|link|base|svg|math|head|!doctype|html|body)\b[^>]*>/gi, "");
    return out;
}

function sanitizeTagAttributes(tag, attrStr, pal) {
    const outAttrs = [];
    let hasStyle = false;
    let styleVal = "";
    const attrRx = /([a-zA-Z_:][a-zA-Z0-9_.:-]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
    let m;
    while ((m = attrRx.exec(attrStr || "")) !== null) {
        const name = m[1].toLowerCase();
        const rawVal = m[2] !== undefined ? m[2] : (m[3] !== undefined ? m[3] : (m[4] !== undefined ? m[4] : ""));
        // Never allow event handlers or dangerous attributes
        if (name.indexOf("on") === 0 || name === "srcdoc" || name === "formaction" || name === "xlink:href" || name === "src") {
            continue;
        }
        if (name === "href" && tag === "a") {
            if (isSafeUrl(rawVal)) {
                outAttrs.push("href=\"" + escapeHtml(unescapeBasicEntities(rawVal).trim()) + "\"");
            }
        } else if ((name === "colspan" || name === "rowspan") && (tag === "td" || tag === "th")) {
            if (/^\d{1,2}$/.test(rawVal.trim())) {
                outAttrs.push(name + "=\"" + rawVal.trim() + "\"");
            }
        } else if (name === "align" && (tag === "td" || tag === "th" || tag === "p" || tag === "div" || /^h[1-6]$/.test(tag))) {
            const al = rawVal.trim().toLowerCase();
            if (al === "left" || al === "right" || al === "center" || al === "justify") {
                outAttrs.push("align=\"" + al + "\"");
            }
        } else if (name === "style") {
            const clean = sanitizeStyle(unescapeBasicEntities(rawVal));
            if (clean) {
                styleVal = clean;
                hasStyle = true;
            }
        }
    }

    // Inject subtle theme-consistent defaults for readability in Qt6 RichText
    let defaultStyle = "";
    if (tag === "a") {
        defaultStyle = "color: " + pal.linkColor + "; text-decoration: underline";
    } else if (tag === "code") {
        defaultStyle = "font-family: '" + pal.mono + "'; background-color: " + pal.codeBg + "; padding: 1px 4px";
    } else if (tag === "pre") {
        defaultStyle = "font-family: '" + pal.mono + "'; background-color: " + pal.codeBg + "; padding: 8px; white-space: pre-wrap";
    } else if (tag === "blockquote") {
        defaultStyle = "color: " + pal.muted + "; margin-left: 10px; padding-left: 8px";
    } else if (tag === "table") {
        defaultStyle = "border-collapse: collapse; margin-top: 4px; margin-bottom: 4px";
    } else if (tag === "th") {
        defaultStyle = "background-color: " + pal.surface + "; border: 1px solid " + pal.border + "; padding: 4px 8px; font-weight: 600";
    } else if (tag === "td") {
        defaultStyle = "border: 1px solid " + pal.border + "; padding: 4px 8px";
    } else if (tag === "mark") {
        defaultStyle = "background-color: " + pal.accent + "; color: " + pal.bg;
    }

    const mergedStyle = defaultStyle && hasStyle ? (defaultStyle + "; " + styleVal) : (hasStyle ? styleVal : defaultStyle);
    if (mergedStyle) {
        outAttrs.push("style=\"" + mergedStyle + "\"");
    }
    return outAttrs.length ? (" " + outAttrs.join(" ")) : "";
}

function sanitizeHtml(raw, palette) {
    const pal = defaultPalette(palette);
    let src = stripDangerousContainers(raw);
    // Replace remaining HTML tags through the allowlist
    const tagRx = /<(\/?)([a-zA-Z][a-zA-Z0-9-]*)(\s[^>]*?)?(\/?)>/g;
    let out = "";
    let last = 0;
    let m;
    while ((m = tagRx.exec(src)) !== null) {
        if (m.index > last) {
            // Preserve existing safe entities in text nodes while preventing stray raw `<`
            out += src.slice(last, m.index).replace(/</g, "&lt;");
        }
        const closing = m[1] === "/";
        const tag = m[2].toLowerCase();
        const attrs = m[3] || "";
        const selfClose = m[4] === "/";
        if (SAFE_TAGS[tag]) {
            if (closing) {
                if (!VOID_TAGS[tag]) out += "</" + tag + ">";
            } else if (VOID_TAGS[tag]) {
                out += "<" + tag + "/>";
            } else {
                const cleanAttrs = sanitizeTagAttributes(tag, attrs, pal);
                out += "<" + tag + cleanAttrs + (selfClose ? "/>" : ">");
            }
        }
        last = tagRx.lastIndex;
    }
    if (last < src.length) {
        out += src.slice(last).replace(/</g, "&lt;");
    }
    return out.trim();
}

function buildStandaloneHtmlPreview(rawHtml, palette) {
    const pal = defaultPalette(palette);
    const body = sanitizeHtml(rawHtml, pal);
    return "<!DOCTYPE html>\n"
        + "<html lang=\"en\">\n<head>\n"
        + "<meta charset=\"utf-8\">\n"
        + "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n"
        + "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src https: data:;\">\n"
        + "<title>Obuntu AI HTML Preview</title>\n"
        + "<style>\n"
        + "body { margin: 24px auto; max-width: 860px; padding: 0 20px; background: " + pal.bg + "; color: " + pal.fg + "; "
        + "font-family: '" + pal.font + "', system-ui, sans-serif; font-size: 14px; line-height: 1.6; }\n"
        + "a { color: " + pal.linkColor + "; }\n"
        + "code, pre { font-family: '" + pal.mono + "', monospace; background: " + pal.surface + "; border-radius: 6px; }\n"
        + "code { padding: 2px 5px; } pre { padding: 12px; overflow-x: auto; border: 1px solid " + pal.border + "; }\n"
        + "table { border-collapse: collapse; width: 100%; margin: 12px 0; }\n"
        + "th, td { border: 1px solid " + pal.border + "; padding: 8px 10px; text-align: left; }\n"
        + "th { background: " + pal.surface + "; }\n"
        + "blockquote { border-left: 3px solid " + pal.accent + "; margin: 10px 0; padding: 4px 12px; color: " + pal.muted + "; }\n"
        + "hr { border: none; border-top: 1px solid " + pal.border + "; margin: 16px 0; }\n"
        + "</style>\n</head>\n<body>\n"
        + body + "\n</body>\n</html>\n";
}

function renderInline(text, palette) {
    const pal = defaultPalette(palette);
    let s = stripDangerousContainers(String(text || ""));
    const tokens = [];
    function stash(html) {
        const idx = tokens.length;
        tokens.push(html);
        return "\u0001T" + idx + "T\u0001";
    }

    // 1. Protect inline code spans `...`
    s = s.replace(/`([^`\n]+)`/g, function (_, code) {
        return stash(
            "<span style=\"font-family: '" + pal.mono + "'; font-size: " + pal.monoSize + "px; background-color: " + pal.codeBg + ";\">&nbsp;"
            + escapeHtml(code) + "&nbsp;</span>"
        );
    });

    // 2. Protect safe inline HTML tags (e.g. <b>, <i>, <u>, <br>, <a href="...">, <span style="...">)
    s = s.replace(/<(\/?)([a-zA-Z][a-zA-Z0-9-]*)(\s[^>]*?)?(\/?)>/g, function (full, slash, tagName, attrs, selfClose) {
        const tag = tagName.toLowerCase();
        if (!SAFE_TAGS[tag]) return full; // unknown tags (like Vec<String>) stay as literal text and get escaped below
        if (slash === "/") {
            return VOID_TAGS[tag] ? "" : stash("</" + tag + ">");
        }
        if (VOID_TAGS[tag]) {
            return stash("<" + tag + "/>");
        }
        const cleanAttrs = sanitizeTagAttributes(tag, attrs || "", pal);
        return stash("<" + tag + cleanAttrs + (selfClose === "/" ? "/>" : ">"));
    });

    // 3. Escape remaining raw HTML characters
    s = escapeHtml(s);

    // 4. Markdown links [label](url)
    s = s.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, function (_, label, rawUrl) {
        const url = unescapeBasicEntities(rawUrl);
        if (!isSafeUrl(url)) {
            return label;
        }
        return stash(
            "<a href=\"" + escapeHtml(url) + "\" style=\"color: " + pal.linkColor + "; text-decoration: underline;\">"
            + label + "</a>"
        );
    });

    // 5. Bare https:// or http:// autolinks
    s = s.replace(/(^|[\s(])((?:https?:\/\/)[^\s)<]+)/g, function (_, lead, rawUrl) {
        let url = rawUrl;
        let trail = "";
        while (/[.,;:!?]$/.test(url)) {
            trail = url.slice(-1) + trail;
            url = url.slice(0, -1);
        }
        if (!isSafeUrl(url)) return lead + rawUrl;
        return lead + stash(
            "<a href=\"" + escapeHtml(unescapeBasicEntities(url)) + "\" style=\"color: " + pal.linkColor + "; text-decoration: underline;\">"
            + url + "</a>"
        ) + trail;
    });

    // 6. Emphasis & strikethrough
    s = s.replace(/\*\*\*([^*\n]+)\*\*\*/g, "<b><i>$1</i></b>");
    s = s.replace(/\*\*([^*\n]+)\*\*/g, "<b>$1</b>");
    s = s.replace(/(^|[\s(>])__([^_\n]+)__(?=[\s.,;:!?<)]|$)/g, "$1<b>$2</b>");
    s = s.replace(/~~([^~\n]+)~~/g, "<s>$1</s>");
    s = s.replace(/(^|[\s(>])\*([^*\n]+)\*(?=[\s.,;:!?<)]|$)/g, "$1<i>$2</i>");
    s = s.replace(/(^|[\s(>])_([^_\n]+)_(?=[\s.,;:!?<)]|$)/g, "$1<i>$2</i>");

    // 7. Restore protected tokens
    s = s.replace(/\u0001T(\d+)T\u0001/g, function (_, idx) {
        return tokens[parseInt(idx, 10)] || "";
    });
    return s;
}

function isTableSeparator(line) {
    const t = line.trim();
    if (t.indexOf("|") < 0) return false;
    const stripped = t.replace(/^\|/, "").replace(/\|$/, "");
    const cells = stripped.split("|");
    if (!cells.length) return false;
    for (let i = 0; i < cells.length; i++) {
        if (!/^\s*:?-{2,}:?\s*$/.test(cells[i])) return false;
    }
    return true;
}

function splitTableRow(line) {
    let t = line.trim();
    if (t.charAt(0) === "|") t = t.slice(1);
    if (t.charAt(t.length - 1) === "|") t = t.slice(0, -1);
    return t.split("|").map(function (c) { return c.trim(); });
}

function parseAlignments(sepLine) {
    return splitTableRow(sepLine).map(function (c) {
        const left = c.charAt(0) === ":";
        const right = c.charAt(c.length - 1) === ":";
        if (left && right) return "center";
        if (right) return "right";
        return "left";
    });
}

function isHorizontalRule(line) {
    return /^\s*(?:[-*_]\s*){3,}$/.test(line);
}

function looksLikeBlockHtml(line) {
    const t = line.trim();
    if (!BLOCK_HTML_START.test(t)) return false;
    // Must contain a closing '>' so prose like "<div is a tag" isn't treated as HTML
    return t.indexOf(">") > 1;
}

function parseBlocks(text, palette) {
    const pal = defaultPalette(palette);
    const lines = String(text == null ? "" : text).replace(/\r\n?/g, "\n").split("\n");
    const blocks = [];
    let richParts = [];

    function flushRich() {
        if (!richParts.length) return;
        blocks.push({ type: "rich", html: richParts.join("") });
        richParts = [];
    }

    let i = 0;
    while (i < lines.length) {
        const line = lines[i];
        const trimmed = line.trim();

        // Skip blank lines
        if (!trimmed) {
            i++;
            continue;
        }

        // 1. Fenced code block (``` or ~~~)
        const fenceMatch = line.match(/^\s*(`{3,}|~{3,})\s*([a-zA-Z0-9_+#.-]*)\s*$/);
        if (fenceMatch) {
            flushRich();
            const fenceChar = fenceMatch[1].charAt(0);
            const fenceLen = fenceMatch[1].length;
            const lang = (fenceMatch[2] || "").toLowerCase();
            const codeLines = [];
            i++;
            while (i < lines.length) {
                const closeRx = fenceChar === "`" ? /^\s*`{3,}\s*$/ : /^\s*~{3,}\s*$/;
                if (closeRx.test(lines[i]) && lines[i].trim().length >= fenceLen) {
                    i++;
                    break;
                }
                codeLines.push(lines[i]);
                i++;
            }
            const code = codeLines.join("\n");
            const isHtml = lang === "html" || lang === "htm";
            blocks.push({
                type: "code",
                lang: lang,
                code: code,
                isHtml: isHtml,
                safePreviewHtml: isHtml ? sanitizeHtml(code, pal) : ""
            });
            continue;
        }

        // 2. Standalone HTML block
        if (looksLikeBlockHtml(line)) {
            flushRich();
            const htmlLines = [line];
            const openTagMatch = trimmed.match(/^<([a-zA-Z][a-zA-Z0-9-]*)\b/);
            const rootTag = openTagMatch ? openTagMatch[1].toLowerCase() : "";
            const closeTagRx = rootTag ? new RegExp("</" + rootTag + "\\s*>", "i") : null;
            const singleLineClosed = VOID_TAGS[rootTag] || /\/>\s*$/.test(trimmed) || (closeTagRx && closeTagRx.test(trimmed));
            i++;
            if (!singleLineClosed) {
                while (i < lines.length) {
                    const cur = lines[i];
                    if (!cur.trim() && htmlLines.length > 0 && closeTagRx && closeTagRx.test(htmlLines.join("\n"))) {
                        break;
                    }
                    htmlLines.push(cur);
                    i++;
                    if (closeTagRx && closeTagRx.test(cur)) {
                        break;
                    }
                }
            }
            const rawHtml = htmlLines.join("\n");
            const safeHtml = sanitizeHtml(rawHtml, pal);
            if (safeHtml) {
                blocks.push({
                    type: "html",
                    raw: rawHtml,
                    safeHtml: safeHtml,
                    isComplex: /<(?:table|div|section|article|ul|ol|h[1-4]|blockquote|details)\b/i.test(rawHtml) || htmlLines.length > 2
                });
            }
            continue;
        }

        // 3. Horizontal rule
        if (isHorizontalRule(line)) {
            flushRich();
            blocks.push({ type: "hr" });
            i++;
            continue;
        }

        // 4. GFM table
        if (trimmed.indexOf("|") >= 0 && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
            flushRich();
            const headers = splitTableRow(lines[i]).map(function (c) { return renderInline(c, pal); });
            const alignments = parseAlignments(lines[i + 1]);
            const rows = [];
            i += 2;
            while (i < lines.length && lines[i].trim() && lines[i].indexOf("|") >= 0) {
                const cells = splitTableRow(lines[i]).map(function (c) { return renderInline(c, pal); });
                while (cells.length < headers.length) cells.push("");
                rows.push(cells.slice(0, headers.length));
                i++;
            }
            blocks.push({ type: "table", headers: headers, alignments: alignments, rows: rows });
            continue;
        }

        // 5. Blockquote (> ...)
        if (/^\s*>\s?/.test(line)) {
            flushRich();
            const qLines = [];
            while (i < lines.length && /^\s*>\s?/.test(lines[i])) {
                qLines.push(lines[i].replace(/^\s*>\s?/, ""));
                i++;
            }
            const qHtml = qLines.map(function (l) {
                return l.trim() ? renderInline(l, pal) : "";
            }).join("<br/>");
            blocks.push({ type: "quote", html: qHtml });
            continue;
        }

        // 6. Heading (# .. ####)
        const headMatch = line.match(/^\s*(#{1,4})\s+(.+?)\s*#*\s*$/);
        if (headMatch) {
            const lvl = headMatch[1].length;
            const sz = lvl === 1 ? pal.textSize + 5 : (lvl === 2 ? pal.textSize + 3 : (lvl === 3 ? pal.textSize + 1 : pal.textSize));
            const topM = richParts.length ? 8 : 0;
            richParts.push(
                "<p style=\"margin-top: " + topM + "px; margin-bottom: 4px; font-size: " + sz + "px; font-weight: 600; color: " + pal.fg + ";\">"
                + renderInline(headMatch[2], pal) + "</p>"
            );
            i++;
            continue;
        }

        // 7. Bullet / task list
        if (/^\s*[-*+]\s+/.test(line)) {
            const items = [];
            while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
                let itemText = lines[i].replace(/^\s*[-*+]\s+/, "");
                const taskM = itemText.match(/^\[([ xX])\]\s+(.*)$/);
                if (taskM) {
                    const checked = taskM[1].toLowerCase() === "x";
                    itemText = (checked ? "☑ " : "☐ ") + taskM[2];
                }
                items.push("<li style=\"margin-bottom: 2px;\">" + renderInline(itemText, pal) + "</li>");
                i++;
            }
            richParts.push("<ul style=\"margin-top: 3px; margin-bottom: 6px; margin-left: 18px;\">" + items.join("") + "</ul>");
            continue;
        }

        // 8. Ordered list
        if (/^\s*\d+[.)]\s+/.test(line)) {
            const items = [];
            while (i < lines.length && /^\s*\d+[.)]\s+/.test(lines[i])) {
                const itemText = lines[i].replace(/^\s*\d+[.)]\s+/, "");
                items.push("<li style=\"margin-bottom: 2px;\">" + renderInline(itemText, pal) + "</li>");
                i++;
            }
            richParts.push("<ol style=\"margin-top: 3px; margin-bottom: 6px; margin-left: 20px;\">" + items.join("") + "</ol>");
            continue;
        }

        // 9. Paragraph (consume consecutive plain lines until next block start)
        const pLines = [];
        while (i < lines.length) {
            const cur = lines[i];
            if (!cur.trim()) break;
            if (/^\s*(`{3,}|~{3,})/.test(cur)) break;
            if (looksLikeBlockHtml(cur)) break;
            if (isHorizontalRule(cur)) break;
            if (/^\s*#{1,4}\s+/.test(cur)) break;
            if (/^\s*>\s?/.test(cur)) break;
            if (/^\s*[-*+]\s+/.test(cur)) break;
            if (/^\s*\d+[.)]\s+/.test(cur)) break;
            if (cur.indexOf("|") >= 0 && i + 1 < lines.length && isTableSeparator(lines[i + 1])) break;
            pLines.push(renderInline(cur, pal));
            i++;
        }
        if (pLines.length) {
            const topM = richParts.length ? 4 : 0;
            richParts.push("<p style=\"margin-top: " + topM + "px; margin-bottom: 4px;\">" + pLines.join("<br/>") + "</p>");
        } else {
            i++;
        }
    }

    flushRich();
    return blocks;
}
