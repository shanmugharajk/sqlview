//! Quoted tokens: strings, quoted names and comments. Whether one is closed,
//! what it holds once its quotes come off, and whether the cursor is inside one.

use crate::{Token, TokenKind};

/// Whether the cursor sits inside a string or comment. The
/// end of a line comment, or of a quote that was never closed, still counts.
pub(crate) fn inside_text_or_comment(text: &str, tokens: &[Token], cursor: usize) -> bool {
    tokens.iter().any(|token| {
        if cursor <= token.range.start || cursor > token.range.end {
            return false;
        }
        match token.kind {
            TokenKind::LineComment => true,
            TokenKind::String | TokenKind::BlockComment => {
                cursor < token.range.end || !is_closed(&text[token.range.clone()])
            }
            // Completion works inside a quoted name, just like a word.
            _ => false,
        }
    })
}

/// Byte length through the closing quote, or `None` while the token is open.
pub(crate) fn quoted_len(bytes: &[u8]) -> Option<usize> {
    let (quote, mut end, backslash_escapes) = match bytes {
        [b'e' | b'E', b'\'', ..] => (b'\'', 2, true),
        // SQLite's bracketed names end at the first `]`, even in `]]`.
        [b'[', ..] => return bytes.iter().position(|&byte| byte == b']').map(|i| i + 1),
        [quote, ..] => (*quote, 1, false),
        [] => return None,
    };
    while let Some(&byte) = bytes.get(end) {
        end += 1;
        match byte {
            b'\\' if backslash_escapes => end += 1,
            _ if byte == quote && bytes.get(end) == Some(&quote) => end += 1,
            _ if byte == quote => return Some(end),
            _ => {}
        }
    }
    None
}

/// Whether a quoted token (`'…'`, `"…"`, `[…]`, `` `…` ``, `$tag$…$tag$`, `/*…*/`) is closed.
pub(crate) fn is_closed(token: &str) -> bool {
    if let Some(rest) = token.strip_prefix("/*") {
        return rest.ends_with("*/");
    }
    if let Some(after_dollar) = token.strip_prefix('$') {
        // `$tag$` opens it; the same `$tag$` must end it, after the opener.
        let tag_len = after_dollar.find('$').map_or(token.len(), |end| end + 2);
        let tag = &token[..tag_len.min(token.len())];
        return token.len() >= tag_len * 2 && token.ends_with(tag);
    }
    token.is_empty() || quoted_len(token.as_bytes()) == Some(token.len())
}

/// `"Weird ""name"""` → `Weird "name"`, and likewise for `` ` `` and `[ ]`.
/// A name still being typed (`"Wei`) has no closing quote to take off.
pub(crate) fn unquote(text: &str) -> String {
    let after_opening = text.get(1..).unwrap_or_default();
    let inner = if is_closed(text) {
        after_opening
            .get(..after_opening.len().saturating_sub(1))
            .unwrap_or_default()
    } else {
        after_opening
    };
    match text.chars().next() {
        Some('"') => inner.replace("\"\"", "\""),
        Some('`') => inner.replace("``", "`"),
        _ => inner.to_string(),
    }
}

/// The text of a closed `'…'` string literal, with `''` back to `'`.
/// `None` for anything else, including a string still being typed.
pub(crate) fn string_value(text: &str) -> Option<String> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    Some(inner.replace("''", "'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_a_quote_is_closed() {
        assert!(is_closed("'abc'"));
        assert!(is_closed("'it''s'"));
        assert!(!is_closed("'it''"), "a doubled quote doesn't close");
        assert!(!is_closed("'abc"));
        assert!(
            is_closed("E'a\\'b'"),
            "a backslash-escaped quote doesn't close it early"
        );
        assert!(!is_closed("E'a\\'"));
        assert!(is_closed(r"e'\猫''a\''"));
        assert!(!is_closed(r"E'\"));
        assert!(is_closed("[name]"));
        assert!(!is_closed("[name]]"));
        assert!(!is_closed("`a``"));
        assert!(!is_closed("[name"));
        assert!(is_closed("\"a\"\"b\""));
    }
}
