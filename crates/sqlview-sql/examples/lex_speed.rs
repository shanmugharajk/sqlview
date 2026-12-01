//! How long lexing, splitting and completion take on large scripts.
//!
//! The editor re-lexes and asks for completions on every keystroke, so these
//! must stay far under a frame.
//!
//! ```sh
//! cargo run --release -p sqlview-sql --example lex_speed
//! ```

use std::time::Instant;

use sqlview_sql::complete::{Knowledge, complete};
use sqlview_sql::schema::{ColumnInfo, ForeignKey, Namespace, Relation, RelationKind, Schema};
use sqlview_sql::{Dialect, split_statements, tokenize};

const STATEMENT: &str = "SELECT o.id, c.name, sum(l.quantity * l.unit_price) AS total -- per order\n\
    FROM sales.orders o JOIN public.customers c ON c.id = o.customer_id\n\
    JOIN sales.order_lines l ON l.order_id = o.id\n\
    WHERE o.status IN ('paid', 'shipped') AND o.placed_at > now() - interval '30 days'\n\
    GROUP BY o.id, c.name ORDER BY total DESC LIMIT 100;\n\n";

fn main() {
    for statements in [10, 400, 2_000] {
        let script = STATEMENT.repeat(statements);
        let runs = 50;
        let started = Instant::now();
        let mut tokens = 0;
        for _ in 0..runs {
            tokens = tokenize(&script, Dialect::Postgres).len();
        }
        let lex = started.elapsed() / runs;
        let started = Instant::now();
        for _ in 0..runs {
            split_statements(&script, Dialect::Postgres);
        }
        let split = started.elapsed() / runs;
        let known = Knowledge::from(big_schema());
        let typing = format!("{script}SELECT * FROM orders o JOIN ");
        let started = Instant::now();
        for _ in 0..runs {
            complete(&typing, typing.len(), &known, Dialect::Postgres);
        }
        let completion = started.elapsed() / runs;
        println!(
            "{:>6} lines, {:>4} KB, {tokens:>6} tokens: lex {lex:>9.1?}, split {split:>9.1?}, complete {completion:>9.1?}",
            script.lines().count(),
            script.len() / 1024,
        );
    }
}

/// 200 tables of 20 columns, each with a foreign key to the one before.
fn big_schema() -> Schema {
    let relations = (0..200)
        .map(|n| Relation {
            name: if n == 0 {
                "orders".into()
            } else {
                format!("table_{n}")
            },
            kind: RelationKind::Table,
            columns: (0..20)
                .map(|c| ColumnInfo {
                    name: format!("column_{c}"),
                    type_name: "integer".into(),
                    nullable: true,
                    values: Vec::new(),
                })
                .collect(),
            primary_key: vec!["column_0".into()],
            foreign_keys: (n > 0)
                .then(|| ForeignKey {
                    columns: vec!["column_1".into()],
                    referenced_namespace: "public".into(),
                    referenced_relation: if n == 1 {
                        "orders".into()
                    } else {
                        format!("table_{}", n - 1)
                    },
                    referenced_columns: vec!["column_0".into()],
                })
                .into_iter()
                .collect(),
            definition: None,
        })
        .collect();
    Schema {
        namespaces: vec![Namespace {
            functions: Vec::new(),
            objects: Vec::new(),
            name: "public".into(),
            relations,
        }],
    }
}
