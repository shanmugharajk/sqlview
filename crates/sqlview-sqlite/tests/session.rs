use std::path::Path;
use std::thread;
use std::time::Duration;

use sqlview_driver::{
    Cell, ExecutionError, ExecutionEvent, Flow, RelationKind, Session, SqliteConfig,
};
use sqlview_sqlite::SqliteSession;

const SCHEMA: &str = "
    CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, score REAL);
    CREATE TABLE orders (
        id INTEGER PRIMARY KEY,
        user_id INTEGER NOT NULL REFERENCES users(id),
        total NUMERIC
    );
    CREATE TABLE memberships (
        team TEXT, user_id INTEGER, PRIMARY KEY (user_id, team),
        FOREIGN KEY (user_id) REFERENCES users
    );
    CREATE VIEW big_spenders AS SELECT user_id FROM orders WHERE total > 100;
    INSERT INTO users VALUES (1, 'Ada', 9.5), (2, 'Grace', NULL);
    INSERT INTO orders VALUES (10, 1, 250), (11, 2, 20);
";

fn database(dir: &Path) -> SqliteConfig {
    let path = dir.join("test.db");
    create_database(&path);
    SqliteConfig {
        path,
        read_only: false,
    }
}

/// Creates the test database through its own session, which is then closed.
fn create_database(path: &Path) {
    std::fs::File::create(path).unwrap();
    let mut session = sqlview_sqlite::open(&SqliteConfig {
        path: path.to_path_buf(),
        read_only: false,
    })
    .unwrap();
    session.execute(SCHEMA, &mut |_| Flow::Continue).unwrap();
}

fn open(config: &SqliteConfig) -> SqliteSession {
    sqlview_sqlite::open(config).unwrap()
}

/// Runs `sql` and returns every event, plus the outcome.
fn run(
    session: &mut SqliteSession,
    sql: &str,
) -> (Vec<ExecutionEvent>, Result<(), ExecutionError>) {
    let mut events = Vec::new();
    let outcome = session.execute(sql, &mut |event| {
        events.push(event);
        Flow::Continue
    });
    (events, outcome)
}

#[test]
fn select_streams_columns_then_rows_then_done() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));

    let (events, outcome) = run(
        &mut session,
        "SELECT id, name, score FROM users ORDER BY id",
    );
    outcome.unwrap();

    let ExecutionEvent::ResultStarted { columns, .. } = &events[0] else {
        panic!("expected columns first, got {events:?}");
    };
    let names: Vec<_> = columns.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "score"]);
    assert_eq!(columns[0].type_name, "INTEGER");

    let ExecutionEvent::Rows(batch) = &events[1] else {
        panic!("expected rows, got {:?}", events[1]);
    };
    assert_eq!(batch.row_count(), 2);
    assert_eq!(batch.cell(0, 1), Cell::Text("Ada"));
    assert_eq!(batch.cell(1, 2), Cell::Null);

    assert!(matches!(events[2], ExecutionEvent::StatementDone { .. }));
}

#[test]
fn scripts_report_each_statement_and_rows_affected() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));

    let (events, outcome) = run(
        &mut session,
        "UPDATE users SET score = 1; CREATE TABLE t (x); SELECT 1;",
    );
    outcome.unwrap();

    let summaries: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ExecutionEvent::StatementDone { summary, .. } => Some(summary.rows_affected),
            _ => None,
        })
        .collect();
    assert_eq!(summaries, [Some(2), None, None]);
}

#[test]
fn errors_point_into_the_whole_script() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));

    let script = "SELECT 1;\nSELECT nme FROM users;";
    let (_, outcome) = run(&mut session, script);
    let Err(ExecutionError::Statement { message, position }) = outcome else {
        panic!("expected a statement error, got {outcome:?}");
    };
    assert!(message.contains("nme"), "{message}");
    assert_eq!(position, script.find("nme"));
}

#[test]
fn stopping_early_closes_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));

    let many_rows = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 100000) SELECT i FROM n";
    let mut batches = 0;
    let mut stopped_early = false;
    session
        .execute(many_rows, &mut |event| match event {
            ExecutionEvent::Rows(_) => {
                batches += 1;
                Flow::Stop
            }
            ExecutionEvent::StatementDone { summary, .. } => {
                stopped_early = summary.stopped_early;
                Flow::Continue
            }
            _ => Flow::Continue,
        })
        .unwrap();
    assert_eq!(batches, 1);
    assert!(stopped_early);
    // The session is free for the next statement.
    run(&mut session, "SELECT 1").1.unwrap();
}

#[test]
fn cancel_interrupts_a_running_query() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));
    let cancel = session.cancel_handle();

    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        cancel.cancel();
    });
    let endless =
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
    let (_, outcome) = run(&mut session, endless);
    canceller.join().unwrap();
    assert_eq!(outcome, Err(ExecutionError::Cancelled));
}

#[test]
fn read_only_sessions_refuse_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = database(dir.path());
    config.read_only = true;
    let mut session = open(&config);

    let (_, outcome) = run(&mut session, "DELETE FROM users");
    let Err(ExecutionError::Statement { message, .. }) = outcome else {
        panic!("expected the write to fail, got {outcome:?}");
    };
    assert!(message.contains("readonly"), "{message}");
}

#[test]
fn transactions_are_visible() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));
    assert!(!session.in_transaction());
    run(&mut session, "BEGIN").1.unwrap();
    assert!(session.in_transaction());
    run(&mut session, "ROLLBACK").1.unwrap();
    assert!(!session.in_transaction());
}

