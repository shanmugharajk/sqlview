use super::joins::unique_alias;
use super::*;
use crate::schema::{ColumnInfo, ForeignKey, Namespace, Relation, RelationKind};
use crate::tokens::TokenList;

fn relation(
    name: &str,
    columns: &[&str],
    primary_key: &[&str],
    foreign_keys: Vec<ForeignKey>,
) -> Relation {
    Relation {
        name: name.into(),
        kind: RelationKind::Table,
        columns: columns
            .iter()
            .map(|column| ColumnInfo {
                name: column.to_string(),
                type_name: "integer".into(),
                nullable: true,
                values: Vec::new(),
            })
            .collect(),
        primary_key: primary_key
            .iter()
            .map(|column| column.to_string())
            .collect(),
        foreign_keys,
        definition: None,
    }
}

fn key(columns: &[&str], namespace: &str, table: &str, referenced: &[&str]) -> ForeignKey {
    ForeignKey {
        columns: columns.iter().map(|column| column.to_string()).collect(),
        referenced_namespace: namespace.into(),
        referenced_relation: table.into(),
        referenced_columns: referenced.iter().map(|column| column.to_string()).collect(),
    }
}

/// A small shop: customers ← orders ← order_lines ← line_notes (composite key).
fn shop() -> Schema {
    Schema {
        namespaces: vec![
            Namespace {
                functions: Vec::new(),
                objects: Vec::new(),
                name: "public".into(),
                relations: vec![relation(
                    "customers",
                    &["id", "name", "created_at"],
                    &["id"],
                    vec![],
                )],
            },
            Namespace {
                functions: Vec::new(),
                objects: Vec::new(),
                name: "sales".into(),
                relations: vec![
                    relation(
                        "orders",
                        &["id", "customer_id", "status", "created_at"],
                        &["id"],
                        vec![key(&["customer_id"], "public", "customers", &["id"])],
                    ),
                    relation(
                        "order_lines",
                        &["order_id", "line_no", "quantity"],
                        &["order_id", "line_no"],
                        vec![key(&["order_id"], "sales", "orders", &[])],
                    ),
                    relation(
                        "line_notes",
                        &["order_id", "line_no", "note"],
                        &[],
                        vec![key(
                            &["order_id", "line_no"],
                            "sales",
                            "order_lines",
                            &["order_id", "line_no"],
                        )],
                    ),
                ],
            },
        ],
    }
}

/// The labels suggested at the `|`.
fn labels(sql: &str) -> Vec<String> {
    let cursor = sql.find('|').expect("a | marks the cursor");
    let text = sql.replacen('|', "", 1);
    complete(&text, cursor, &shop().into(), Dialect::Postgres)
        .suggestions
        .into_iter()
        .map(|suggestion| suggestion.label)
        .collect()
}

#[test]
fn an_alias_lists_exactly_its_tables_columns() {
    assert_eq!(
        labels("SELECT o.| FROM sales.orders o JOIN customers c ON true"),
        ["id", "customer_id", "status", "created_at"],
        "in the table's own order"
    );
    assert_eq!(
        labels("SELECT c.na| FROM sales.orders o, customers c"),
        ["name"]
    );
}

#[test]
fn shared_column_names_are_offered_qualified() {
    let suggestions =
        labels("SELECT | FROM sales.orders o JOIN customers c ON c.id = o.customer_id");
    assert!(suggestions.contains(&"o.id".to_string()));
    assert!(suggestions.contains(&"c.id".to_string()));
    assert!(
        suggestions.contains(&"status".to_string()),
        "unique names stay short"
    );
    assert!(!suggestions.contains(&"id".to_string()));
}

#[test]
fn after_join_offers_whole_clauses_from_foreign_keys_both_ways() {
    let suggestions = labels("SELECT * FROM sales.orders o JOIN |");
    assert_eq!(
        suggestions[0], "customers c ON c.id = o.customer_id",
        "{suggestions:?}"
    );
    assert!(
        suggestions.contains(&"sales.order_lines ol ON ol.order_id = o.id".to_string()),
        "{suggestions:?}"
    );
}

