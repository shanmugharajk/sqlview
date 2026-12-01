//! What one keystroke costs the editor's completion, end to end: copying the
//! editor's text, completing, and building the menu's items.
//!
//! `cargo run --release -p sqlview --example keystroke_latency`
//!
//! A 2,400-line script and a 300-table schema with foreign keys; the cursor
//! at the end of the script, in the spots people type most.

use std::time::{Duration, Instant};

use gpui_kit::base::input::Rope;
use sqlview::editor::sql_completion::menu_items;
use sqlview_sql::Dialect;
use sqlview_sql::complete::Knowledge;
use sqlview_sql::schema::{ColumnInfo, ForeignKey, Namespace, Relation, RelationKind, Schema};

const TABLES: usize = 300;
const COLUMNS: usize = 15;
const SCRIPT_LINES: usize = 2_400;
const RUNS: usize = 50;

fn main() {
    let known = Knowledge::from(schema());
    let earlier = "SELECT o.id, o.status, c.name\nFROM table_1 o\nJOIN table_2 c ON c.id = o.table_2_id\nWHERE o.status = 'paid';\n\n"
        .repeat(SCRIPT_LINES / 5);
    let spots = [
        ("JOIN |", "SELECT * FROM table_7 t JOIN "),
        ("alias.|", "SELECT * FROM table_7 t WHERE t."),
        ("typing a column", "SELECT * FROM table_7 t WHERE col_"),
        ("FROM |", "SELECT * FROM "),
    ];
    println!("{SCRIPT_LINES}-line script, {TABLES} tables x {COLUMNS} columns, {RUNS} runs each");
    for (name, statement) in spots {
        let text = format!("{earlier}{statement}");
        let rope = Rope::from(text.as_str());
        let mut times: Vec<Duration> = (0..RUNS)
            .map(|_| {
                let started = Instant::now();
                let items = menu_items(&rope, text.len(), true, &known, Dialect::Postgres);
                std::hint::black_box(items);
                started.elapsed()
            })
            .collect();
        times.sort();
        println!(
            "{name:>16}: median {:>8.2?}  worst {:>8.2?}",
            times[RUNS / 2],
            times[RUNS - 1]
        );
    }
}

/// Tables that each point at the next two, so joins have somewhere to go.
fn schema() -> Schema {
    let relations = (0..TABLES)
        .map(|table| {
            let links = [(table + 1) % TABLES, (table + 2) % TABLES];
            let mut columns: Vec<String> = vec!["id".into(), "status".into()];
            columns.extend(links.iter().map(|link| format!("table_{link}_id")));
            columns.extend((columns.len()..COLUMNS).map(|column| format!("col_{column}")));
            Relation {
                name: format!("table_{table}"),
                kind: RelationKind::Table,
                columns: columns
                    .iter()
                    .map(|name| ColumnInfo {
                        name: name.clone(),
                        type_name: "integer".into(),
                        nullable: true,
                        values: Vec::new(),
                    })
                    .collect(),
                primary_key: vec!["id".into()],
                foreign_keys: links
                    .iter()
                    .map(|link| ForeignKey {
                        columns: vec![format!("table_{link}_id")],
                        referenced_namespace: "public".into(),
                        referenced_relation: format!("table_{link}"),
                        referenced_columns: vec!["id".into()],
                    })
                    .collect(),
                definition: None,
            }
        })
        .collect();
    Schema {
        namespaces: vec![Namespace {
            name: "public".into(),
            relations,
            functions: Vec::new(),
            objects: Vec::new(),
        }],
    }
}
