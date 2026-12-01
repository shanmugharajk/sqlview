//! Tables completion knows of beyond the loaded schema: those the script
//! itself creates before the cursor, and the built-in ones: SQLite's
//! `sqlite_master`, and table-valued functions like `json_each`.

use std::sync::LazyLock;

use crate::schema::{ColumnInfo, Relation, RelationKind};
use crate::statements::split_lexed;
use crate::tokens::{TokenList, Tokens};
use crate::{Dialect, Token, TokenKind};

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
    static POSTGRES: LazyLock<Vec<(String, Relation)>> = LazyLock::new(|| {
        let function = |name: &str, columns: &[&str]| {
            (
                "pg_catalog".to_string(),
                relation(name, RelationKind::View, columns),
            )
        };
        vec![
            function("json_each", &["key", "value"]),
            function("jsonb_each", &["key", "value"]),
            function("json_each_text", &["key", "value"]),
            function("jsonb_each_text", &["key", "value"]),
            function("json_array_elements", &["value"]),
            function("jsonb_array_elements", &["value"]),
            function("json_array_elements_text", &["value"]),
            function("jsonb_array_elements_text", &["value"]),
        ]
    });
    match dialect {
        Dialect::Sqlite => &SQLITE,
        Dialect::Postgres => &POSTGRES,
    }
}

/// Whether `name` is a built-in function called with arguments where a
/// table goes (`json_each(…)`): the built-ins that aren't catalog tables.
pub(super) fn is_table_function(name: &str, dialect: Dialect) -> bool {
    built_in(dialect)
        .iter()
        .any(|(_, relation)| relation.name == name && relation.kind == RelationKind::View)
}

/// The tables and views `script` (the text before the cursor's statement,
/// lexed into `lexed`) creates: `CREATE TABLE t (a, b)`,
/// `CREATE TABLE t AS SELECT …`, `CREATE VIEW v AS …`.
pub(super) fn created_by(
    script: &str,
    lexed: &[Token],
    dialect: Dialect,
) -> Vec<(String, Relation)> {
    // Cheap check first, faster than walking the tokens: most scripts create
    // nothing, and a `create` in a string only costs the token check below.
    if !script.to_ascii_uppercase().contains("CREATE") {
        return Vec::new();
    }
    split_lexed(script, lexed)
        .into_iter()
        .filter_map(|range| created(&script[range], dialect))
        .collect()
}

/// The relation one `CREATE TABLE` or `CREATE VIEW` statement makes, if it is one.
fn created(statement: &str, dialect: Dialect) -> Option<(String, Relation)> {
    // Cheap check first, before lexing: most statements create nothing.
    let starts_creating = statement
        .get(..6)
        .is_some_and(|word| word.eq_ignore_ascii_case("CREATE"));
    if !starts_creating {
        return None;
    }
    let list = TokenList::new(statement, dialect);
    let tokens = list.all();
    if !tokens.is(0, "CREATE") {
        return None;
    }
    let mut index = 1;
    let temporary = tokens.is_any(1, &["TEMP", "TEMPORARY"]);
    if temporary {
        index += 1;
    }
    let kind = if tokens.is(index, "TABLE") {
        RelationKind::Table
    } else if tokens.is(index, "VIEW") {
        RelationKind::View
    } else {
        return None;
    };
    index += 1;
    if tokens.is(index, "IF") {
        index += 3; // IF NOT EXISTS
    }
    let qualified = tokens.kind(index + 1) == Some(TokenKind::Dot);
    let (namespace, table, after) = if qualified {
        (tokens.name(index)?, tokens.name(index + 2)?, index + 3)
    } else if temporary {
        ("temp".to_string(), tokens.name(index)?, index + 1)
    } else {
        (
            dialect.default_namespace().to_string(),
            tokens.name(index)?,
            index + 1,
        )
    };
    // `CREATE TABLE t (…)` defines its columns; `CREATE … t AS SELECT …` takes the query's.
    let defines = kind == RelationKind::Table && tokens.kind(after) == Some(TokenKind::OpenParen);
    let columns = if defines {
        crate::scope::defined_columns(tokens, after)
    } else {
        query_columns(tokens, dialect)
    };
    let names: Vec<&str> = columns.iter().map(String::as_str).collect();
    Some((namespace, relation(&table, kind, &names)))
}

/// The output columns of the query in `CREATE … AS SELECT …`, the statement's `tokens`.
fn query_columns(tokens: Tokens, dialect: Dialect) -> Vec<String> {
    let Some(select) = (0..tokens.len()).find(|&index| tokens.is(index, "SELECT")) else {
        return Vec::new();
    };
    let query = &tokens.text()[tokens[select].range.start..];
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
