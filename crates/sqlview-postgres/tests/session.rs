//! Tests against a real Postgres. Start one with:
//!
//! ```sh
//! docker compose -f dev/compose.yaml up -d
//! ```
//!
//! Without a server on localhost:54329 the tests print a note and pass, so
//! `cargo test` still works anywhere.

use std::thread;
use std::time::Duration;

use sqlview_driver::{
    Cell, Column, ExecutionError, ExecutionEvent, Flow, Namespace, PostgresConfig, RelationKind,
    RowBatch, Schema, Session, SslMode, TypeKind,
};
use sqlview_postgres::PostgresSession;

fn dev_server() -> PostgresConfig {
    PostgresConfig {
        host: "localhost".into(),
        port: 54329,
        ssl_mode: SslMode::Disable,
        connect_timeout_seconds: 2,
        ..PostgresConfig::new("sqlview", "shop")
    }
}

/// A session on the dev server, or `None` (with a note) when it isn't running.
fn connect() -> Option<PostgresSession> {
    match sqlview_postgres::open(&dev_server(), Some("sqlview")) {
        Ok(session) => Some(session),
        Err(error) => {
            eprintln!("skipping: no dev Postgres ({error})");
            None
        }
    }
}

/// Runs `sql` and returns the columns and rows of its last result.
fn query(session: &mut PostgresSession, sql: &str) -> (Vec<Column>, Vec<RowBatch>) {
    let mut columns = Vec::new();
    let mut batches = Vec::new();
    session
        .execute(sql, &mut |event| {
            match event {
                ExecutionEvent::ResultStarted {
                    columns: started, ..
                } => {
                    columns = started;
                    batches.clear();
                }
                ExecutionEvent::Rows(batch) => batches.push(batch),
                _ => {}
            }
            Flow::Continue
        })
        .expect("query runs");
    (columns, batches)
}

#[test]
fn every_built_in_type_comes_through_as_postgres_prints_it() {
    let Some(mut session) = connect() else { return };
    let (columns, batches) = query(&mut session, "SELECT * FROM public.every_type ORDER BY id");
    let row = &batches[0];

    let cell = |name: &str| {
        let index = columns
            .iter()
            .position(|column| column.name == name)
            .unwrap();
        row.cell(0, index)
    };
    // The type spike's findings, kept as a test. Print them with --nocapture.
    for (index, column) in columns.iter().enumerate() {
        println!(
            "{:<14} {:<12} {:?}",
            column.name,
            column.type_name,
            row.cell(0, index)
        );
    }

    assert_eq!(cell("a_bigint"), Cell::Int(i64::MAX));
    assert_eq!(cell("a_bool"), Cell::Bool(true));
    assert_eq!(
        cell("a_numeric"),
        Cell::Decimal("12345678901234567890.123456789")
    );
    assert_eq!(cell("a_double"), Cell::Float(0.1));
    assert_eq!(cell("a_money"), Cell::Decimal("$1,234.56"));
    assert_eq!(cell("a_text"), Cell::Text("héllo, wörld"));
    assert_eq!(cell("a_bytea"), Cell::Bytes(&[0xde, 0xad, 0xbe, 0xef]));
    assert_eq!(
        cell("a_interval"),
        Cell::Other("1 year 2 mons 3 days 04:05:06")
    );
    assert_eq!(cell("a_int_range"), Cell::Other("[1,10)"));
    assert_eq!(cell("an_int_array"), Cell::Other("{1,2,3}"));
    assert_eq!(cell("an_enum"), Cell::Other("paid"));

    let kind = |name: &str| {
        columns
            .iter()
            .find(|column| column.name == name)
            .unwrap()
            .kind
    };
    assert_eq!(kind("a_numeric"), TypeKind::Numeric);
    assert_eq!(kind("a_timestamptz"), TypeKind::Temporal);
    assert_eq!(kind("a_jsonb"), TypeKind::Json);
    assert_eq!(kind("a_text_array"), TypeKind::Array);

    // The second row is all NULLs, except its id.
    assert!((1..columns.len()).all(|index| row.cell(1, index) == Cell::Null));
}

