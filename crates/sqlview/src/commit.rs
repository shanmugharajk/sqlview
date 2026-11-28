//! Committing the edits made in a table's grid, on the tab's own session.
//!
//! The statements run in one transaction (or in a savepoint inside the
//! user's), one at a time, and each must change exactly one row. If one
//! changes none (the row changed since it was read) or several, or fails,
//! everything is undone and nothing is changed.

use sqlview_driver::{ExecutionEvent, Flow, Session};
use sqlview_sql::row_edits;

/// Runs `statements` as one commit. On failure, says which change failed and
/// why; the database is then as it was.
pub fn commit(session: &mut dyn Session, statements: &[String]) -> Result<(), String> {
    let wrapping = row_edits::wrapping(session.in_transaction(), session.dialect());
    for step in &wrapping.begin {
        run(session, step).map_err(|error| format!("Couldn't start the commit: {error}"))?;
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
            return Err(format!("Couldn't commit: {error} Nothing was changed."));
        }
    }
    Ok(())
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
                        bodies.push(crate::result_set::copy_text(batch.cell(row, 0)));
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
