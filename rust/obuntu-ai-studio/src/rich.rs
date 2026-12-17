//! Pure-Rust Markdown & safe HTML parser/sanitizer for Obuntu AI Studio.
//!
//! Zero external dependencies beyond `std`. Produces structured [`Block`] and
//! [`InlineSpan`] trees that GPUI renders natively with crisp typography,
//! tables, blockquotes, code cards, and sanitized HTML previews.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        spans: Vec<InlineSpan>,
    },
    Paragraph(Vec<InlineSpan>),
    BulletList(Vec<Vec<InlineSpan>>),
    OrderedList(Vec<(usize, Vec<InlineSpan>)>),
    Blockquote(Vec<Vec<InlineSpan>>),
    Table {
        headers: Vec<Vec<InlineSpan>>,
        alignments: Vec<TableAlign>,
        rows: Vec<Vec<Vec<InlineSpan>>>,
    },
    CodeBlock {
        lang: String,
        code: String,
        is_html: bool,
    },
    HtmlBlock {
        raw: String,
        sanitized: String,
        blocks: Vec<Block>,
        is_complex: bool,
    },
    HorizontalRule,
}

const DANGEROUS_CONTAINERS: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "applet", "noscript", "template", "form",
    "textarea", "select", "svg", "math",
];

const SAFE_TAGS: &[&str] = &[
    "p", "br", "hr", "div", "span", "b", "strong", "i", "em", "u", "s", "del", "strike", "sub",
    "sup", "small", "mark", "code", "pre", "blockquote", "h1", "h2", "h3", "h4", "h5", "h6", "ul",
    "ol", "li", "dl", "dt", "dd", "table", "thead", "tbody", "tfoot", "tr", "th", "td", "a",
    "caption", "details", "summary",
];

const VOID_TAGS: &[&str] = &["br", "hr"];

