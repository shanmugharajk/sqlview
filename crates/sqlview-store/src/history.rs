//! Every query run, per connection, in a SQLite database. It's opened after
//! the first frame, never on the startup path.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

/// How many runs are kept per connection; older ones are dropped.
const KEEP_PER_CONNECTION: usize = 10_000;

pub struct History {
    database: Connection,
}

/// One run of a query, as recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub sql: String,
    /// When it ran, as seconds since 1970.
    pub ran_at: u64,
    pub duration: Duration,
    /// Rows returned or changed, when it succeeded.
    pub rows: Option<u64>,
    /// The error, when it failed.
    pub error: Option<String>,
}

impl Run {
    /// A run that finished just now.
    pub fn now(sql: impl Into<String>, duration: Duration) -> Self {
        let ran_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Run {
            sql: sql.into(),
            ran_at,
            duration,
            rows: None,
            error: None,
        }
    }
}

/// A query in the history: its latest run, and how often it was run.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub latest: Run,
    pub times_run: u64,
}

impl History {
    pub fn open(path: &Path) -> rusqlite::Result<History> {
        let database = Connection::open(path)?;
        // Another copy of sqlview may hold the file for a moment.
        database.busy_timeout(std::time::Duration::from_secs(2))?;
        database.execute_batch(
            "PRAGMA journal_mode = WAL;
             DROP TABLE IF EXISTS schema_cache; -- moved to its own database
             CREATE TABLE IF NOT EXISTS runs (
                 id INTEGER PRIMARY KEY,
                 connection TEXT NOT NULL,
                 sql TEXT NOT NULL,
                 ran_at INTEGER NOT NULL,
                 duration_us INTEGER NOT NULL,
                 rows INTEGER,
                 error TEXT
             );
             CREATE INDEX IF NOT EXISTS runs_by_connection ON runs (connection, id);",
        )?;
        Ok(History { database })
    }

