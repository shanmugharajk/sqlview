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
use crate::{Dialect, TokenKind, tokenize};

/// The values each `CHECK` in `sql` allows, as (column, values). `sql` is a
/// whole `CREATE TABLE` or one constraint's definition; `columns` are the
/// table's column names.
pub fn allowed_values(sql: &str, columns: &[&str], dialect: Dialect) -> Vec<(String, Vec<String>)> {
    let tokens: Vec<crate::Token> = tokenize(sql, dialect)
        .into_iter()
        .filter(|token| !token.is_trivia())
        .collect();
    let mut found = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let is_check =
            token.kind == TokenKind::Word && sql[token.range.clone()].eq_ignore_ascii_case("CHECK");
        if !is_check || tokens.get(index + 1).map(|next| next.kind) != Some(TokenKind::OpenParen) {
            continue;
        }
        let condition = group_after(&tokens, index + 1);
        if !lists_allowed_values(sql, &tokens[condition.clone()]) {
            continue;
        }
        let mut named: Vec<&str> = Vec::new();
        let mut values = Vec::new();
        for token in &tokens[condition] {
            let text = &sql[token.range.clone()];
            match token.kind {
                TokenKind::Word | TokenKind::QuotedIdentifier => {
                    let name = text.trim_matches(['"', '`', '[', ']']);
                    if let Some(column) = columns
                        .iter()
                        .find(|column| column.eq_ignore_ascii_case(name))
                        && !named.contains(column)
                    {
                        named.push(column);
                    }
                }
                TokenKind::String => {
                    if let Some(value) = crate::scope::string_value(text)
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
fn lists_allowed_values(sql: &str, condition: &[crate::Token]) -> bool {
    const ALLOWED_WORDS: &[&str] = &["IN", "OR", "ANY", "ARRAY"];
    condition.iter().enumerate().all(|(index, token)| {
        let text = &sql[token.range.clone()];
        match token.kind {
            TokenKind::Operator => matches!(text, "=" | "::"),
            TokenKind::Word if crate::is_keyword(text, crate::Dialect::Postgres) => {
                ALLOWED_WORDS
                    .iter()
                    .any(|word| word.eq_ignore_ascii_case(text))
                    || is_type_after_cast(sql, condition, index)
            }
            // A name followed by `(` is a function call.
            TokenKind::Word => {
                condition.get(index + 1).map(|next| next.kind) != Some(TokenKind::OpenParen)
            }
            _ => true,
        }
    })
}

/// Whether the word at `index` is the type in `'x'::text`.
fn is_type_after_cast(sql: &str, condition: &[crate::Token], index: usize) -> bool {
    index > 0 && &sql[condition[index - 1].range.clone()] == "::"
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

/// The token indexes inside the parentheses that open at `open`.
fn group_after(tokens: &[crate::Token], open: usize) -> std::ops::Range<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            TokenKind::OpenParen => depth += 1,
            TokenKind::CloseParen => {
                depth -= 1;
                if depth == 0 {
                    return open + 1..index;
                }
            }
            _ => {}
        }
    }
    open + 1..tokens.len()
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