const BLOCK_HTML_PREFIXES: &[&str] = &[
    "<!doctype", "<html", "<head", "<body", "<div", "<section", "<article", "<header", "<footer",
    "<nav", "<main", "<aside", "<figure", "<table", "<thead", "<tbody", "<tr", "<ul", "<ol",
    "<dl", "<blockquote", "<pre", "<h1", "<h2", "<h3", "<h4", "<h5", "<h6", "<p", "<hr",
    "<details", "<summary", "<script", "<style", "<iframe", "<object", "<embed",
];

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(rel_end) = s[i..].find(';') {
                let end = i + rel_end;
                let ent = &s[i + 1..end];
                let decoded = match ent {
                    "amp" | "AMP" => Some("&".to_string()),
                    "lt" | "LT" => Some("<".to_string()),
                    "gt" | "GT" => Some(">".to_string()),
                    "quot" | "QUOT" => Some("\"".to_string()),
                    "apos" => Some("'".to_string()),
                    "nbsp" => Some(" ".to_string()),
                    "mdash" => Some("—".to_string()),
                    "ndash" => Some("–".to_string()),
                    "hellip" => Some("…".to_string()),
                    e if e.starts_with("#x") || e.starts_with("#X") => {
                        u32::from_str_radix(&e[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    }
                    e if e.starts_with('#') => e[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string()),
                    _ => None,
                };
                if let Some(d) = decoded {
                    out.push_str(&d);
                    i = end + 1;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Returns `true` if the URL uses an allowed safe scheme (`https://`, `http://`, `file://`, `mailto:`).
pub fn is_safe_url(raw: &str) -> bool {
    let decoded = decode_entities(raw);
    let compact: String = decoded
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    let lower = compact.to_ascii_lowercase();
    lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("file://")
        || lower.starts_with("mailto:")
}

pub fn is_browser_safe_url(raw: &str) -> bool {
    let decoded = decode_entities(raw);
    let compact: String = decoded
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    let lower = compact.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("file://")
}

fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Remove dangerous HTML container tags (`<script>`, `<iframe>`, `<object>`, `<embed>`, etc.)
/// together with their inner contents.
pub fn strip_dangerous_containers(input: &str) -> String {
    let mut cur = strip_comments(input);
    for _ in 0..4 {
        let lower = cur.to_ascii_lowercase();
        let mut out = String::with_capacity(cur.len());
        let mut i = 0;
        let mut changed = false;
        while i < cur.len() {
            if let Some(rel) = lower[i..].find('<') {
                let lt = i + rel;
                out.push_str(&cur[i..lt]);
                let after = &lower[lt + 1..];
                let closing = after.starts_with('/');
                let name_start = if closing { 1 } else { 0 };
                let name_rest = &after[name_start..];
                let name_len = name_rest
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'!')
                    .count();
                let tag_name = &name_rest[..name_len];
                let boundary_ok = name_rest
                    .as_bytes()
                    .get(name_len)
                    .map(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/'))
                    .unwrap_or(false);

                if boundary_ok && DANGEROUS_CONTAINERS.contains(&tag_name) {
                    changed = true;
                    if let Some(gt_rel) = lower[lt..].find('>') {
                        let tag_end = lt + gt_rel + 1;
                        let self_closed = lower[lt..tag_end].trim_end().ends_with("/>");
                        if closing || self_closed {
                            i = tag_end;
                            continue;
                        }
                        let close_pat = format!("</{tag_name}");
                        if let Some(close_rel) = lower[tag_end..].find(&close_pat) {
                            let close_pos = tag_end + close_rel;
                            if let Some(close_gt) = lower[close_pos..].find('>') {
                                i = close_pos + close_gt + 1;
                                continue;
                            }
                        }
                        i = cur.len();
                        continue;
                    }
                }
                out.push('<');
                i = lt + 1;
            } else {
                out.push_str(&cur[i..]);
                break;
            }
        }
        cur = out;
        if !changed {
            break;
        }
    }
    cur
}

fn parse_attr_pairs(attr_str: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let bytes = attr_str.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = attr_str[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                val = attr_str[vstart..i].to_string();
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                val = attr_str[vstart..i].to_string();
            }
        }
        pairs.push((name, val));
    }
    pairs
}

fn sanitize_style(raw: &str) -> String {
    const ALLOWED: &[&str] = &[
        "color",
        "background-color",
        "font-weight",
        "font-style",
        "text-decoration",
        "text-align",
        "font-size",
        "padding",
        "margin",
        "border",
        "border-bottom",
        "border-left",
        "border-color",
        "white-space",
    ];
    let mut kept = Vec::new();
    for decl in raw.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let prop = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if !ALLOWED.contains(&prop.as_str()) {
            continue;
        }
        let lv = val.to_ascii_lowercase();
        if lv.contains("url(")
            || lv.contains("expression(")
            || lv.contains("javascript:")
            || lv.contains("vbscript:")
            || lv.contains("data:")
            || lv.contains("@import")
            || lv.contains('<')
            || lv.contains('>')
            || lv.contains('\\')
        {
            continue;
        }
        kept.push(format!("{prop}: {}", val.replace('"', "'")));
    }
    kept.join("; ")
}

/// Sanitize arbitrary HTML into allowlisted safe HTML (no scripts, iframes, embeds,
/// event handlers, or dangerous URIs).
pub fn sanitize_html(raw: &str) -> String {
    let stripped = strip_dangerous_containers(raw);
    let mut out = String::with_capacity(stripped.len());
    let mut i = 0;
    while i < stripped.len() {
        if let Some(rel_lt) = stripped[i..].find('<') {
            let lt = i + rel_lt;
            out.push_str(&stripped[i..lt]);
            let Some(rel_gt) = stripped[lt..].find('>') else {
                out.push_str(&escape_html(&stripped[lt..]));
                break;
            };
            let gt = lt + rel_gt;
            let inner = stripped[lt + 1..gt].trim();
            let closing = inner.starts_with('/');
            let self_close = inner.ends_with('/');
            let body = inner.trim_start_matches('/').trim_end_matches('/').trim();
            let name_len = body
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
                .count();
            let tag = body[..name_len].to_ascii_lowercase();
            let attr_part = &body[name_len..];
            if SAFE_TAGS.contains(&tag.as_str()) {
                if closing {
                    if !VOID_TAGS.contains(&tag.as_str()) {
                        out.push_str(&format!("</{tag}>"));
                    }
                } else if VOID_TAGS.contains(&tag.as_str()) {
                    out.push_str(&format!("<{tag}/>"));
                } else {
                    let mut attrs_out = Vec::new();
                    for (k, v) in parse_attr_pairs(attr_part) {
                        if k.starts_with("on") || k == "srcdoc" || k == "formaction" || k == "src" {
                            continue;
                        }
                        if k == "href" && tag == "a" && is_safe_url(&v) {
                            let clean = decode_entities(&v).trim().to_string();
                            attrs_out.push(format!("href=\"{}\"", escape_html(&clean)));
                        } else if (k == "colspan" || k == "rowspan")
                            && (tag == "td" || tag == "th")
                            && !v.is_empty()
                            && v.len() <= 2
                            && v.bytes().all(|b| b.is_ascii_digit())
                        {
                            attrs_out.push(format!("{k}=\"{v}\""));
                        } else if k == "align" {
                            let al = v.trim().to_ascii_lowercase();
                            if matches!(al.as_str(), "left" | "right" | "center" | "justify") {
                                attrs_out.push(format!("align=\"{al}\""));
                            }
                        } else if k == "style" {
                            let clean = sanitize_style(&decode_entities(&v));
                            if !clean.is_empty() {
                                attrs_out.push(format!("style=\"{clean}\""));
                            }
                        }
                    }
                    let suffix = if self_close { "/>" } else { ">" };
                    if attrs_out.is_empty() {
                        out.push_str(&format!("<{tag}{suffix}"));
                    } else {
                        out.push_str(&format!("<{tag} {}{suffix}", attrs_out.join(" ")));
                    }
                }
            }
            i = gt + 1;
        } else {
            out.push_str(&stripped[i..]);
            break;
        }
    }
    out.trim().to_string()
}

/// Build a safe standalone HTML document (strict CSP, zero scripts) for opening in the user's browser.
pub fn build_standalone_html_preview(raw_html: &str, bg_hex: &str, fg_hex: &str, surface_hex: &str, border_hex: &str, accent_hex: &str) -> String {
    let body = sanitize_html(raw_html);
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n\
         <meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src https: data:;\">\n\
         <title>Obuntu AI HTML Preview</title>\n\
         <style>\n\
         body {{ margin: 24px auto; max-width: 860px; padding: 0 20px; background: {bg_hex}; color: {fg_hex}; font-family: Inter, system-ui, sans-serif; font-size: 14px; line-height: 1.6; }}\n\
         a {{ color: {accent_hex}; }}\n\
         code, pre {{ font-family: 'JetBrains Mono', monospace; background: {surface_hex}; border-radius: 6px; }}\n\
         code {{ padding: 2px 5px; }} pre {{ padding: 12px; overflow-x: auto; border: 1px solid {border_hex}; }}\n\
         table {{ border-collapse: collapse; width: 100%; margin: 12px 0; }}\n\
         th, td {{ border: 1px solid {border_hex}; padding: 8px 10px; text-align: left; }}\n\
         th {{ background: {surface_hex}; }}\n\
         blockquote {{ border-left: 3px solid {accent_hex}; margin: 10px 0; padding: 4px 12px; opacity: 0.85; }}\n\
         hr {{ border: none; border-top: 1px solid {border_hex}; margin: 16px 0; }}\n\
         </style>\n</head>\n<body>\n{body}\n</body>\n</html>\n"
    )
}

