//! How long lexing and splitting take on a large script.
//!
//! The editor re-lexes on every keystroke, so this must stay far under a frame.
//!
//! ```sh
//! cargo run --release -p sqlview-sql --example lex_speed
//! ```

use std::time::Instant;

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
        println!(
            "{:>6} lines, {:>4} KB, {tokens:>6} tokens: lex {lex:>9.1?}, split {split:>9.1?}",
            script.lines().count(),
            script.len() / 1024,
        );
    }
}