    /// Records a run on the connection with key `connection`.
    pub fn record(&self, connection: &str, run: &Run) -> rusqlite::Result<()> {
        self.database.execute(
            "INSERT INTO runs (connection, sql, ran_at, duration_us, rows, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                connection,
                run.sql,
                run.ran_at,
                u64::try_from(run.duration.as_micros()).unwrap_or(u64::MAX),
                run.rows,
                run.error,
            ],
        )?;
        self.forget_oldest(connection)
    }

    /// The distinct queries run on `connection`, the most recently run first,
    /// keeping those that contain `filter` (in any case).
    pub fn entries(
        &self,
        connection: &str,
        filter: &str,
        limit: usize,
    ) -> rusqlite::Result<Vec<Entry>> {
        // With MAX(id), SQLite takes the other columns from the row holding
        // that maximum: each query's latest run.
        let mut query = self.database.prepare(
            "SELECT sql, ran_at, duration_us, rows, error, MAX(id), COUNT(*)
             FROM runs
             WHERE connection = ?1 AND instr(lower(sql), lower(?2)) > 0
             GROUP BY sql
             ORDER BY MAX(id) DESC
             LIMIT ?3",
        )?;
        let rows = query.query_map(params![connection, filter, limit], |row| {
            Ok(Entry {
                latest: Run {
                    sql: row.get(0)?,
                    ran_at: row.get(1)?,
                    duration: Duration::from_micros(row.get(2)?),
                    rows: row.get(3)?,
                    error: row.get(4)?,
                },
                times_run: row.get(6)?,
            })
        })?;
        rows.collect()
    }

    /// The SQL of the latest `limit` runs on `connection` that succeeded,
    /// the most recent first. A failed run may misspell a name.
    pub fn succeeded(&self, connection: &str, limit: usize) -> rusqlite::Result<Vec<String>> {
        let mut query = self.database.prepare(
            "SELECT sql FROM runs
             WHERE connection = ?1 AND error IS NULL
             ORDER BY id DESC
             LIMIT ?2",
        )?;
        let rows = query.query_map(params![connection, limit], |row| row.get(0))?;
        rows.collect()
    }

    /// Forgets every run of `sql` on `connection`.
    pub fn forget(&self, connection: &str, sql: &str) -> rusqlite::Result<()> {
        self.database.execute(
            "DELETE FROM runs WHERE connection = ?1 AND sql = ?2",
            params![connection, sql],
        )?;
        Ok(())
    }

    /// Forgets everything run on `connection`.
    pub fn clear(&self, connection: &str) -> rusqlite::Result<()> {
        self.database.execute(
            "DELETE FROM runs WHERE connection = ?1",
            params![connection],
        )?;
        Ok(())
    }

    fn forget_oldest(&self, connection: &str) -> rusqlite::Result<()> {
        self.database.execute(
            "DELETE FROM runs WHERE connection = ?1 AND id <= (
                 SELECT id FROM runs WHERE connection = ?1
                 ORDER BY id DESC LIMIT 1 OFFSET ?2
             )",
            params![connection, KEEP_PER_CONNECTION],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history() -> (tempfile::TempDir, History) {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(&folder.path().join("history.db")).unwrap();
        (folder, history)
    }

    fn run(sql: &str, rows: u64) -> Run {
        Run {
            rows: Some(rows),
            ..Run::now(sql, Duration::from_millis(3))
        }
    }

    #[test]
    fn lists_each_query_once_with_its_latest_run() {
        let (_folder, history) = history();
        history.record("shop", &run("SELECT 1", 1)).unwrap();
        history.record("shop", &run("SELECT 2", 1)).unwrap();
        history.record("shop", &run("SELECT 1", 7)).unwrap();
        history.record("other", &run("SELECT 3", 1)).unwrap();

        let entries = history.entries("shop", "", 10).unwrap();
        let listed: Vec<(&str, Option<u64>, u64)> = entries
            .iter()
            .map(|entry| {
                (
                    entry.latest.sql.as_str(),
                    entry.latest.rows,
                    entry.times_run,
                )
            })
            .collect();
        assert_eq!(listed, [("SELECT 1", Some(7), 2), ("SELECT 2", Some(1), 1)]);
    }

    #[test]
    fn filters_in_any_case() {
        let (_folder, history) = history();
        history
            .record("shop", &run("SELECT * FROM Orders", 1))
            .unwrap();
        history
            .record("shop", &run("SELECT * FROM customers", 1))
            .unwrap();
        let entries = history.entries("shop", "orDERS", 10).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].latest.sql, "SELECT * FROM Orders");
    }

    #[test]
    fn forgets_one_query_or_a_whole_connection() {
        let (_folder, history) = history();
        history.record("shop", &run("SELECT 1", 1)).unwrap();
        history.record("shop", &run("SELECT 1", 1)).unwrap();
        history.record("shop", &run("SELECT 2", 1)).unwrap();
        history.record("other", &run("SELECT 1", 1)).unwrap();

        history.forget("shop", "SELECT 1").unwrap();
        let left = history.entries("shop", "", 10).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].latest.sql, "SELECT 2");

        history.clear("shop").unwrap();
        assert!(history.entries("shop", "", 10).unwrap().is_empty());
        assert_eq!(history.entries("other", "", 10).unwrap().len(), 1);
    }

    #[test]
    fn lists_what_succeeded_latest_first() {
        let (_folder, history) = history();
        history.record("shop", &run("SELECT 1", 1)).unwrap();
        let failed = Run {
            error: Some("no such table: ordrs".into()),
            ..Run::now("SELECT * FROM ordrs", Duration::ZERO)
        };
        history.record("shop", &failed).unwrap();
        history.record("shop", &run("SELECT 2", 1)).unwrap();
        history.record("shop", &run("SELECT 1", 1)).unwrap();
        history.record("other", &run("SELECT 3", 1)).unwrap();

        assert_eq!(
            history.succeeded("shop", 10).unwrap(),
            ["SELECT 1", "SELECT 2", "SELECT 1"]
        );
        assert_eq!(history.succeeded("shop", 1).unwrap(), ["SELECT 1"]);
    }

    #[test]
    fn keeps_failures_with_their_error() {
        let (_folder, history) = history();
        let failed = Run {
            error: Some("no such table: ordrs".into()),
            ..Run::now("SELECT * FROM ordrs", Duration::ZERO)
        };
        history.record("shop", &failed).unwrap();
        assert_eq!(history.entries("shop", "", 10).unwrap()[0].latest, failed);
    }
}
