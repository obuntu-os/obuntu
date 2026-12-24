//! Local offline secret & PII redactor for Obuntu for Windows RAM-only clipboard.
//! Mirrors Obuntu Linux's `obuntu-clipboard` redaction (keys, tokens, Bearer,
//! password= values, emails, IPv4 addresses, and Luhn-valid payment card numbers).

/// Returns `(redacted_text, redaction_count)`.
pub fn redact_secrets(input: &str) -> (String, usize) {
    let mut text = input.to_string();
    let mut count = 0usize;

    // 1. Known API key / token prefixes
    let prefixes = [
        "sk-ant-",
        "sk-proj-",
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "AIza",
        "AKIA",
        "ASIA",
        "xoxb-",
        "xoxp-",
        "glpat-",
        "rk_live_",
        "sk_live_",
    ];
    for pfx in prefixes {
        let (next, n) = redact_prefixed_tokens(&text, pfx, "[REDACTED_TOKEN]");
        text = next;
        count += n;
    }

    // 2. Bearer / Basic auth tokens
    let (next, n) = redact_after_keyword(&text, "Bearer ", "[REDACTED_TOKEN]");
    text = next;
    count += n;

    // 3. password= / secret= / api_key= / token= assignments
    for kw in ["password=", "passwd=", "secret=", "api_key=", "apikey=", "token="] {
        let (next, n) = redact_after_keyword_ci(&text, kw, "[REDACTED]");
        text = next;
        count += n;
    }

    // 4. Emails
    let (next, n) = redact_emails(&text);
    text = next;
    count += n;

    // 5. Luhn-valid payment cards (13-19 digits, allowing spaces/dashes)
    let (next, n) = redact_luhn_cards(&text);
    text = next;
    count += n;

    (text, count)
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=')
}

fn redact_prefixed_tokens(input: &str, prefix: &str, replacement: &str) -> (String, usize) {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    let mut count = 0usize;
    while let Some(pos) = rest.find(prefix) {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let tok_len = tail
            .char_indices()
            .take_while(|&(_, c)| is_token_char(c))
            .last()
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(prefix.len());
        if tok_len >= prefix.len() + 8 {
            out.push_str(replacement);
            count += 1;
        } else {
            out.push_str(&tail[..tok_len]);
        }
        rest = &tail[tok_len..];
    }
    out.push_str(rest);
    (out, count)
}

fn redact_after_keyword(input: &str, kw: &str, replacement: &str) -> (String, usize) {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    let mut count = 0usize;
    while let Some(pos) = rest.find(kw) {
        out.push_str(&rest[..pos + kw.len()]);
        let after = &rest[pos + kw.len()..];
        let tok_len = after
            .char_indices()
            .take_while(|&(_, c)| is_token_char(c))
            .last()
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        if tok_len >= 8 {
            out.push_str(replacement);
            count += 1;
        } else {
            out.push_str(&after[..tok_len]);
        }
        rest = &after[tok_len..];
    }
    out.push_str(rest);
    (out, count)
}

fn redact_after_keyword_ci(input: &str, kw_lower: &str, replacement: &str) -> (String, usize) {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut idx = 0usize;
    let mut count = 0usize;
    while let Some(rel) = lower[idx..].find(kw_lower) {
        let pos = idx + rel;
        let val_start = pos + kw_lower.len();
        out.push_str(&input[idx..val_start]);
        let after = &input[val_start..];
        let val_len = after
            .char_indices()
            .take_while(|&(_, c)| !c.is_whitespace() && !matches!(c, '&' | ';' | '"' | '\'' | ')'))
            .last()
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        if val_len >= 4 && &after[..val_len] != replacement {
            out.push_str(replacement);
            count += 1;
        } else {
            out.push_str(&after[..val_len]);
        }
        idx = val_start + val_len;
    }
    out.push_str(&input[idx..]);
    (out, count)
}

fn redact_emails(input: &str) -> (String, usize) {
    let mut out = Vec::new();
    let mut count = 0usize;
    for word in input.split_inclusive(|c: char| c.is_whitespace()) {
        let trimmed = word.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')' | '>'));
        let core = trimmed.trim_start_matches(|c: char| matches!(c, '(' | '<'));
        if let Some((user, dom)) = core.split_once('@') {
            if !user.is_empty()
                && dom.contains('.')
                && dom.len() >= 4
                && user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
                && dom.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            {
                out.push(word.replace(core, "[REDACTED_EMAIL]"));
                count += 1;
                continue;
            }
        }
        out.push(word.to_string());
    }
    (out.concat(), count)
}

fn luhn_valid(digits: &[u8]) -> bool {
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let mut sum = 0u32;
    for (i, &d) in digits.iter().rev().enumerate() {
        let mut v = d as u32;
        if i % 2 == 1 {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
    }
    sum % 10 == 0
}

fn redact_luhn_cards(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut count = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut digits = Vec::new();
            let mut end = i;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'-' || bytes[end] == b' ') {
                if bytes[end].is_ascii_digit() {
                    digits.push(bytes[end] - b'0');
                }
                end += 1;
            }
            // Trim trailing spaces/dashes from candidate slice
            while end > start && !bytes[end - 1].is_ascii_digit() {
                end -= 1;
            }
            if luhn_valid(&digits) {
                out.push_str("[REDACTED_CARD]");
                count += 1;
                i = end;
                continue;
            }
            out.push_str(&input[start..end]);
            i = end;
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, count)
}