#[test]
fn scripts_with_dollar_quoted_bodies_run_statement_by_statement() {
    let Some(mut session) = connect() else { return };
    let script = "CREATE TEMP TABLE t (n int);
                  DO $$ BEGIN INSERT INTO t VALUES (1); RAISE NOTICE 'inserted'; END $$;
                  INSERT INTO t VALUES (2), (3);
                  SELECT count(*) FROM t;";
    let mut notices = Vec::new();
    let mut rows_affected = Vec::new();
    session
        .execute(script, &mut |event| {
            match event {
                ExecutionEvent::Notice(notice) => notices.push(notice),
                ExecutionEvent::StatementDone { summary, .. } => {
                    rows_affected.push(summary.rows_affected)
                }
                _ => {}
            }
            Flow::Continue
        })
        .unwrap();
    assert_eq!(rows_affected, [None, None, Some(2), None]);
    assert_eq!(notices, ["NOTICE: inserted"]);
}

#[test]
fn errors_point_into_the_whole_script() {
    let Some(mut session) = connect() else { return };
    let script = "SELECT 1;\nSELECT nme FROM public.customers;";
    let outcome = session.execute(script, &mut |_| Flow::Continue);
    let Err(ExecutionError::Statement { message, position }) = outcome else {
        panic!("expected a statement error, got {outcome:?}");
    };
    assert!(message.contains("nme"), "{message}");
    assert_eq!(position, script.find("nme"));
}

#[test]
fn transactions_are_followed() {
    let Some(mut session) = connect() else { return };
    session.execute("BEGIN", &mut |_| Flow::Continue).unwrap();
    assert!(session.in_transaction());
    session
        .execute("ROLLBACK", &mut |_| Flow::Continue)
        .unwrap();
    assert!(!session.in_transaction());
}

#[test]
fn stopping_early_cancels_on_the_server() {
    let Some(mut session) = connect() else { return };
    let mut batches = 0;
    let mut stopped_early = false;
    session
        .execute(
            "SELECT g FROM generate_series(1, 5000000) g",
            &mut |event| match event {
                ExecutionEvent::Rows(_) => {
                    batches += 1;
                    Flow::Stop
                }
                ExecutionEvent::StatementDone { summary, .. } => {
                    stopped_early = summary.stopped_early;
                    Flow::Continue
                }
                _ => Flow::Continue,
            },
        )
        .unwrap();
    assert_eq!(batches, 1);
    assert!(stopped_early);
    query(&mut session, "SELECT 1"); // The session is still usable.
}

#[test]
fn cancel_interrupts_a_running_query() {
    let Some(mut session) = connect() else { return };
    let cancel = session.cancel_handle();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        cancel.cancel();
    });
    let outcome = session.execute("SELECT pg_sleep(10)", &mut |_| Flow::Continue);
    canceller.join().unwrap();
    assert_eq!(outcome, Err(ExecutionError::Cancelled));
}

#[test]
fn read_only_sessions_refuse_writes() {
    let config = PostgresConfig {
        read_only: true,
        ..dev_server()
    };
    let Ok(mut session) = sqlview_postgres::open(&config, Some("sqlview")) else {
        return;
    };
    let outcome = session.execute("DELETE FROM public.products", &mut |_| Flow::Continue);
    let Err(ExecutionError::Statement { message, .. }) = outcome else {
        panic!("expected the write to fail, got {outcome:?}");
    };
    assert!(message.contains("read-only"), "{message}");
}

fn namespace<'a>(schema: &'a Schema, name: &str) -> &'a Namespace {
    schema.namespaces.iter().find(|n| n.name == name).unwrap()
}

