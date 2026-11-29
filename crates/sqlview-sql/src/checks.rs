//! Reading the values a `CHECK` constraint allows.
//!
//! Many schemas restrict a text column to a few values with a check instead
//! of an enum type. Knowing them lets completion offer `'pending'` after
//! `status = `. Both of these say the same:
//!
//! ```sql
//! status TEXT CHECK (status IN ('pending', 'paid'))           -- as written
//! CHECK ((status = ANY (ARRAY['pending'::text, 'paid'::text]))) -- as Postgres prints it
//! ```
//!
//! The rule: a `CHECK` whose condition names exactly one of the table's
//! columns, and lists two or more strings, allows those strings for that
//! column. Checks like `email LIKE '%@%'` (one string) or comparisons between
//! two columns don't qualify.

use crate::schema::ColumnInfo;
use crate::tokens::{TokenList, Tokens};
use crate::{Dialect, TokenKind};

/// The values each `CHECK` in `sql` allows, as (column, values). `sql` is a
/// whole `CREATE TABLE` or one constraint's definition; `columns` are the
/// table's column names.
pub fn allowed_values(sql: &str, columns: &[&str], dialect: Dialect) -> Vec<(String, Vec<String>)> {
    let list = TokenList::new(sql, dialect);
    let tokens = list.all();
    let mut found = Vec::new();
    for index in 0..tokens.len() {
        if !tokens.is(index, "CHECK") || tokens.kind(index + 1) != Some(TokenKind::OpenParen) {
            continue;
        }
        let open = index + 1;
        let condition = open + 1..tokens.matching(open).unwrap_or(tokens.len());
        if !lists_allowed_values(tokens, condition.clone()) {
            continue;
        }
        let mut named: Vec<&str> = Vec::new();
        let mut values = Vec::new();
        for at in condition {
            let text = tokens.text_of(at);
            match tokens.kind(at) {
                Some(TokenKind::Word | TokenKind::QuotedIdentifier) => {
                    let name = text.trim_matches(['"', '`', '[', ']']);
                    if let Some(column) = columns
                        .iter()
                        .find(|column| column.eq_ignore_ascii_case(name))
                        && !named.contains(column)
                    {
                        named.push(column);
                    }
                }
                Some(TokenKind::String) => {
                    if let Some(value) = crate::quoting::string_value(text)
                        && !values.contains(&value)
                    {
                        values.push(value);
                    }
                }
                _ => {}
            }
        }
        if let ([column], true) = (named.as_slice(), values.len() >= 2) {
            found.push((column.to_string(), values));
        }
    }
    found
}

/// Whether a condition can only mean "one of these values": built from
/// `IN (…)`, `= ANY (ARRAY[…])`, `=` and `OR`. `NOT IN`, `<>`, `LIKE`, a
/// range or a function call means something else.
fn lists_allowed_values(tokens: Tokens, condition: std::ops::Range<usize>) -> bool {
    const ALLOWED_WORDS: &[&str] = &["IN", "OR", "ANY", "ARRAY"];
    let end = condition.end;
    condition.into_iter().all(|index| {
        let text = tokens.text_of(index);
        match tokens.kind(index) {
            Some(TokenKind::Operator) => matches!(text, "=" | "::"),
            Some(TokenKind::Word) if crate::is_keyword(text, crate::Dialect::Postgres) => {
                tokens.is_any(index, ALLOWED_WORDS) || is_type_after_cast(tokens, index)
            }
            // A name followed by `(` is a function call.
            Some(TokenKind::Word) => {
                index + 1 >= end || tokens.kind(index + 1) != Some(TokenKind::OpenParen)
            }
            _ => true,
        }
    })
}

/// Whether the word at `index` is the type in `'x'::text`.
fn is_type_after_cast(tokens: Tokens, index: usize) -> bool {
    index > 0 && tokens.text_of(index - 1) == "::"
}

/// Records on `columns` the values each `CHECK` in `sql` allows, leaving
/// alone columns that already know theirs (from an enum type).
pub fn fill_allowed_values(columns: &mut [ColumnInfo], sql: &str, dialect: Dialect) {
    let names: Vec<&str> = columns.iter().map(|column| column.name.as_str()).collect();
    for (name, values) in allowed_values(sql, &names, dialect) {
        if let Some(column) = columns.iter_mut().find(|column| column.name == name)
            && column.values.is_empty()
        {
            column.values = values;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::allowed_values;
    use crate::Dialect;

    const COLUMNS: &[&str] = &["id", "status", "email"];

    #[test]
    fn reads_an_in_list_as_written() {
        let sql = "CREATE TABLE t (id INTEGER, status TEXT CHECK (status IN ('pending', 'paid', 'it''s')), email TEXT)";
        assert_eq!(
            allowed_values(sql, COLUMNS, Dialect::Sqlite),
            [(
                "status".to_string(),
                vec!["pending".into(), "paid".into(), "it's".into()]
            )]
        );
    }

    #[test]
    fn reads_postgres_own_form() {
        let sql = "CHECK ((status = ANY (ARRAY['pending'::text, 'paid'::text])))";
        assert_eq!(
            allowed_values(sql, COLUMNS, Dialect::Postgres),
            [("status".to_string(), vec!["pending".into(), "paid".into()])]
        );
    }

    #[test]
    fn ignores_checks_that_forbid_values_or_match_patterns() {
        for sql in [
            "CHECK (status NOT IN ('deleted', 'banned'))",
            "CHECK (status <> 'a' AND status <> 'b')",
            "CHECK (code LIKE 'A%' OR code LIKE 'B%')",
            "CHECK (strftime('%Y', created) >= '2000')",
        ] {
            assert!(
                allowed_values(sql, &["status", "code", "created"], Dialect::Sqlite).is_empty(),
                "{sql}"
            );
        }
        assert_eq!(
            allowed_values(
                "CHECK (status = 'a' OR status = 'b')",
                &["status"],
                Dialect::Sqlite
            ),
            [("status".to_string(), vec!["a".into(), "b".into()])]
        );
    }

    #[test]
    fn ignores_checks_that_dont_list_values() {
        let sql = "CREATE TABLE t (email TEXT CHECK (email LIKE '%@%'), id INT CHECK (id > 0), CHECK (status <> email OR status IN ('a', 'b')))";
        assert!(allowed_values(sql, COLUMNS, Dialect::Sqlite).is_empty());
    }
}
