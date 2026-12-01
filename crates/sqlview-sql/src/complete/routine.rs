//! The SQL inside a function's body: `CREATE FUNCTION … AS $$ SELECT … $$`.
//!
//! The lexer reads a dollar-quoted body as one string. When the body is
//! written in SQL, completion works inside it as in a script of its own.

use std::ops::Range;

use crate::{Token, TokenKind};

/// The words a procedural body starts with, which isn't SQL to complete.
const PROCEDURAL_STARTS: &[&str] = &["DECLARE", "BEGIN"];

/// The body the cursor is in, when it's a function's dollar-quoted body
/// written in SQL: the byte range between its `$$` tags.
pub(super) fn sql_body_around(text: &str, lexed: &[Token], cursor: usize) -> Option<Range<usize>> {
    let index = lexed.iter().position(|token| {
        token.kind == TokenKind::String && token.range.start < cursor && cursor <= token.range.end
    })?;
    let body = between_dollar_tags(text, &lexed[index].range)?;
    if cursor < body.start || body.end < cursor {
        return None;
    }
    let word_before = lexed[..index]
        .iter()
        .rev()
        .find(|token| !token.is_trivia())?;
    let follows_as = text[word_before.range.clone()].eq_ignore_ascii_case("AS");
    (follows_as && !is_procedural(&text[body.clone()])).then_some(body)
}

/// The range between the opening `$tag$` of the dollar-quoted string at
/// `quoted` and its closing tag, or the string's end if it isn't closed yet.
fn between_dollar_tags(text: &str, quoted: &Range<usize>) -> Option<Range<usize>> {
    let string = &text[quoted.clone()];
    if !string.starts_with('$') {
        return None;
    }
    let tag_len = string[1..].find('$')? + 2;
    let tag = &string[..tag_len];
    let closed = string.len() >= 2 * tag_len && string.ends_with(tag);
    let end = if closed {
        quoted.end - tag_len
    } else {
        quoted.end
    };
    Some(quoted.start + tag_len..end)
}

/// Whether a body is written in a procedural language: it starts with
/// `DECLARE`, `BEGIN` or a `<<label>>`.
fn is_procedural(body: &str) -> bool {
    let body = body.trim_start();
    let first_word = body
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default();
    body.starts_with("<<")
        || PROCEDURAL_STARTS
            .iter()
            .any(|start| start.eq_ignore_ascii_case(first_word))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dialect, tokenize};

    fn body_at(sql: &str) -> Option<String> {
        let cursor = sql.find('|').expect("a | marks the cursor");
        let text = sql.replacen('|', "", 1);
        let lexed = tokenize(&text, Dialect::Postgres);
        sql_body_around(&text, &lexed, cursor).map(|body| text[body].to_string())
    }

    #[test]
    fn finds_the_sql_between_the_tags() {
        let body = body_at("CREATE FUNCTION f() RETURNS int AS $fn$ SELECT | $fn$ LANGUAGE sql");
        assert_eq!(body.as_deref(), Some(" SELECT  "));
    }

    #[test]
    fn a_body_still_being_typed_runs_to_the_end() {
        let body = body_at("CREATE FUNCTION f() RETURNS int AS $$ SELECT |");
        assert_eq!(body.as_deref(), Some(" SELECT "));
    }

    #[test]
    fn leaves_procedural_bodies_and_plain_strings_alone() {
        assert_eq!(body_at("DO $$ BEGIN UPDATE t SET | END $$"), None);
        assert_eq!(
            body_at("CREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN |; END $$"),
            None
        );
        assert_eq!(body_at("SELECT $$ SELECT | $$"), None);
        assert_eq!(
            body_at("CREATE FUNCTION f() RETURNS int AS $$| SELECT 1 $$"),
            Some(" SELECT 1 ".to_string())
        );
    }
}
