//! Quoted tokens: strings, quoted names and comments. Whether one is closed,
//! what it holds once its quotes come off, and whether the cursor is inside one.

use crate::{Token, TokenKind};

/// Whether the cursor sits inside a string, a quoted name or a comment. The
/// end of a line comment, or of a quote that was never closed, still counts.
pub(crate) fn inside_text_or_comment(text: &str, tokens: &[Token], cursor: usize) -> bool {
    tokens.iter().any(|token| {
        // A quoted name isn't here: completion works inside one, like a word.
        let quoted = matches!(
            token.kind,
            TokenKind::String | TokenKind::LineComment | TokenKind::BlockComment
        );
        let open_at_end =
            token.kind == TokenKind::LineComment || !is_closed(&text[token.range.clone()]);
        quoted
            && token.range.start < cursor
            && (cursor < token.range.end || (open_at_end && cursor == token.range.end))
    })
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
    // Postgres's `E'…'` escapes with backslashes; otherwise a quote is
    // escaped by doubling it (`'it''s'`).
    let (body, backslash_escapes) = match token.strip_prefix(['E', 'e']) {
        Some(rest) if rest.starts_with('\'') => (rest, true),
        _ => (token, false),
    };
    let mut chars = body.chars();
    let (opening, closing) = match chars.next() {
        Some('[') => ('[', ']'),
        Some(quote) => (quote, quote),
        None => return true,
    };
    let mut closed = false;
    let mut escaped = false;
    for c in chars {
        if closed {
            // A doubled quote reopened what looked closed: `'it''`.
            if c == closing && closing == opening {
                closed = false;
                continue;
            }
            return false;
        }
        if escaped {
            escaped = false;
        } else if backslash_escapes && c == '\\' {
            escaped = true;
        } else if c == closing {
            closed = true;
        }
    }
    closed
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
        assert!(is_closed("[name]"));
        assert!(!is_closed("[name"));
        assert!(is_closed("\"a\"\"b\""));
    }
}