#[test]
fn after_on_offers_the_foreign_key_condition_first() {
    let suggestions = labels("SELECT * FROM customers c JOIN sales.orders o ON |");
    assert_eq!(suggestions[0], "o.customer_id = c.id");
}

#[test]
fn composite_foreign_keys_join_on_every_column() {
    let suggestions = labels("SELECT * FROM sales.order_lines l JOIN sales.line_notes n ON |");
    assert_eq!(
        suggestions[0],
        "n.order_id = l.order_id AND n.line_no = l.line_no"
    );
}

#[test]
fn on_joins_the_table_at_the_cursor_not_the_last_one() {
    let suggestions = labels(
        "SELECT * FROM customers c JOIN sales.orders o ON | JOIN sales.order_lines l ON l.order_id = o.id",
    );
    assert_eq!(suggestions[0], "o.customer_id = c.id");
    let in_subquery = labels("SELECT (SELECT 1 FROM customers c JOIN sales.orders o ON |) FROM x");
    assert_eq!(in_subquery[0], "o.customer_id = c.id");
}

#[test]
fn the_table_being_typed_is_not_a_taken_alias() {
    let suggestions = labels("SELECT * FROM sales.orders o JOIN c|");
    assert_eq!(
        suggestions[0], "customers c ON c.id = o.customer_id",
        "{suggestions:?}"
    );
}

#[test]
fn aliases_are_never_keywords() {
    assert_eq!(unique_alias("order_refunds", &[], Dialect::Postgres), "or2");
    assert_eq!(
        unique_alias("account_settings", &[], Dialect::Postgres),
        "as2"
    );
    assert_eq!(unique_alias("2fa_codes", &[], Dialect::Postgres), "t");
    assert_eq!(unique_alias("UserAccounts", &[], Dialect::Postgres), "ua");
    assert_eq!(unique_alias("HTTPLog", &[], Dialect::Postgres), "h");
}

#[test]
fn names_are_quoted_only_when_sql_needs_it() {
    let known = Knowledge::default();
    let scope = crate::scope::analyze("", 0, Dialect::Postgres);
    let tokens = TokenList::new("", Dialect::Postgres);
    let postgres = Completer::new(&known, Dialect::Postgres, &scope, tokens.all(), &[], None);
    let sqlite = Completer::new(&known, Dialect::Sqlite, &scope, tokens.all(), &[], None);
    assert_eq!(postgres.identifier("type"), "type", "not reserved");
    assert_eq!(postgres.identifier("order"), "\"order\"");
    assert_eq!(
        postgres.identifier("UserAccounts"),
        "\"UserAccounts\"",
        "Postgres folds case"
    );
    assert_eq!(sqlite.identifier("TrackId"), "TrackId", "SQLite doesn't");
    assert_eq!(sqlite.identifier("my table"), "\"my table\"");
}

#[test]
fn accepting_mid_word_replaces_the_whole_word() {
    let text = "SELECT cuomer_id FROM sales.orders";
    let completions = complete(text, "SELECT cu".len(), &shop().into(), Dialect::Postgres);
    assert_eq!(
        completions.replace,
        "SELECT ".len().."SELECT cuomer_id".len()
    );
}

#[test]
fn star_expands_in_ctes_and_subqueries() {
    let cte = labels("WITH recent AS (SELECT * FROM sales.orders) SELECT r.| FROM recent r");
    assert_eq!(cte, ["id", "customer_id", "status", "created_at"]);
    let qualified =
        labels("WITH recent AS (SELECT o.* FROM sales.orders o) SELECT r.| FROM recent r");
    assert_eq!(qualified, ["id", "customer_id", "status", "created_at"]);
    let derived = labels("SELECT d.| FROM (SELECT * FROM customers) d");
    assert_eq!(derived, ["id", "name", "created_at"]);
    let chained =
        labels("WITH a AS (SELECT * FROM customers), b AS (SELECT * FROM a) SELECT b.| FROM b");
    assert_eq!(chained, ["id", "name", "created_at"]);
}

