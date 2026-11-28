//! Formatting SQL on a hotkey.
//!
//! Callers only see `format(sql, dialect)`. It's built on the `sqlformat`
//! crate today; if that ever falls short for a dialect, it can be replaced
//! here without touching the editor.

use sqlformat::{FormatOptions, Indent, QueryParams};

use crate::{Dialect, TokenKind, tokenize};

/// `sql` laid out one clause per line, keywords in capitals, two-space
/// indents. Comments, strings and Postgres `$$` bodies are kept as written.
pub fn format(sql: &str, dialect: Dialect) -> String {
    // Function bodies can be PL/pgSQL or anything else; never reformat them.
    let (sql_with_placeholders, bodies) = set_aside_dollar_bodies(sql, dialect);
    let mut formatted = format_without_bodies(&sql_with_placeholders, dialect);
    for (index, body) in bodies.iter().enumerate() {
        formatted = formatted.replacen(&placeholder(index), body, 1);
    }
    formatted
}

fn format_without_bodies(sql: &str, dialect: Dialect) -> String {
    let options = FormatOptions {
        indent: Indent::Spaces(2),
        uppercase: Some(true),
        lines_between_queries: 2,
        max_inline_block: 60,
        max_inline_arguments: Some(60),
        max_inline_top_level: Some(60),
        joins_as_top_level: true,
        dialect: match dialect {
            Dialect::Postgres => sqlformat::Dialect::PostgreSql,
            Dialect::Sqlite => sqlformat::Dialect::Generic,
        },
        ..FormatOptions::default()
    };
    let formatted = sqlformat::format(sql, &QueryParams::None, &options);
    // Keep a trailing newline if there was one, so formatting doesn't move the cursor's line.
    if sql.ends_with('\n') && !formatted.ends_with('\n') {
        formatted + "\n"
    } else {
        formatted
    }
}

/// `sql` with each `$tag$ … $tag$` body replaced by a placeholder string,
/// and the bodies in order.
fn set_aside_dollar_bodies(sql: &str, dialect: Dialect) -> (String, Vec<String>) {
    let mut rewritten = String::with_capacity(sql.len());
    let mut bodies = Vec::new();
    for token in tokenize(sql, dialect) {
        let text = &sql[token.range];
        if token.kind == TokenKind::String && text.starts_with('$') {
            rewritten.push_str(&placeholder(bodies.len()));
            bodies.push(text.to_string());
        } else {
            rewritten.push_str(text);
        }
    }
    (rewritten, bodies)
}

/// A string literal that stands in for a body while formatting.
fn placeholder(index: usize) -> String {
    format!("'__sqlview_body_{index}__'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_clauses_and_capitalizes_keywords() {
        let formatted = format(
            "select o.id, c.name from orders o join customers c on c.id = o.customer_id where o.total > 10",
            Dialect::Postgres,
        );
        assert_eq!(
            formatted,
            "SELECT o.id, c.name\nFROM orders o\nJOIN customers c ON c.id = o.customer_id\nWHERE o.total > 10"
        );
    }

    #[test]
    fn keeps_comments_strings_and_dollar_bodies() {
        let sql = "-- totals\nselect 'it''s' as x; create function f() returns int as $$ select 1; $$ language sql";
        let formatted = format(sql, Dialect::Postgres);
        assert!(formatted.contains("-- totals"), "{formatted}");
        assert!(formatted.contains("'it''s'"), "{formatted}");
        assert!(
            formatted.contains("AS $$ select 1; $$"),
            "the body is untouched: {formatted}"
        );
    }
}
