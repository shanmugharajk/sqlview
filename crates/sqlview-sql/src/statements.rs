//! Finding the statements in a script, and the one under the cursor.

use std::ops::Range;

use crate::{Dialect, Token, TokenKind, tokenize};

/// The byte ranges of the statements in `text`, in order.
///
/// A range starts at the statement's first token and ends after its last one,
/// without the `;` and without surrounding whitespace or comments. Semicolons
/// inside strings, comments, SQLite trigger bodies and Postgres `BEGIN ATOMIC`
/// bodies don't end a statement.
pub fn split_statements(text: &str, dialect: Dialect) -> Vec<Range<usize>> {
    split_lexed(text, &tokenize(text, dialect))
}

/// [`split_statements`], for a text already lexed into `tokens`.
pub(crate) fn split_lexed(text: &str, tokens: &[Token]) -> Vec<Range<usize>> {
    let meaningful: Vec<&Token> = tokens.iter().filter(|token| !token.is_trivia()).collect();
    let mut statements = Vec::new();
    let mut current = StatementScanner::default();

    for (index, token) in meaningful.iter().enumerate() {
        if token.kind == TokenKind::Semicolon && !current.inside_body() {
            statements.extend(current.finish());
            current = StatementScanner::default();
            continue;
        }
        let ends_statement = meaningful
            .get(index + 1)
            .is_none_or(|next| next.kind == TokenKind::Semicolon);
        current.push(token, text, ends_statement);
    }
    statements.extend(current.finish());
    statements
}

/// The statement the cursor at `offset` belongs to.
///
/// Each statement owns the text from its start up to the start of the next
/// one, so a cursor just after a `;`, or on a blank line below a statement,
/// picks that statement. A cursor above the first statement picks the first.
pub fn statement_at(text: &str, offset: usize, dialect: Dialect) -> Option<Range<usize>> {
    statement_at_lexed(text, &tokenize(text, dialect), offset)
}

/// [`statement_at`], for a text already lexed into `tokens`.
pub(crate) fn statement_at_lexed(
    text: &str,
    tokens: &[Token],
    offset: usize,
) -> Option<Range<usize>> {
    let statements = split_lexed(text, tokens);
    let owner = statements
        .iter()
        .rposition(|statement| statement.start <= offset)
        .unwrap_or(0);
    statements.into_iter().nth(owner)
}

/// Follows one statement's tokens, tracking whether we're inside a body whose
/// semicolons belong to the statement.
#[derive(Default)]
struct StatementScanner {
    range: Option<Range<usize>>,
    /// The first few words, uppercased, to recognise `CREATE … TRIGGER` and friends.
    leading_words: Vec<String>,
    body: Body,
}

/// Where we are relative to a trigger or function body.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Body {
    /// This statement has no body (most statements).
    #[default]
    None,
    /// A `CREATE TRIGGER`/`FUNCTION`/`PROCEDURE` whose `BEGIN` hasn't come yet.
    Expected,
    /// Inside `BEGIN … END`, with this many `CASE … END` blocks open.
    Open { open_cases: usize },
    /// After the body's final `END`.
    Closed,
}

const LEADING_WORDS_TO_KEEP: usize = 4;

impl StatementScanner {
    /// Adds a token. `ends_statement` says whether a `;` or the end of the text follows it.
    fn push(&mut self, token: &Token, text: &str, ends_statement: bool) {
        let range = self.range.get_or_insert(token.range.clone());
        range.end = token.range.end;
        if token.kind != TokenKind::Word {
            return;
        }
        let word = &text[token.range.clone()];
        if self.leading_words.len() < LEADING_WORDS_TO_KEEP {
            self.leading_words.push(word.to_ascii_uppercase());
            if self.body == Body::None && self.starts_with_body_statement() {
                self.body = Body::Expected;
            }
        }
        self.track_body(word, ends_statement);
    }

    /// `CREATE [TEMP] TRIGGER` (SQLite), or `CREATE [OR REPLACE] FUNCTION|PROCEDURE`
    /// (Postgres, whose SQL-standard bodies use `BEGIN ATOMIC … END`).
    fn starts_with_body_statement(&self) -> bool {
        let mut words = self
            .leading_words
            .iter()
            .map(String::as_str)
            .filter(|word| !matches!(*word, "TEMP" | "TEMPORARY" | "OR" | "REPLACE"));
        words.next() == Some("CREATE")
            && matches!(words.next(), Some("TRIGGER" | "FUNCTION" | "PROCEDURE"))
    }