#[test]
fn inner_queries_dont_see_outer_tables() {
    let suggestions = labels("WITH b AS (SELECT | FROM sales.orders) SELECT 1 FROM customers c");
    assert!(suggestions.contains(&"status".to_string()));
    assert!(
        !suggestions.contains(&"name".to_string()),
        "{suggestions:?}"
    );
}

#[test]
fn stays_quiet_where_a_menu_would_get_in_the_way() {
    assert!(
        labels("SELECT * FROM customers LIMIT 1|").is_empty(),
        "after a number"
    );
    assert!(
        labels("SELECT count(*) AS to|").is_empty(),
        "naming an alias"
    );
    assert!(
        labels("SELECT * FROM customers o|").is_empty(),
        "typing an alias"
    );
    assert!(
        labels(r#"SELECT * FROM "Us|"#).is_empty(),
        "inside an open quote"
    );
}

#[test]
fn offers_the_next_clause() {
    assert!(
        labels("SELECT * FROM customers c JOIN sales.orders o ON o.customer_id = c.id jo|")
            .contains(&"join".to_string())
    );
    assert_eq!(
        labels("SELECT * FROM customers WHERE id IN (sel|")[0],
        "select"
    );
    assert!(labels("UPDATE sales.orders o se|").contains(&"set".to_string()));
}

#[test]
fn keywords_never_become_tables() {
    let sql = "SELECT * FROM customers c WHERE c.id IS DISTINCT FROM c.id AND ";
    let aliases: Vec<String> = complete(sql, sql.len(), &shop().into(), Dialect::Postgres)
        .suggestions
        .into_iter()
        .filter(|suggestion| suggestion.kind == SuggestionKind::Alias)
        .map(|suggestion| suggestion.label)
        .collect();
    assert_eq!(aliases, ["c"], "only the real alias");
}

#[test]
fn delete_using_and_lateral_name_tables() {
    assert!(
        labels("DELETE FROM sales.orders o USING customers c WHERE c.|")
            .contains(&"name".to_string())
    );
    assert_eq!(
        labels("SELECT * FROM customers c, LATERAL (SELECT 1 AS n) l WHERE l.|"),
        ["n"]
    );
}

#[test]
fn keyword_case_follows_the_statement() {
    assert!(labels("select * from customers where |").contains(&"not".to_string()));
}

#[test]
fn join_aliases_never_clash() {
    let suggestions = labels("SELECT * FROM sales.orders c JOIN |");
    assert!(
        suggestions[0].starts_with("customers c2 ON c2.id = c.customer_id"),
        "{suggestions:?}"
    );
}

#[test]
fn tables_from_other_schemas_are_qualified() {
    let cursor = "SELECT * FROM ord".len();
    let completions = complete(
        "SELECT * FROM ord",
        cursor,
        &shop().into(),
        Dialect::Postgres,
    );
    let first = &completions.suggestions[0];
    assert_eq!(first.label, "orders");
    assert_eq!(first.insert, "sales.orders");
    assert_eq!(completions.replace, "SELECT * FROM ".len()..cursor);
}

#[test]
fn a_star_is_replaced_with_its_qualifier() {
    let text = "SELECT 1; SELECT c.* FROM customers c";
    let star_end = "SELECT 1; SELECT c.*".len();
    let completions = complete(text, star_end, &shop().into(), Dialect::Postgres);

    assert_eq!(completions.replace, "SELECT 1; SELECT ".len()..star_end);
    assert_eq!(
        completions.suggestions[0].insert,
        "c.id, c.name, c.created_at"
    );
}

#[test]
fn a_star_with_nothing_to_write_is_left_alone() {
    for text in ["SELECT *", "SELECT * FROM nowhere"] {
        let star_end = "SELECT *".len();
        let completions = complete(text, star_end, &shop().into(), Dialect::Postgres);

        assert_eq!(completions.replace, star_end..star_end, "{text}");
    }
}

#[test]
fn a_built_in_function_shows_its_arguments_and_one_without_is_written_whole() {
    let sql = "SELECT |";
    let cursor = sql.find('|').expect("a | marks the cursor");
    let text = sql.replacen('|', "", 1);
    let completions = complete(&text, cursor, &shop().into(), Dialect::Postgres);
    let function = |label: &str| {
        completions
            .suggestions
            .iter()
            .find(|suggestion| suggestion.label == label)
            .map(|suggestion| (suggestion.insert.as_str(), suggestion.detail.as_str()))
    };

    assert_eq!(
        function("date_trunc()"),
        Some(("date_trunc(", "(unit, timestamp [, time_zone])"))
    );
    assert_eq!(function("now()"), Some(("now()", "()")));
}

#[test]
fn a_schema_lists_its_tables() {
    assert_eq!(
        labels("SELECT * FROM sales.|"),
        ["orders", "order_lines", "line_notes"]
    );
}

#[test]
fn cte_columns_are_known() {
    let suggestions = labels(
        "WITH recent AS (SELECT o.id, o.status AS state FROM sales.orders o) SELECT r.| FROM recent r",
    );
    assert_eq!(suggestions, ["id", "state"]);
    let expanded = labels(
        "WITH everything AS (SELECT customers.* FROM customers) SELECT e.| FROM everything e",
    );
    assert_eq!(expanded, ["id", "name", "created_at"]);
}

#[test]
fn fuzzy_typing_finds_tables() {
    assert_eq!(labels("SELECT * FROM ordln|")[0], "order_lines");
}

#[test]
fn keywords_follow_the_case_being_typed() {
    assert_eq!(labels("sel|")[0], "select");
    assert_eq!(labels("SEL|")[0], "SELECT");
}

#[test]
fn nothing_inside_a_comment_after_a_statement() {
    assert!(labels("SELECT 1;\n-- comm|ent").is_empty());
}

#[test]
fn nothing_inside_strings() {
    assert!(labels("SELECT * FROM customers WHERE name = 'ab|'").is_empty());
}

#[test]
fn a_cursor_above_the_first_statement_is_safe() {
    assert!(
        labels("-- my no|te\nSELECT 1").is_empty(),
        "nothing inside a comment"
    );
    assert_eq!(
        labels("  |  SELECT 1")[0],
        "SELECT",
        "a statement can start here"
    );
}

#[test]
fn a_new_statement_starts_after_a_semicolon() {
    assert_eq!(labels("SELECT 1;\nsel|")[0], "select");
}

#[test]
fn a_keys_partner_is_listed_once() {
    let suggestions = labels("SELECT * FROM sales.orders o JOIN customers c ON o.customer_id = |");
    assert_eq!(suggestions[0], "c.id", "the partner leads");
    let times_listed = suggestions.iter().filter(|label| *label == "c.id").count();
    assert_eq!(times_listed, 1, "not again among the columns");
}

#[test]
fn a_function_body_is_completed_in_place() {
    let sql = "CREATE FUNCTION f() RETURNS int AS $$ SELECT cu| FROM sales.orders $$ LANGUAGE sql";
    let cursor = sql.find('|').expect("a | marks the cursor");
    let text = sql.replacen('|', "", 1);
    let completions = complete(&text, cursor, &shop().into(), Dialect::Postgres);
    assert_eq!(completions.suggestions[0].label, "customer_id");
    assert_eq!(
        &text[completions.replace], "cu",
        "the range is in the whole text, not the body"
    );
}

#[test]
fn a_quoted_name_before_other_quoted_names_replaces_only_itself() {
    let sql = r#"SELECT o."cu| FROM sales."orders" o"#;
    let cursor = sql.find('|').expect("a | marks the cursor");
    let text = sql.replacen('|', "", 1);
    let completions = complete(&text, cursor, &shop().into(), Dialect::Postgres);
    assert_eq!(completions.suggestions[0].label, "customer_id");
    assert_eq!(&text[completions.replace], "\"cu");
}