#[test]
fn schema_has_namespaces_views_and_composite_foreign_keys() {
    let Some(mut session) = connect() else { return };
    let schema = session.load_schema().unwrap();
    let sales = namespace(&schema, "sales");
    let relation = |name: &str| {
        sales
            .relations
            .iter()
            .find(|relation| relation.name == name)
            .unwrap()
    };

    let open_orders = relation("open_orders");
    assert_eq!(open_orders.kind, RelationKind::View);
    assert!(open_orders.definition.as_deref().unwrap().contains("JOIN"));
    assert_eq!(
        relation("revenue_by_country").kind,
        RelationKind::MaterializedView
    );

    let lines = relation("order_lines");
    assert_eq!(lines.primary_key, ["order_id", "line_no"]);
    assert_eq!(lines.columns[4].type_name, "numeric(10,2)");
    assert_eq!(lines.foreign_keys.len(), 2);

    let notes = relation("line_notes");
    assert_eq!(notes.foreign_keys.len(), 1);
    assert_eq!(notes.foreign_keys[0].columns, ["order_id", "line_no"]);
    assert_eq!(
        notes.foreign_keys[0].referenced_columns,
        ["order_id", "line_no"]
    );

    let orders = relation("orders");
    assert_eq!(orders.foreign_keys[0].referenced_namespace, "public");
    assert_eq!(orders.foreign_keys[0].referenced_relation, "customers");
}

#[test]
fn namespaces_without_tables_survive_schema_loading() {
    let Some(mut session) = connect() else { return };
    query(
        &mut session,
        "BEGIN;
         CREATE SCHEMA only_functions;
         CREATE FUNCTION only_functions.one() RETURNS int LANGUAGE sql AS 'SELECT 1';
         CREATE SCHEMA only_sequences;
         CREATE SEQUENCE only_sequences.ids;",
    );
    let schema = session.load_schema().unwrap();
    query(&mut session, "ROLLBACK");

    assert_eq!(
        namespace(&schema, "only_functions").functions[0].name,
        "one"
    );
    assert_eq!(namespace(&schema, "only_sequences").objects[0].name, "ids");
}

#[test]
fn schema_knows_allowed_values_and_functions() {
    let Some(mut session) = connect() else { return };
    query(
        &mut session,
        "CREATE TEMP TABLE tickets (id int, state text CHECK (state IN ('open', 'closed')))",
    );
    let schema = session.load_schema().unwrap();
    let column = |relation: &str, name: &str| {
        schema
            .relations()
            .find(|(_, candidate)| candidate.name == relation)
            .and_then(|(_, relation)| relation.columns.iter().find(|c| c.name == name))
            .unwrap()
    };
    assert_eq!(
        column("orders", "status").values,
        ["pending", "paid", "shipped", "refunded"],
        "an enum's values, in order"
    );
    assert_eq!(
        column("tickets", "state").values,
        ["open", "closed"],
        "from a CHECK"
    );
    assert!(column("orders", "customer_id").values.is_empty());

    let sales = namespace(&schema, "sales");
    let overloads: Vec<&str> = sales
        .functions
        .iter()
        .filter(|function| function.name == "order_total")
        .map(|function| function.arguments.as_str())
        .collect();
    assert_eq!(overloads.len(), 2, "{overloads:?}");
    assert!(
        !sales.functions.iter().any(|f| f.name == "touch_updated_at"),
        "trigger functions can't be called in a query"
    );
}

#[test]
fn a_wrong_password_says_so() {
    let error = match sqlview_postgres::open(&dev_server(), Some("wrong")) {
        Err(error) => error,
        Ok(_) => panic!("connected with a wrong password"),
    };
    if error.message.contains("Couldn't connect") {
        return; // No dev server.
    }
    assert!(error.message.contains("password"), "{}", error.message);
}

#[test]
fn queries_still_run_after_loading_the_schema() {
    let Some(mut session) = connect() else { return };
    session.load_schema().unwrap();
    let (_, batches) = query(&mut session, "SELECT * FROM sales.orders");
    let rows: usize = batches.iter().map(RowBatch::row_count).sum();
    assert_eq!(rows, 200);
}

#[test]
fn large_results_of_custom_types_never_stall() {
    // A fresh session hasn't looked up the enum yet, and the lookup queues
    // behind these 5,000 rows.
    let Some(mut session) = connect() else { return };
    let (columns, batches) = query(
        &mut session,
        "SELECT 'paid'::sales.order_status AS status FROM generate_series(1, 5000)",
    );
    let rows: usize = batches.iter().map(RowBatch::row_count).sum();
    assert_eq!(rows, 5000);
    assert_eq!(columns[0].name, "status");
    assert_eq!(batches[0].cell(0, 0), Cell::Other("paid"));
}

