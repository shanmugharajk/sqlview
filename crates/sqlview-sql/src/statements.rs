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
    let tokens = tokenize(text, dialect);
    let mut statements = Vec::new();
    let mut current = StatementScanner::default();

    for token in tokens.iter().filter(|token| !token.is_trivia()) {
        if token.kind == TokenKind::Semicolon && !current.inside_body() {
            statements.extend(current.finish());
            current = StatementScanner::default();
        } else {
            current.push(token, text);
        }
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
    let statements = split_statements(text, dialect);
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
    /// How many `BEGIN`/`CASE` blocks are open inside a trigger or function body.
    open_blocks: usize,
    /// Whether this statement can have a body (`CREATE TRIGGER`, `CREATE FUNCTION`).
    has_body: bool,
    /// The previous word, uppercased, to spot `BEGIN ATOMIC`.
    previous_word: Option<String>,
}

const LEADING_WORDS_TO_KEEP: usize = 4;

impl StatementScanner {
    fn push(&mut self, token: &Token, text: &str) {
        let range = self.range.get_or_insert(token.range.clone());
        range.end = token.range.end;

        if token.kind != TokenKind::Word {
            self.previous_word = None;
            return;
        }
        let word = text[token.range.clone()].to_ascii_uppercase();
        if self.leading_words.len() < LEADING_WORDS_TO_KEEP {
            self.leading_words.push(word.clone());
            self.has_body = self.starts_with_body_statement();
        }
        if self.has_body {
            self.track_blocks(&word);
        }
        self.previous_word = Some(word);
    }

    /// `CREATE [TEMP] TRIGGER` (SQLite), or `CREATE [OR REPLACE] FUNCTION|PROCEDURE`
    /// (Postgres, whose SQL-standard bodies use `BEGIN ATOMIC … END`).
    fn starts_with_body_statement(&self) -> bool {
        let words: Vec<&str> = self.leading_words.iter().map(String::as_str).collect();
        let Some(("CREATE", rest)) = words.split_first().map(|(first, rest)| (*first, rest)) else {
            return false;
        };
        let rest: Vec<&str> = rest
            .iter()
            .copied()
            .filter(|word| !matches!(*word, "TEMP" | "TEMPORARY" | "OR" | "REPLACE"))
            .collect();
        matches!(rest.first(), Some(&("TRIGGER" | "FUNCTION" | "PROCEDURE")))
    }

    fn track_blocks(&mut self, word: &str) {
        match word {
            "BEGIN" | "CASE" => self.open_blocks += 1,
            "ATOMIC" if self.previous_word.as_deref() == Some("BEGIN") => {}
            "END" => self.open_blocks = self.open_blocks.saturating_sub(1),
            _ => {}
        }
    }

    fn inside_body(&self) -> bool {
        self.has_body && self.open_blocks > 0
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