#[derive(Clone, Default)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    code: bool,
    link: Option<String>,
}

fn push_span(out: &mut Vec<InlineSpan>, text: &str, st: &InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.bold == st.bold
            && last.italic == st.italic
            && last.strike == st.strike
            && last.underline == st.underline
            && last.code == st.code
            && last.link == st.link
        {
            last.text.push_str(text);
            return;
        }
    }
    out.push(InlineSpan {
        text: text.to_string(),
        bold: st.bold,
        italic: st.italic,
        strike: st.strike,
        underline: st.underline,
        code: st.code,
        link: st.link.clone(),
    });
}

/// Parse inline Markdown + safe inline HTML into [`InlineSpan`] runs.
pub fn parse_inline(text: &str) -> Vec<InlineSpan> {
    let cleaned = strip_dangerous_containers(text);
    let mut out = Vec::new();
    let mut st = InlineStyle::default();
    parse_inline_into(&cleaned, &mut st, &mut out);
    out
}

fn parse_inline_into(s: &str, st: &mut InlineStyle, out: &mut Vec<InlineSpan>) {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut buf = String::new();

    let flush = |buf: &mut String, st: &InlineStyle, out: &mut Vec<InlineSpan>| {
        if !buf.is_empty() {
            push_span(out, buf, st);
            buf.clear();
        }
    };

    while i < bytes.len() {
        // Inline code `...`
        if bytes[i] == b'`' && !st.code {
            if let Some(rel) = s[i + 1..].find('`') {
                if rel > 0 && !s[i + 1..i + 1 + rel].contains('\n') {
                    flush(&mut buf, st, out);
                    let mut cst = st.clone();
                    cst.code = true;
                    push_span(out, &s[i + 1..i + 1 + rel], &cst);
                    i += rel + 2;
                    continue;
                }
            }
        }

        // Markdown link [label](url)
        if bytes[i] == b'[' {
            if let Some(close_br) = s[i + 1..].find(']') {
                let mid = i + 1 + close_br;
                if bytes.get(mid + 1) == Some(&b'(') {
                    if let Some(close_p) = s[mid + 2..].find(')') {
                        let label = &s[i + 1..mid];
                        let url = s[mid + 2..mid + 2 + close_p].trim();
                        if !label.is_empty() && !url.contains('\n') {
                            flush(&mut buf, st, out);
                            let mut lst = st.clone();
                            if is_safe_url(url) {
                                lst.link = Some(decode_entities(url));
                            }
                            parse_inline_into(label, &mut lst, out);
                            i = mid + 2 + close_p + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // Safe inline HTML tags (<b>, <i>, <u>, <em>, <strong>, <s>, <del>, <code>, <br>, <a href="...">, <span>)
        if bytes[i] == b'<' {
            if let Some(rel_gt) = s[i..].find('>') {
                let gt = i + rel_gt;
                let inner = s[i + 1..gt].trim();
                let closing = inner.starts_with('/');
                let body = inner.trim_start_matches('/').trim_end_matches('/').trim();
                let name_len = body
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
                    .count();
                let tag = body[..name_len].to_ascii_lowercase();
                let attr_part = &body[name_len..];
                if SAFE_TAGS.contains(&tag.as_str()) {
                    flush(&mut buf, st, out);
                    match tag.as_str() {
                        "br" => push_span(out, "\n", st),
                        "b" | "strong" => st.bold = !closing,
                        "i" | "em" => st.italic = !closing,
                        "u" => st.underline = !closing,
                        "s" | "del" | "strike" => st.strike = !closing,
                        "code" => st.code = !closing,
                        "a" => {
                            if closing {
                                st.link = None;
                            } else {
                                let href = parse_attr_pairs(attr_part)
                                    .into_iter()
                                    .find(|(k, _)| k == "href")
                                    .map(|(_, v)| v)
                                    .filter(|v| is_safe_url(v))
                                    .map(|v| decode_entities(&v).trim().to_string());
                                st.link = href;
                            }
                        }
                        _ => {}
                    }
                    i = gt + 1;
                    continue;
                }
            }
        }

        // ***bold italic***
        if s[i..].starts_with("***") {
            if let Some(rel) = s[i + 3..].find("***") {
                if rel > 0 {
                    flush(&mut buf, st, out);
                    let mut nst = st.clone();
                    nst.bold = true;
                    nst.italic = true;
                    parse_inline_into(&s[i + 3..i + 3 + rel], &mut nst, out);
                    i += rel + 6;
                    continue;
                }
            }
        }

        // **bold**
        if s[i..].starts_with("**") {
            if let Some(rel) = s[i + 2..].find("**") {
                if rel > 0 {
                    flush(&mut buf, st, out);
                    let mut nst = st.clone();
                    nst.bold = true;
                    parse_inline_into(&s[i + 2..i + 2 + rel], &mut nst, out);
                    i += rel + 4;
                    continue;
                }
            }
        }

        // ~~strikethrough~~
        if s[i..].starts_with("~~") {
            if let Some(rel) = s[i + 2..].find("~~") {
                if rel > 0 {
                    flush(&mut buf, st, out);
                    let mut nst = st.clone();
                    nst.strike = true;
                    parse_inline_into(&s[i + 2..i + 2 + rel], &mut nst, out);
                    i += rel + 4;
                    continue;
                }
            }
        }

        // *italic*
        if bytes[i] == b'*' && !s[i..].starts_with("**") {
            if let Some(rel) = s[i + 1..].find('*') {
                if rel > 0 && !s[i + 1..i + 1 + rel].starts_with(' ') && !s[i + 1..i + 1 + rel].ends_with(' ') {
                    flush(&mut buf, st, out);
                    let mut nst = st.clone();
                    nst.italic = true;
                    parse_inline_into(&s[i + 1..i + 1 + rel], &mut nst, out);
                    i += rel + 2;
                    continue;
                }
            }
        }

        // Bare https:// or http:// autolink
        if (s[i..].starts_with("https://") || s[i..].starts_with("http://"))
            && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'(')
        {
            let rest = &s[i..];
            let mut end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | '<' | '>'))
                .unwrap_or(rest.len());
            while end > 0 && matches!(rest.as_bytes()[end - 1], b'.' | b',' | b';' | b':' | b'!' | b'?') {
                end -= 1;
            }
            let url = &rest[..end];
            if is_safe_url(url) {
                flush(&mut buf, st, out);
                let mut lst = st.clone();
                lst.link = Some(url.to_string());
                push_span(out, url, &lst);
                i += end;
                continue;
            }
        }

        let ch = s[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush(&mut buf, st, out);
}

/// Convert sanitized HTML into structured [`Block`]s for native GPUI rendering.
pub fn parse_html_to_blocks(sanitized_html: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let src = sanitized_html.trim();
    if src.is_empty() {
        return blocks;
    }

    // Tokenize into block-level HTML chunks cleanly
    let lower = src.to_ascii_lowercase();
    let mut i = 0;
    let mut inline_accum = String::new();

    let flush_inline = |accum: &mut String, blocks: &mut Vec<Block>| {
        let trimmed = accum.trim();
        if !trimmed.is_empty() {
            let spans = parse_inline(&decode_entities_outside_tags(trimmed));
            if !spans.is_empty() {
                blocks.push(Block::Paragraph(spans));
            }
        }
        accum.clear();
    };

    while i < src.len() {
        if src.as_bytes()[i] == b'<' {
            if let Some(rel_gt) = src[i..].find('>') {
                let gt = i + rel_gt;
                let inner = src[i + 1..gt].trim();
                let closing = inner.starts_with('/');
                let body = inner.trim_start_matches('/').trim_end_matches('/').trim();
                let name_len = body
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
                    .count();
                let tag = body[..name_len].to_ascii_lowercase();

                if !closing {
                    // Self-closing <hr>
                    if tag == "hr" {
                        flush_inline(&mut inline_accum, &mut blocks);
                        blocks.push(Block::HorizontalRule);
                        i = gt + 1;
                        continue;
                    }

                    // Headings <h1>..<h6>
                    if matches!(tag.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
                        if let Some((content, next_i)) = extract_element(src, &lower, &tag, gt + 1) {
                            flush_inline(&mut inline_accum, &mut blocks);
                            let lvl = tag[1..].parse::<u8>().unwrap_or(3).min(4);
                            blocks.push(Block::Heading {
                                level: lvl,
                                spans: parse_inline(&decode_entities_outside_tags(content.trim())),
                            });
                            i = next_i;
                            continue;
                        }
                    }

                    // <pre>
                    if tag == "pre" {
                        if let Some((content, next_i)) = extract_element(src, &lower, "pre", gt + 1) {
                            flush_inline(&mut inline_accum, &mut blocks);
                            let plain = decode_entities(&strip_all_tags(content));
                            blocks.push(Block::CodeBlock {
                                lang: String::new(),
                                code: plain.trim_matches('\n').to_string(),
                                is_html: false,
                            });
                            i = next_i;
                            continue;
                        }
                    }

                    // <blockquote>
                    if tag == "blockquote" {
                        if let Some((content, next_i)) = extract_element(src, &lower, "blockquote", gt + 1) {
                            flush_inline(&mut inline_accum, &mut blocks);
                            let spans = parse_inline(&decode_entities_outside_tags(content.trim()));
                            if !spans.is_empty() {
                                blocks.push(Block::Blockquote(vec![spans]));
                            }
                            i = next_i;
                            continue;
                        }
                    }

                    // <ul> / <ol>
                    if tag == "ul" || tag == "ol" {
                        if let Some((content, next_i)) = extract_element(src, &lower, &tag, gt + 1) {
                            flush_inline(&mut inline_accum, &mut blocks);
                            let items = extract_list_items(content);
                            if !items.is_empty() {
                                if tag == "ul" {
                                    blocks.push(Block::BulletList(items));
                                } else {
                                    blocks.push(Block::OrderedList(
                                        items.into_iter().enumerate().map(|(idx, s)| (idx + 1, s)).collect(),
                                    ));
                                }
                            }
                            i = next_i;
                            continue;
                        }
                    }

                    // <table>
                    if tag == "table" {
                        if let Some((content, next_i)) = extract_element(src, &lower, "table", gt + 1) {
                            flush_inline(&mut inline_accum, &mut blocks);
                            if let Some(tbl) = extract_html_table(content) {
                                blocks.push(tbl);
                            }
                            i = next_i;
                            continue;
                        }
                    }

                    // <p> or <div>
                    if tag == "p" || tag == "div" {
                        if let Some((content, next_i)) = extract_element(src, &lower, &tag, gt + 1) {
                            flush_inline(&mut inline_accum, &mut blocks);
                            let nested = parse_html_to_blocks(content);
                            blocks.extend(nested);
                            i = next_i;
                            continue;
                        }
                    }
                }
            }
        }
        let ch = src[i..].chars().next().unwrap();
        inline_accum.push(ch);
        i += ch.len_utf8();
    }
    flush_inline(&mut inline_accum, &mut blocks);
    blocks
}

fn extract_element<'a>(src: &'a str, lower: &str, tag: &str, content_start: usize) -> Option<(&'a str, usize)> {
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}");
    let mut depth = 1usize;
    let mut pos = content_start;
    while pos < lower.len() {
        let next_open = lower[pos..].find(&open_pat).map(|o| pos + o);
        let next_close = lower[pos..].find(&close_pat).map(|o| pos + o);
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                let after = lower.as_bytes().get(o + open_pat.len()).copied();
                if matches!(after, Some(b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/')) {
                    depth += 1;
                }
                pos = o + open_pat.len();
            }
            (_, Some(c)) => {
                let gt = lower[c..].find('>')? + c;
                depth -= 1;
                if depth == 0 {
                    return Some((&src[content_start..c], gt + 1));
                }
                pos = gt + 1;
            }
            _ => return Some((&src[content_start..], src.len())),
        }
    }
    None
}

fn extract_list_items(content: &str) -> Vec<Vec<InlineSpan>> {
    let lower = content.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(rel) = lower[i..].find("<li") {
        let pos = i + rel;
        let Some(gt_rel) = lower[pos..].find('>') else {
            break;
        };
        let start = pos + gt_rel + 1;
        if let Some((inner, next_i)) = extract_element(content, &lower, "li", start) {
            out.push(parse_inline(&decode_entities_outside_tags(inner.trim())));
            i = next_i;
        } else {
            break;
        }
    }
    out
}

fn extract_html_table(content: &str) -> Option<Block> {
    let lower = content.to_ascii_lowercase();
    let mut headers: Vec<Vec<InlineSpan>> = Vec::new();
    let mut rows: Vec<Vec<Vec<InlineSpan>>> = Vec::new();
    let mut i = 0;
    while let Some(rel) = lower[i..].find("<tr") {
        let pos = i + rel;
        let Some(gt_rel) = lower[pos..].find('>') else {
            break;
        };
        let start = pos + gt_rel + 1;
        let Some((tr_inner, next_i)) = extract_element(content, &lower, "tr", start) else {
            break;
        };
        let tr_low = tr_inner.to_ascii_lowercase();
        let mut cells = Vec::new();
        let mut is_header_row = false;
        let mut ci = 0;
        while ci < tr_low.len() {
            let th_pos = tr_low[ci..].find("<th").map(|x| ci + x);
            let td_pos = tr_low[ci..].find("<td").map(|x| ci + x);
            let next = match (th_pos, td_pos) {
                (Some(a), Some(b)) => {
                    if a < b {
                        Some((a, "th"))
                    } else {
                        Some((b, "td"))
                    }
                }
                (Some(a), None) => Some((a, "th")),
                (None, Some(b)) => Some((b, "td")),
                (None, None) => None,
            };
            let Some((cpos, ctag)) = next else { break };
            if ctag == "th" {
                is_header_row = true;
            }
            let Some(cgt) = tr_low[cpos..].find('>') else {
                break;
            };
            let cstart = cpos + cgt + 1;
            if let Some((cell_inner, cnext)) = extract_element(tr_inner, &tr_low, ctag, cstart) {
                cells.push(parse_inline(&decode_entities_outside_tags(cell_inner.trim())));
                ci = cnext;
            } else {
                break;
            }
        }
        if !cells.is_empty() {
            if is_header_row && headers.is_empty() {
                headers = cells;
            } else {
                rows.push(cells);
            }
        }
        i = next_i;
    }
    if headers.is_empty() && !rows.is_empty() {
        headers = rows.remove(0);
    }
    if headers.is_empty() {
        return None;
    }
    let alignments = vec![TableAlign::Left; headers.len()];
    Some(Block::Table { headers, alignments, rows })
}

fn strip_all_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_entities_outside_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if let Some(rel) = s[i..].find('<') {
            let lt = i + rel;
            out.push_str(&decode_entities(&s[i..lt]));
            if let Some(rel_gt) = s[lt..].find('>') {
                let gt = lt + rel_gt;
                out.push_str(&s[lt..=gt]);
                i = gt + 1;
            } else {
                out.push_str(&decode_entities(&s[lt..]));
                break;
            }
        } else {
            out.push_str(&decode_entities(&s[i..]));
            break;
        }
    }
    out
}