    /// The body opens at its first `BEGIN`. Inside it, `CASE … END` pairs nest,
    /// and the body closes at an `END` that ends the statement. A column that
    /// happens to be called `begin` or `end` doesn't fool it.
    fn track_body(&mut self, word: &str, ends_statement: bool) {
        let is = |keyword: &str| word.eq_ignore_ascii_case(keyword);
        self.body = match self.body {
            Body::Expected if is("BEGIN") => Body::Open { open_cases: 0 },
            Body::Open { open_cases } if is("CASE") => Body::Open {
                open_cases: open_cases + 1,
            },
            Body::Open { open_cases } if is("END") && open_cases > 0 => Body::Open {
                open_cases: open_cases - 1,
            },
            Body::Open { open_cases: 0 } if is("END") && ends_statement => Body::Closed,
            unchanged => unchanged,
        };
    }

    fn inside_body(&self) -> bool {
        matches!(self.body, Body::Open { .. })
    }

    fn finish(self) -> Option<Range<usize>> {
        self.range
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn statements(text: &str, dialect: Dialect) -> Vec<&str> {
        split_statements(text, dialect)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn splits_on_semicolons_outside_strings_and_comments() {
        let sql = "SELECT 1; -- a; comment\nSELECT ';' ;\n\nSELECT 3";
        assert_eq!(
            statements(sql, Dialect::Sqlite),
            vec!["SELECT 1", "SELECT ';'", "SELECT 3"]
        );
    }

    #[test]
    fn empty_statements_are_skipped() {
        assert_eq!(
            statements(";;  ; SELECT 1;;", Dialect::Sqlite),
            vec!["SELECT 1"]
        );
        assert!(statements("  -- only a comment\n", Dialect::Sqlite).is_empty());
    }

    #[test]
    fn sqlite_trigger_body_is_one_statement() {
        let sql = "CREATE TEMP TRIGGER t AFTER INSERT ON a BEGIN \
                   UPDATE b SET n = CASE WHEN n > 0 THEN n ELSE 0 END; \
                   INSERT INTO log VALUES (1); \
                   END; SELECT 1";
        let found = statements(sql, Dialect::Sqlite);
        assert_eq!(found.len(), 2);
        assert!(found[0].ends_with("END"));
        assert_eq!(found[1], "SELECT 1");
    }

    #[test]
    fn columns_named_begin_or_end_inside_a_trigger_dont_confuse_it() {
        let sql = "CREATE TRIGGER t AFTER INSERT ON a BEGIN \
                   INSERT INTO log (begin, \"end\") VALUES (1, 2); \
                   UPDATE log SET end = 3; \
                   END; SELECT 1; SELECT 2";
        let found = statements(sql, Dialect::Sqlite);
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(found[1], "SELECT 1");
    }

    #[test]
    fn postgres_function_bodies_are_one_statement() {
        let dollar =
            "CREATE FUNCTION f() RETURNS int AS $$ SELECT 1; SELECT 2; $$ LANGUAGE sql; SELECT f()";
        assert_eq!(statements(dollar, Dialect::Postgres).len(), 2);

        let atomic = "CREATE OR REPLACE FUNCTION g() RETURNS int LANGUAGE sql \
                      BEGIN ATOMIC SELECT 1; SELECT 2; END; SELECT g()";
        let found = statements(atomic, Dialect::Postgres);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1], "SELECT g()");
    }

    #[test]
    fn transaction_begin_is_not_a_body() {
        assert_eq!(
            statements("BEGIN; UPDATE a SET x = 1; COMMIT;", Dialect::Postgres),
            vec!["BEGIN", "UPDATE a SET x = 1", "COMMIT"]
        );
    }

    #[test]
    fn statement_under_the_cursor() {
        let sql = "SELECT 1;\n\nSELECT 2;  \nSELECT 3";
        let at = |offset| statement_at(sql, offset, Dialect::Sqlite).map(|range| &sql[range]);
        assert_eq!(at(0), Some("SELECT 1"));
        assert_eq!(at(9), Some("SELECT 1"), "right after the semicolon");
        assert_eq!(at(10), Some("SELECT 1"), "on the blank line below");
        assert_eq!(at(11), Some("SELECT 2"));
        assert_eq!(at(sql.len()), Some("SELECT 3"));
        assert_eq!(statement_at("   ", 1, Dialect::Sqlite), None);
    }
}
