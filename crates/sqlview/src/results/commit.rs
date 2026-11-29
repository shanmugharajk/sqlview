//! Committing the edits made in a table's grid, on the tab's own session.
//!
//! The statements run in one transaction (or in a savepoint inside the
//! user's), one at a time, and each must change exactly one row. If one
//! changes none (the row changed since it was read) or several, or fails,
//! everything is undone and nothing is changed.

use sqlview_driver::{Dialect, ExecutionEvent, Flow, Session};
use sqlview_sql::row_edits;

/// Runs `statements` as one commit. On failure, says which change failed and
/// why; the database is then as it was.
pub fn commit(session: &mut dyn Session, statements: &[String]) -> Result<(), String> {
    let inside_users_transaction = session.in_transaction();
    let dialect = session.dialect();
    let wrapping = row_edits::wrapping(inside_users_transaction, dialect);
    // The commit sets its own lock timeout; inside the user's transaction,
    // theirs is put back afterwards.
    let users_lock_timeout = if inside_users_transaction && dialect == Dialect::Postgres {
        Some(show(session, "SHOW lock_timeout")?)
    } else {
        None
    };
    for (index, step) in wrapping.begin.iter().enumerate() {
        if let Err(error) = run(session, step) {
            if index > 0 {
                undo(session, &wrapping.undo);
            }
            return Err(format!("Couldn't start the commit: {error}"));
        }
    }
    for (index, statement) in statements.iter().enumerate() {
        let outcome = match run(session, statement) {
            Ok(Some(1)) => continue,
            Ok(Some(0)) => format!(
                "Change {} matched no row: it was changed or deleted since it was read.",
                index + 1
            ),
            Ok(Some(rows)) => format!("Change {} would have changed {rows} rows.", index + 1),
            Ok(None) => format!("Change {} didn't say how many rows it changed.", index + 1),
            Err(error) => format!("Change {} failed: {error}", index + 1),
        };
        undo(session, &wrapping.undo);
        return Err(format!("{outcome} Nothing was changed."));
    }
    for step in &wrapping.finish {
        if let Err(error) = run(session, step) {
            undo(session, &wrapping.undo);
            // A COMMIT that fails (the connection dropped, say) may or may not
            // have been applied: say so rather than guess.
            return Err(format!(
                "Couldn't finish the commit: {error} Reload the table to see what was saved."
            ));
        }
    }
    if let Some(previous) = users_lock_timeout {
        let _ = run(session, &row_edits::restore_lock_timeout(&previous));
    }
    Ok(())
}

/// The first value a statement returns, as text (`SHOW lock_timeout`).
fn show(session: &mut dyn Session, sql: &str) -> Result<String, String> {
    let mut value = String::new();
    session
        .execute(sql, &mut |event| {
            if let ExecutionEvent::Rows(batch) = event
                && batch.row_count() > 0
            {
                value = crate::results::result_set::copy_text(batch.cell(0, 0));
            }
            Flow::Continue
        })
        .map_err(|error| error.to_string())?;
    Ok(value)
}

/// Runs one statement and returns how many rows it changed.
fn run(session: &mut dyn Session, sql: &str) -> Result<Option<u64>, String> {
    let mut rows_affected = None;
    session
        .execute(sql, &mut |event| {
            if let ExecutionEvent::StatementDone { summary, .. } = event {
                rows_affected = summary.rows_affected;
            }
            Flow::Continue
        })
        .map_err(|error| error.to_string())?;
    Ok(rows_affected)
}

fn undo(session: &mut dyn Session, steps: &[String]) {
    for step in steps {
        let _ = run(session, step);
    }
}

#[cfg(test)]
mod tests {
    use sqlview_driver::SqliteConfig;

    use super::*;