fn is_hr(line: &str) -> bool {
    let t = line.trim();
    if t.len() < 3 {
        return false;
    }
    let non_space: Vec<char> = t.chars().filter(|c| !c.is_whitespace()).collect();
    non_space.len() >= 3 && (non_space.iter().all(|c| *c == '-') || non_space.iter().all(|c| *c == '*') || non_space.iter().all(|c| *c == '_'))
}

fn split_table_row(line: &str) -> Vec<&str> {
    let mut t = line.trim();
    if let Some(rest) = t.strip_prefix('|') {
        t = rest;
    }
    if let Some(rest) = t.strip_suffix('|') {
        t = rest;
    }
    t.split('|').map(|c| c.trim()).collect()
}

fn is_table_sep(line: &str) -> bool {
    if !line.contains('|') {
        return false;
    }
    let cells = split_table_row(line);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let s = c.trim();
            let core = s.trim_start_matches(':').trim_end_matches(':');
            core.len() >= 2 && core.chars().all(|ch| ch == '-')
        })
}

fn parse_table_aligns(line: &str) -> Vec<TableAlign> {
    split_table_row(line)
        .into_iter()
        .map(|c| {
            let l = c.starts_with(':');
            let r = c.ends_with(':');
            match (l, r) {
                (true, true) => TableAlign::Center,
                (false, true) => TableAlign::Right,
                _ => TableAlign::Left,
            }
        })
        .collect()
}

