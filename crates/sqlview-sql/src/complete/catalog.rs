//! Tables completion knows of beyond the loaded schema: those the script
//! itself creates before the cursor, and SQLite's built-in ones
//! (`sqlite_master`, and table-valued functions like `json_each`).

use std::sync::LazyLock;

use crate::schema::{ColumnInfo, Relation, RelationKind};
use crate::{Dialect, Token, TokenKind, split_statements, tokenize};

/// The built-in tables and table-valued functions of `dialect`, by namespace.
pub(super) fn built_in(dialect: Dialect) -> &'static [(String, Relation)] {
    static SQLITE: LazyLock<Vec<(String, Relation)>> = LazyLock::new(|| {
        let catalog_values = ["table", "index", "view", "trigger"];
        let catalog = |name: &str| {
            let mut relation = relation(
                name,
                RelationKind::Table,
                &["type", "name", "tbl_name", "rootpage", "sql"],
            );
            relation.columns[0].values = catalog_values
                .iter()
                .map(|value| value.to_string())
                .collect();
            relation
        };
        let json = [
            "key", "value", "type", "atom", "id", "parent", "fullkey", "path",
        ];
        vec![
            ("main".into(), catalog("sqlite_master")),
            ("main".into(), catalog("sqlite_schema")),
            ("temp".into(), catalog("sqlite_temp_master")),
            (
                "main".into(),
                relation("json_each", RelationKind::View, &json),
            ),
            (
                "main".into(),
                relation("json_tree", RelationKind::View, &json),
            ),
            (
                "main".into(),
                relation(
                    "pragma_table_info",
                    RelationKind::View,
                    &["cid", "name", "type", "notnull", "dflt_value", "pk"],
                ),
            ),
            (
                "main".into(),
                relation(
                    "pragma_index_list",
                    RelationKind::View,
                    &["seq", "name", "unique", "origin", "partial"],
                ),
            ),
            (
                "main".into(),
                relation(
                    "pragma_foreign_key_list",
                    RelationKind::View,
                    &[
                        "id",
                        "seq",
                        "table",
                        "from",
                        "to",
                        "on_update",
                        "on_delete",
                        "match",
                    ],
                ),
            ),
        ]
    });
    match dialect {
        Dialect::Sqlite => &SQLITE,
        Dialect::Postgres => &[],
    }
}

/// Whether a built-in relation is a function called with arguments (`json_each(…)`).
pub(super) fn is_table_function(name: &str) -> bool {
    name.starts_with("json_") || name.starts_with("pragma_")
}

/// The tables and views `script` (the text before the cursor's statement)
/// creates: `CREATE TABLE t (a, b)`, `CREATE TABLE t AS SELECT …`, `CREATE VIEW v AS …`.
pub(super) fn created_by(script: &str, dialect: Dialect) -> Vec<(String, Relation)> {
    // Cheap check first: most scripts create nothing.
    if !script.to_ascii_uppercase().contains("CREATE") {
        return Vec::new();
    }
    split_statements(script, dialect)
        .into_iter()
        .filter_map(|range| created(&script[range], dialect))
        .collect()
}

/// The relation one `CREATE TABLE` or `CREATE VIEW` statement makes, if it is one.
fn created(statement: &str, dialect: Dialect) -> Option<(String, Relation)> {
    let tokens: Vec<Token> = tokenize(statement, dialect)
        .into_iter()
        .filter(|token| !token.is_trivia())
        .collect();
    let word = |index: usize| {
        tokens
            .get(index)
            .filter(|token| token.kind == TokenKind::Word)
            .map(|token| statement[token.range.clone()].to_ascii_uppercase())
    };
    let name = |index: usize| {
        let token = tokens.get(index)?;
        let text = &statement[token.range.clone()];
        match token.kind {
            TokenKind::Word => Some(text.to_string()),
            TokenKind::QuotedIdentifier => Some(crate::scope::unquote(text)),
            _ => None,
        }
    };
    if word(0).as_deref() != Some("CREATE") {
        return None;
    }
    let mut index = 1;
    let temporary = matches!(word(1).as_deref(), Some("TEMP" | "TEMPORARY"));
    if temporary {
        index += 1;
    }
    let kind = match word(index).as_deref() {
        Some("TABLE") => RelationKind::Table,
        Some("VIEW") => RelationKind::View,
        _ => return None,
    };
    index += 1;
    if word(index).as_deref() == Some("IF") {
        index += 3; // IF NOT EXISTS
    }
    let qualified = tokens.get(index + 1).map(|token| token.kind) == Some(TokenKind::Dot);
    let (namespace, table, after) = if qualified {
        (name(index)?, name(index + 2)?, index + 3)
    } else if temporary {
        ("temp".to_string(), name(index)?, index + 1)
    } else {
        (
            dialect.default_namespace().to_string(),
            name(index)?,
            index + 1,
        )
    };
    // `CREATE TABLE t (…)` defines its columns; `CREATE … t AS SELECT …` takes the query's.
    let defines = kind == RelationKind::Table
        && tokens.get(after).map(|token| token.kind) == Some(TokenKind::OpenParen);
    let columns = if defines {
        defined_columns(statement, &tokens, after)
    } else {
        query_columns(statement, dialect)
    };
    let names: Vec<&str> = columns.iter().map(String::as_str).collect();
    Some((namespace, relation(&table, kind, &names)))
}

/// The columns `CREATE TABLE t (…)` defines, its `(` at token `open`: each
/// item's first name, but for table constraints.
fn defined_columns(statement: &str, tokens: &[Token], open: usize) -> Vec<String> {
    const CONSTRAINTS: &[&str] = &["PRIMARY", "FOREIGN", "UNIQUE", "CHECK", "CONSTRAINT"];
    let mut columns = Vec::new();
    let mut depth = 0usize;
    let mut item_start = true;
    for token in &tokens[open..] {
        let text = &statement[token.range.clone()];
        match token.kind {
            TokenKind::OpenParen => depth += 1,
            TokenKind::CloseParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            TokenKind::Comma if depth == 1 => {
                item_start = true;
                continue;
            }
            TokenKind::Word | TokenKind::QuotedIdentifier if depth == 1 && item_start => {
                let constraint = token.kind == TokenKind::Word
                    && CONSTRAINTS
                        .iter()
                        .any(|word| word.eq_ignore_ascii_case(text));
                if !constraint {
                    columns.push(crate::scope::unquote_if_quoted(text, token.kind));
                }
            }
            _ => {}
        }
        if depth >= 1 && token.kind != TokenKind::OpenParen {
            item_start = false;
        }
    }
    columns
}

/// The output columns of the query in `CREATE … AS SELECT …`.
fn query_columns(statement: &str, dialect: Dialect) -> Vec<String> {
    let upper = statement.to_ascii_uppercase();
    let Some(select) = upper.find("SELECT") else {
        return Vec::new();
    };
    let query = &statement[select..];
    crate::scope::analyze(query, query.len(), dialect).output_names
}

fn relation(name: &str, kind: RelationKind, columns: &[&str]) -> Relation {
    Relation {
        name: name.to_string(),
        kind,
        columns: columns
            .iter()
            .map(|column| ColumnInfo {
                name: column.to_string(),
                type_name: String::new(),
                nullable: true,
                values: Vec::new(),
            })
            .collect(),
        primary_key: Vec::new(),
        foreign_keys: Vec::new(),
        definition: None,
    }
}