#[test]
#[ignore = "a measurement, not a check: run with --ignored --nocapture"]
fn measure_schema_load() {
    let Some(mut session) = connect() else { return };
    for _ in 0..5 {
        let started = std::time::Instant::now();
        session.load_schema().unwrap();
        println!(
            "schema load: {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    for sql in ["SELECT 1", "SELECT * FROM sales.orders LIMIT 1"] {
        let started = std::time::Instant::now();
        query(&mut session, sql);
        println!("{sql}: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    }
}

#[test]
fn no_prepared_statements_are_left_on_the_server() {
    let Some(mut session) = connect() else { return };
    let script = "CREATE TEMP TABLE t (n int);".to_string()
        + &"INSERT INTO t VALUES (1);".repeat(50)
        + "SELECT * FROM t; SELECT 'paid'::sales.order_status FROM generate_series(1, 3000);";
    session.execute(&script, &mut |_| Flow::Continue).unwrap();
    let (_, batches) = query(
        &mut session,
        "SELECT count(*) FROM pg_prepared_statements \
         WHERE statement NOT LIKE '%pg_prepared_statements%' \
           AND statement NOT LIKE 'SELECT t.typname%' \
           AND statement NOT LIKE 'SELECT enumlabel%' \
           AND statement NOT LIKE 'SELECT attname%'",
    );
    // Only tokio-postgres's own type lookups (prepared once per connection, on
    // purpose) and this query itself may remain; every statement we ran is closed.
    assert_eq!(batches[0].cell(0, 0), Cell::Int(0));
}

#[test]
fn stopping_early_inside_a_transaction_keeps_it_usable() {
    let Some(mut session) = connect() else { return };
    session.execute("BEGIN", &mut |_| Flow::Continue).unwrap();
    session
        .execute(
            "SELECT g FROM generate_series(1, 200000) g",
            &mut |event| match event {
                ExecutionEvent::Rows(_) => Flow::Stop,
                _ => Flow::Continue,
            },
        )
        .unwrap();
    // A cancel would have aborted the transaction; this would then fail with 25P02.
    query(&mut session, "SELECT 1");
    session
        .execute("ROLLBACK", &mut |_| Flow::Continue)
        .unwrap();
}

#[test]
fn a_custom_type_is_typed_once_it_has_been_looked_up() {
    let Some(mut session) = connect() else { return };
    let sql = "SELECT 'paid'::sales.order_status AS status, 1 AS n FROM generate_series(1, 3000)";
    query(&mut session, sql); // Looks the enum up, past the first batch.
    let (columns, _) = query(&mut session, sql);
    assert_eq!(columns[0].type_name, "order_status");
    assert_eq!(columns[1].kind, TypeKind::Numeric);
}

#[test]
fn schema_lists_indexes_and_sequences_with_their_sql() {
    let Some(mut session) = connect() else { return };
    query(
        &mut session,
        "CREATE TEMP TABLE notes (id serial PRIMARY KEY, body text, n int GENERATED ALWAYS AS IDENTITY);
         CREATE INDEX notes_by_body ON notes (body)",
    );
    let schema = session.load_schema().unwrap();
    let objects: Vec<_> = schema
        .namespaces
        .iter()
        .flat_map(|namespace| &namespace.objects)
        .collect();
    let index = objects
        .iter()
        .find(|object| object.name == "notes_by_body")
        .expect("the index");
    assert_eq!(index.kind, sqlview_driver::ObjectKind::Index);
    assert_eq!(index.table.as_deref(), Some("notes"));
    assert!(
        index
            .definition
            .as_deref()
            .unwrap()
            .starts_with("CREATE INDEX")
    );
    assert!(
        objects
            .iter()
            .any(|object| object.kind == sqlview_driver::ObjectKind::Sequence
                && object.name == "notes_id_seq"),
        "the serial column's sequence"
    );
    assert!(
        !objects.iter().any(|object| object.name == "notes_pkey"),
        "not the index the primary key made"
    );
    assert!(
        !objects.iter().any(|object| object.name == "notes_n_seq"),
        "not an identity column's sequence"
    );
}