fn looks_like_block_html(line: &str) -> bool {
    let t = line.trim();
    if !t.starts_with('<') || !t.contains('>') {
        return false;
    }
    let low = t.to_ascii_lowercase();
    BLOCK_HTML_PREFIXES.iter().any(|p| {
        low.starts_with(p)
            && low
                .as_bytes()
                .get(p.len())
                .map(|b| matches!(b, b' ' | b'\t' | b'>' | b'/'))
                .unwrap_or(false)
    })
}

fn ordered_list_item(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start();
    let digits_len = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let rest = &t[digits_len..];
    let after = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))?;
    let num = t[..digits_len].parse::<usize>().ok()?;
    Some((num, after))
}

fn bullet_list_item(line: &str) -> Option<String> {
    let t = line.trim_start();
    let after = t
        .strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("+ "))?;
    if let Some(rest) = after.strip_prefix("[x] ").or_else(|| after.strip_prefix("[X] ")) {
        Some(format!("☑ {rest}"))
    } else if let Some(rest) = after.strip_prefix("[ ] ") {
        Some(format!("☐ {rest}"))
    } else {
        Some(after.to_string())
    }
}

fn fence_open(line: &str) -> Option<(char, usize, String)> {
    let t = line.trim_start();
    let ch = t.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = t.chars().take_while(|c| *c == ch).count();
    if count < 3 {
        return None;
    }
    let lang = t[count..].trim().to_ascii_lowercase();
    if lang.contains('`') {
        return None;
    }
    Some((ch, count, lang))
}