#[test]
fn trigger_bodies_run_as_one_statement() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));
    let script = "CREATE TRIGGER audit AFTER INSERT ON users BEGIN \
                  UPDATE users SET score = 0 WHERE id = new.id; \
                  END; INSERT INTO users (id, name) VALUES (3, 'Linus');";
    run(&mut session, script).1.unwrap();

    let (events, _) = run(&mut session, "SELECT score FROM users WHERE id = 3");
    let ExecutionEvent::Rows(batch) = &events[1] else {
        panic!("expected rows");
    };
    assert_eq!(batch.cell(0, 0), Cell::Float(0.0));
}

#[test]
fn schema_has_tables_views_keys_and_foreign_keys() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));
    let schema = session.load_schema().unwrap();

    assert_eq!(schema.namespaces.len(), 1);
    let main = &schema.namespaces[0];
    assert_eq!(main.name, "main");
    let relation = |name: &str| main.relations.iter().find(|r| r.name == name).unwrap();

    let users = relation("users");
    assert_eq!(users.kind, RelationKind::Table);
    assert_eq!(users.primary_key, ["id"]);
    assert!(!users.columns[1].nullable);
    assert!(
        users
            .definition
            .as_deref()
            .unwrap()
            .starts_with("CREATE TABLE users")
    );

    let orders = relation("orders");
    assert_eq!(orders.foreign_keys.len(), 1);
    assert_eq!(orders.foreign_keys[0].columns, ["user_id"]);
    assert_eq!(orders.foreign_keys[0].referenced_relation, "users");
    assert_eq!(orders.foreign_keys[0].referenced_columns, ["id"]);

    let memberships = relation("memberships");
    assert_eq!(memberships.primary_key, ["user_id", "team"]);
    assert!(memberships.foreign_keys[0].referenced_columns.is_empty());

    assert_eq!(relation("big_spenders").kind, RelationKind::View);
}

#[test]
fn opening_a_missing_file_fails_instead_of_creating_it() {
    let dir = tempfile::tempdir().unwrap();
    let config = SqliteConfig {
        path: dir.path().join("missing.db"),
        read_only: false,
    };
    assert!(sqlview_sqlite::open(&config).is_err());
    assert!(!config.path.exists());
}

#[test]
fn a_file_that_isnt_a_database_fails_to_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(
        &path,
        "just some text, long enough to fill a database header? no",
    )
    .unwrap();
    let error = match sqlview_sqlite::open(&SqliteConfig {
        path,
        read_only: true,
    }) {
        Err(error) => error,
        Ok(_) => panic!("opened a text file as a database"),
    };
    assert!(
        error.message.contains("not a database"),
        "{}",
        error.message
    );
}

#[test]
fn a_broken_view_doesnt_hide_the_rest_of_the_schema() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));
    // SQLite accepts a view over a table that doesn't exist; listing its columns fails.
    run(
        &mut session,
        "CREATE VIEW broken AS SELECT * FROM missing_table",
    )
    .1
    .unwrap();
    let schema = session.load_schema().unwrap();
    let names: Vec<_> = schema.namespaces[0]
        .relations
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert!(
        names.contains(&"broken") && names.contains(&"users"),
        "{names:?}"
    );
}

#[test]
fn stopping_after_a_statement_ends_the_script() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));
    let outcome = session.execute(
        "DELETE FROM orders; DELETE FROM users;",
        &mut |event| match event {
            ExecutionEvent::StatementDone { .. } => Flow::Stop,
            _ => Flow::Continue,
        },
    );
    assert_eq!(outcome, Err(ExecutionError::Cancelled));
    let (events, _) = run(&mut session, "SELECT count(*) FROM users");
    let ExecutionEvent::Rows(batch) = &events[1] else {
        panic!("expected rows")
    };
    assert_eq!(
        batch.cell(0, 0),
        Cell::Int(2),
        "the second statement never ran"
    );
}

#[test]
fn schema_knows_the_values_a_check_allows() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));
    run(
        &mut session,
        "CREATE TABLE tickets (id INTEGER PRIMARY KEY, state TEXT CHECK (state IN ('open', 'closed')))",
    )
    .1
    .unwrap();
    let schema = session.load_schema().unwrap();
    let tickets = schema.relation("main", "tickets").unwrap();
    assert_eq!(tickets.columns[1].values, ["open", "closed"]);
    assert!(tickets.columns[0].values.is_empty());
}

#[test]
fn schema_lists_indexes_and_triggers_with_their_sql() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = open(&database(dir.path()));
    run(
        &mut session,
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT UNIQUE);
         CREATE INDEX notes_by_body ON notes (body);
         CREATE TRIGGER notes_touch AFTER UPDATE ON notes BEGIN SELECT 1; END;",
    )
    .1
    .unwrap();
    let schema = session.load_schema().unwrap();
    let main = &schema.namespaces[0];
    let object = |name: &str| main.objects.iter().find(|object| object.name == name);
    let index = object("notes_by_body").expect("the index");
    assert_eq!(index.kind, sqlview_driver::ObjectKind::Index);
    assert_eq!(index.table.as_deref(), Some("notes"));
    assert!(
        index
            .definition
            .as_deref()
            .unwrap()
            .starts_with("CREATE INDEX")
    );
    assert_eq!(
        object("notes_touch").expect("the trigger").kind,
        sqlview_driver::ObjectKind::Trigger
    );
    assert!(
        main.objects
            .iter()
            .all(|object| !object.name.starts_with("sqlite_")),
        "SQLite's own indexes for UNIQUE stay hidden"
    );
}
