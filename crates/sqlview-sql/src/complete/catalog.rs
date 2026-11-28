//! Tables completion knows of beyond the loaded schema: those the script
//! itself creates before the cursor, and SQLite's built-in ones
//! (`sqlite_master`, and table-valued functions like `json_each`).

use std::sync::LazyLock;

use crate::schema::{ColumnInfo, Relation, RelationKind};
use crate::{Dialect, split_statements};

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
    let words: Vec<&str> = statement
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|word| !word.is_empty())
        .collect();
    let upper = |index: usize| words.get(index).map(|word| word.to_ascii_uppercase());
    if upper(0).as_deref() != Some("CREATE") {
        return None;
    }
    let mut index = 1;
    let temporary = matches!(upper(1).as_deref(), Some("TEMP" | "TEMPORARY"));
    if temporary {
        index += 1;
    }
    let kind = match upper(index).as_deref() {
        Some("TABLE") => RelationKind::Table,
        Some("VIEW") => RelationKind::View,
        _ => return None,
    };
    index += 1;
    if upper(index).as_deref() == Some("IF") {
        index += 3;
    }
    let written = words
        .get(index)?
        .trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']');
    let (namespace, name) = match written.split_once('.') {
        Some((namespace, name)) => (namespace.to_string(), name.to_string()),
        None if temporary => ("temp".to_string(), written.to_string()),
        None => (dialect.default_namespace().to_string(), written.to_string()),
    };
    // `CREATE TABLE t (…)` defines its columns; `CREATE … t AS SELECT …` takes the query's.
    let after_name = statement
        .to_ascii_lowercase()
        .find(&written.to_ascii_lowercase())
        .map_or("", |at| &statement[at + written.len()..]);
    let columns = match after_name
        .trim_start_matches(['"', '`', ']', ' ', '\n', '\t'])
        .starts_with('(')
    {
        true if kind == RelationKind::Table => defined_columns(after_name)?,
        _ => query_columns(statement, dialect),
    };
    let names: Vec<&str> = columns.iter().map(String::as_str).collect();
    Some((namespace, relation(&name, kind, &names)))
}

/// The columns a `CREATE TABLE t (…)` defines: each item's first word, but
/// for table constraints.
fn defined_columns(statement: &str) -> Option<Vec<String>> {
    let open = statement.find('(')?;
    let mut depth = 0usize;
    let mut items = vec![String::new()];
    for c in statement[open + 1..].chars() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => break,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                items.push(String::new());
                continue;
            }
            _ => {}
        }
        if depth == 0 {
            items.last_mut().expect("never empty").push(c);
        }
    }
    const CONSTRAINTS: &[&str] = &["PRIMARY", "FOREIGN", "UNIQUE", "CHECK", "CONSTRAINT"];
    let columns: Vec<String> = items
        .iter()
        .filter_map(|item| item.split_whitespace().next())
        .filter(|word| {
            !CONSTRAINTS
                .iter()
                .any(|constraint| constraint.eq_ignore_ascii_case(word))
        })
        .map(|word| {
            word.trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']')
                .to_string()
        })
        .collect();
    (!columns.is_empty()).then_some(columns)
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