/// Parse a full Markdown + HTML message into structured [`Block`]s.
pub fn parse_markdown(input: &str) -> Vec<Block> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // 1. Fenced code block
        if let Some((fch, flen, lang)) = fence_open(line) {
            let mut code_lines = Vec::new();
            i += 1;
            while i < lines.len() {
                let ct = lines[i].trim();
                if ct.len() >= flen && ct.chars().all(|c| c == fch) {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            let is_html = matches!(lang.as_str(), "html" | "htm");
            blocks.push(Block::CodeBlock {
                lang,
                code: code_lines.join("\n"),
                is_html,
            });
            continue;
        }

        // 2. Standalone HTML block
        if looks_like_block_html(line) {
            let mut html_lines = vec![line];
            let low = trimmed.to_ascii_lowercase();
            let root_tag: String = low
                .trim_start_matches('<')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            let close_pat = if root_tag.is_empty() {
                String::new()
            } else {
                format!("</{root_tag}>")
            };
            let single_closed = VOID_TAGS.contains(&root_tag.as_str())
                || trimmed.ends_with("/>")
                || (!close_pat.is_empty() && low.contains(&close_pat));
            i += 1;
            if !single_closed {
                while i < lines.len() {
                    let cur = lines[i];
                    if cur.trim().is_empty()
                        && !close_pat.is_empty()
                        && html_lines.join("\n").to_ascii_lowercase().contains(&close_pat)
                    {
                        break;
                    }
                    html_lines.push(cur);
                    let cur_low = cur.to_ascii_lowercase();
                    i += 1;
                    if !close_pat.is_empty() && cur_low.contains(&close_pat) {
                        break;
                    }
                }
            }
            let raw = html_lines.join("\n");
            let sanitized = sanitize_html(&raw);
            if !sanitized.is_empty() {
                let parsed = parse_html_to_blocks(&sanitized);
                let low_raw = raw.to_ascii_lowercase();
                let is_complex = html_lines.len() > 2
                    || low_raw.contains("<table")
                    || low_raw.contains("<div")
                    || low_raw.contains("<ul")
                    || low_raw.contains("<ol")
                    || low_raw.contains("<h1")
                    || low_raw.contains("<h2")
                    || low_raw.contains("<h3")
                    || low_raw.contains("<blockquote");
                blocks.push(Block::HtmlBlock {
                    raw,
                    sanitized,
                    blocks: parsed,
                    is_complex,
                });
            }
            continue;
        }

        // 3. Horizontal rule
        if is_hr(line) {
            blocks.push(Block::HorizontalRule);
            i += 1;
            continue;
        }

        // 4. GFM table
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
            let headers: Vec<Vec<InlineSpan>> = split_table_row(line).into_iter().map(parse_inline).collect();
            let alignments = parse_table_aligns(lines[i + 1]);
            let mut rows = Vec::new();
            i += 2;
            while i < lines.len() && !lines[i].trim().is_empty() && lines[i].contains('|') {
                let mut cells: Vec<Vec<InlineSpan>> = split_table_row(lines[i]).into_iter().map(parse_inline).collect();
                while cells.len() < headers.len() {
                    cells.push(Vec::new());
                }
                cells.truncate(headers.len());
                rows.push(cells);
                i += 1;
            }
            blocks.push(Block::Table { headers, alignments, rows });
            continue;
        }

        // 5. Blockquote
        if trimmed.starts_with('>') {
            let mut q_lines = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let q = lines[i].trim_start().strip_prefix('>').unwrap_or("").trim_start();
                q_lines.push(parse_inline(q));
                i += 1;
            }
            blocks.push(Block::Blockquote(q_lines));
            continue;
        }

        // 6. Heading (# .. ####)
        if let Some((lvl, text)) = parse_heading(trimmed) {
            blocks.push(Block::Heading {
                level: lvl,
                spans: parse_inline(text),
            });
            i += 1;
            continue;
        }

        // 7. Bullet list
        if bullet_list_item(line).is_some() {
            let mut items = Vec::new();
            while i < lines.len() {
                if let Some(item) = bullet_list_item(lines[i]) {
                    items.push(parse_inline(&item));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(Block::BulletList(items));
            continue;
        }

        // 8. Ordered list
        if ordered_list_item(line).is_some() {
            let mut items = Vec::new();
            while i < lines.len() {
                if let Some((n, item)) = ordered_list_item(lines[i]) {
                    items.push((n, parse_inline(item)));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(Block::OrderedList(items));
            continue;
        }

        // 9. Paragraph
        let mut p_lines = Vec::new();
        while i < lines.len() {
            let cur = lines[i];
            let ct = cur.trim();
            if ct.is_empty()
                || fence_open(cur).is_some()
                || looks_like_block_html(cur)
                || is_hr(cur)
                || parse_heading(ct).is_some()
                || ct.starts_with('>')
                || bullet_list_item(cur).is_some()
                || ordered_list_item(cur).is_some()
                || (ct.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]))
            {
                break;
            }
            p_lines.push(cur.trim_end());
            i += 1;
        }
        if !p_lines.is_empty() {
            blocks.push(Block::Paragraph(parse_inline(&p_lines.join("\n"))));
        } else {
            i += 1;
        }
    }

    blocks
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if !(1..=4).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest.trim().trim_end_matches('#').trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_safety_blocks_dangerous_schemes() {
        assert!(is_safe_url("https://obuntu.dev"));
        assert!(is_safe_url("http://localhost:3000"));
        assert!(is_safe_url("file:///tmp/demo.html"));
        assert!(is_safe_url("mailto:hello@example.com"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("  JaVa\tScRiPt:alert(1)"));
        assert!(!is_safe_url("data:text/html,<script>alert(1)</script>"));
        assert!(!is_safe_url("vbscript:msgbox(1)"));
        assert!(!is_browser_safe_url("mailto:hello@example.com"));
    }

    #[test]
    fn html_sanitizer_strips_scripts_iframes_and_event_handlers() {
        let evil = r#"
            <div onclick="alert(1)" style="color: green; background: url(javascript:alert(2))">
                <h2>Safe Heading</h2>
                <script>alert('xss')</script>
                <iframe src="https://evil.test">nope</iframe>
                <object data="x">obj</object>
                <embed src="x"/>
                <a href="javascript:alert(3)" onmouseover="steal()">Bad</a>
                <a href="https://obuntu.dev">Good</a>
                <p><strong>Bold</strong> and <code>code()</code></p>
            </div>
        "#;
        let clean = sanitize_html(evil);
        assert!(!clean.to_ascii_lowercase().contains("<script"));
        assert!(!clean.contains("alert("));
        assert!(!clean.to_ascii_lowercase().contains("<iframe"));
        assert!(!clean.to_ascii_lowercase().contains("<object"));
        assert!(!clean.to_ascii_lowercase().contains("<embed"));
        assert!(!clean.to_ascii_lowercase().contains("onclick"));
        assert!(!clean.to_ascii_lowercase().contains("onmouseover"));
        assert!(!clean.to_ascii_lowercase().contains("javascript:"));
        assert!(clean.contains("<h2>Safe Heading</h2>"));
        assert!(clean.contains("href=\"https://obuntu.dev\""));
        assert!(clean.contains("<strong>Bold</strong>"));
        assert!(clean.contains("<code>code()</code>"));
    }

    #[test]
    fn markdown_parses_headings_inline_lists_quotes_tables_and_code() {
        let md = "\
# Overview

Use `Vec<String>` with **bold**, *italic*, ~~old~~, and [Obuntu](https://obuntu.dev) plus [bad](javascript:alert(1)).

- First item
- [x] Done task

1. One
2. Two

> Quoted *note*

---

| Tool | Ready |
| :--- | ---: |
| Markdown | **Yes** |
| HTML | `Safe` |

```rust
fn main() {}
```

```html
<div><b>Preview</b><script>evil()</script></div>
```

<table><tr><th>Col</th></tr><tr><td>Val</td></tr></table>
";
        let blocks = parse_markdown(md);
        assert!(matches!(&blocks[0], Block::Heading { level: 1, .. }));
        assert!(matches!(&blocks[1], Block::Paragraph(spans)
            if spans.iter().any(|s| s.code && s.text == "Vec<String>")
            && spans.iter().any(|s| s.bold && s.text == "bold")
            && spans.iter().any(|s| s.italic && s.text == "italic")
            && spans.iter().any(|s| s.strike && s.text == "old")
            && spans.iter().any(|s| s.link.as_deref() == Some("https://obuntu.dev"))
            && spans.iter().all(|s| s.link.as_deref() != Some("javascript:alert(1)"))));
        assert!(matches!(&blocks[2], Block::BulletList(items) if items.len() == 2));
        assert!(matches!(&blocks[3], Block::OrderedList(items) if items.len() == 2 && items[1].0 == 2));
        assert!(matches!(&blocks[4], Block::Blockquote(lines) if lines.len() == 1));
        assert!(matches!(&blocks[5], Block::HorizontalRule));
        assert!(matches!(&blocks[6], Block::Table { headers, alignments, rows }
            if headers.len() == 2 && alignments == &[TableAlign::Left, TableAlign::Right] && rows.len() == 2));
        assert!(matches!(&blocks[7], Block::CodeBlock { lang, is_html: false, .. } if lang == "rust"));
        assert!(matches!(&blocks[8], Block::CodeBlock { lang, is_html: true, .. } if lang == "html"));
        assert!(matches!(&blocks[9], Block::HtmlBlock { is_complex: true, blocks: inner, .. }
            if matches!(inner.first(), Some(Block::Table { .. }))));
    }

    #[test]
    fn standalone_preview_includes_strict_csp_and_no_script() {
        let doc = build_standalone_html_preview("<h1>Hello</h1><script>bad()</script>", "#0b0e14", "#edf2f7", "#141a24", "#263145", "#3b6dff");
        assert!(doc.contains("Content-Security-Policy"));
        assert!(doc.contains("default-src 'none'"));
        assert!(doc.contains("<h1>Hello</h1>"));
        assert!(!doc.contains("<script"));
        assert!(!doc.contains("bad()"));
    }
}