    fn session() -> (tempfile::TempDir, Box<dyn Session>) {
        let folder = tempfile::tempdir().unwrap();
        // sqlview never creates a database file; an empty file is a database.
        let path = folder.path().join("edits.db");
        std::fs::write(&path, b"").unwrap();
        let config = SqliteConfig {
            path,
            read_only: false,
        };
        let mut session: Box<dyn Session> = Box::new(sqlview_sqlite::open(&config).unwrap());
        run(
            session.as_mut(),
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT); \
             INSERT INTO notes VALUES (1, 'one'), (2, 'two')",
        )
        .unwrap();
        (folder, session)
    }

    fn bodies(session: &mut dyn Session) -> Vec<String> {
        let mut bodies = Vec::new();
        session
            .execute("SELECT body FROM notes ORDER BY id", &mut |event| {
                if let ExecutionEvent::Rows(batch) = event {
                    for row in 0..batch.row_count() {
                        bodies.push(crate::results::result_set::copy_text(batch.cell(row, 0)));
                    }
                }
                Flow::Continue
            })
            .unwrap();
        bodies
    }

    #[test]
    fn commits_every_change_or_none() {
        let (_folder, mut session) = session();
        let fine = "UPDATE notes SET body = 'uno' WHERE id = 1 AND body IS 'one'".to_string();
        let stale = "UPDATE notes SET body = 'dos' WHERE id = 2 AND body IS 'zwei'".to_string();
        let error = commit(session.as_mut(), &[fine.clone(), stale]).unwrap_err();
        assert!(error.starts_with("Change 2 matched no row"), "{error}");
        assert_eq!(
            bodies(session.as_mut()),
            ["one", "two"],
            "the first change was undone too"
        );

        commit(session.as_mut(), &[fine]).unwrap();
        assert_eq!(bodies(session.as_mut()), ["uno", "two"]);
        assert!(!session.in_transaction());
    }

    /// The first value of `sql`, as text.
    fn value(session: &mut dyn Session, sql: &str) -> String {
        show(session, sql).unwrap()
    }

    #[test]
    fn finds_the_integer_row_not_the_text_one() {
        let (_folder, mut session) = session();
        run(
            session.as_mut(),
            "CREATE TABLE loose (k PRIMARY KEY, v); INSERT INTO loose VALUES (1, 'number'), ('1', 'text')",
        )
        .unwrap();
        let table = row_edits::Table {
            namespace: "main",
            name: "loose",
        };
        let delete = row_edits::Change::Delete {
            key: vec![("k".into(), row_edits::Value::Integer(1))],
        };
        let statement = row_edits::statement(&table, &delete, Dialect::Sqlite);
        commit(session.as_mut(), &[statement]).unwrap();
        assert_eq!(
            value(session.as_mut(), "SELECT group_concat(v) FROM loose"),
            "text"
        );
    }

    #[test]
    fn postgres_json_backslashes_and_the_users_lock_timeout() {
        let config = sqlview_driver::PostgresConfig {
            port: 54329,
            ..sqlview_driver::PostgresConfig::new("sqlview", "shop")
        };
        let Ok(session) = sqlview_postgres::open(&config, Some("sqlview")) else {
            eprintln!("skipping: the dev Postgres isn't running");
            return;
        };
        let mut session: Box<dyn Session> = Box::new(session);
        run(
            session.as_mut(),
            "SET standard_conforming_strings = off; \
             CREATE TEMP TABLE notes (id int PRIMARY KEY, doc json, path text); \
             INSERT INTO notes VALUES (1, '{\"a\": 1}', 'x')",
        )
        .unwrap();
        let schema = value(
            session.as_mut(),
            "SELECT nspname FROM pg_namespace WHERE oid = pg_my_temp_schema()",
        );
        let table = row_edits::Table {
            namespace: &schema,
            name: "notes",
        };
        let text = |value: &str| row_edits::Value::Text(value.into());
        let update = row_edits::Change::Update {
            key: vec![("id".into(), row_edits::Value::Integer(1))],
            cells: vec![
                row_edits::CellChange {
                    column: "doc".into(),
                    original: text("{\"a\": 1}"),
                    new: text("{\"a\": 2}"),
                    compare_as_text: true,
                },
                row_edits::CellChange {
                    column: "path".into(),
                    original: text("x"),
                    new: text(r"C:\temp\"),
                    compare_as_text: false,
                },
            ],
        };
        run(session.as_mut(), "BEGIN; SET LOCAL lock_timeout = '7s'").unwrap();
        let statement = row_edits::statement(&table, &update, Dialect::Postgres);
        commit(session.as_mut(), &[statement]).unwrap();
        assert_eq!(
            value(session.as_mut(), "SHOW lock_timeout"),
            "7s",
            "the user's own, put back"
        );
        run(session.as_mut(), "COMMIT").unwrap();
        assert_eq!(
            value(session.as_mut(), "SELECT doc::text FROM notes"),
            "{\"a\": 2}"
        );
        assert_eq!(
            value(session.as_mut(), "SELECT path FROM notes"),
            r"C:\temp\"
        );
    }

    #[test]
    fn leaves_the_users_transaction_open() {
        let (_folder, mut session) = session();
        run(session.as_mut(), "BEGIN").unwrap();
        let change = "DELETE FROM notes WHERE id = 2".to_string();
        commit(session.as_mut(), &[change]).unwrap();
        assert!(session.in_transaction(), "still the user's to commit");
        run(session.as_mut(), "ROLLBACK").unwrap();
        assert_eq!(bodies(session.as_mut()), ["one", "two"]);
    }
}
