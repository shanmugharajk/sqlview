//! sqlview's Postgres driver, built on tokio-postgres.
//!
//! The driver traits are synchronous, so each session owns a small
//! single-threaded Tokio runtime and blocks on it. The runtime only exists
//! once someone connects to Postgres, so startup never pays for it.

mod connect;
mod execute;
mod pgpass;
mod schema;
mod types;
mod url;

use std::sync::mpsc;

use postgres_native_tls::MakeTlsConnector;
use sqlview_driver::{
    CancelHandle, Dialect, DriverError, ExecutionError, ExecutionEvent, Flow, Schema, Session,
};
use tokio::runtime::Runtime;
use tokio_postgres::{CancelToken, Client};

pub use connect::open;
pub use pgpass::password_from_pgpass;
pub use url::parse_url;

/// A session on one Postgres database.
pub struct PostgresSession {
    runtime: Runtime,
    client: Client,
    tls: MakeTlsConnector,
    /// Notices (`RAISE NOTICE`, warnings) the server sent, waiting to be reported.
    notices: mpsc::Receiver<String>,
    in_transaction: bool,
}

impl Session for PostgresSession {
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }

    fn execute(
        &mut self,
        sql: &str,
        on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
    ) -> Result<(), ExecutionError> {
        for statement in sqlview_sql::split_statements(sql, Dialect::Postgres) {
            let text = &sql[statement.clone()];
            let cancel = self.client.cancel_token();
            let outcome = self.runtime.block_on(execute::run_statement(
                &self.client,
                text,
                statement.start,
                on_event,
                || cancel_in_background(cancel.clone(), self.tls.clone()),
            ));
            self.report_notices(on_event);
            if outcome.is_err() && self.client.is_closed() {
                return Err(ExecutionError::Session(DriverError::new(
                    "The connection to the server was lost.",
                )));
            }
            outcome?;
            self.in_transaction = transaction_state_after(text, self.in_transaction);
        }
        Ok(())
    }

    fn in_transaction(&self) -> bool {
        self.in_transaction
    }

    fn is_connected(&self) -> bool {
        !self.client.is_closed()
    }

    fn load_schema(&mut self) -> Result<Schema, DriverError> {
        self.runtime
            .block_on(schema::load(&self.client))
            .map_err(|error| DriverError::new(error.to_string()))
    }

    fn cancel_handle(&self) -> Box<dyn CancelHandle> {
        Box::new(PostgresCancelHandle {
            token: self.client.cancel_token(),
            tls: self.tls.clone(),
        })
    }
}

impl PostgresSession {
    fn report_notices(&self, on_event: &mut dyn FnMut(ExecutionEvent) -> Flow) {
        for notice in self.notices.try_iter() {
            on_event(ExecutionEvent::Notice(notice));
        }
    }
}

/// Whether a transaction is open after `statement` ran successfully.
///
/// tokio-postgres doesn't expose the server's transaction status, so we follow
/// the statements that open and close transactions.
fn transaction_state_after(statement: &str, was_in_transaction: bool) -> bool {
    let mut words = statement
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_uppercase);
    match (words.next().as_deref(), words.next().as_deref()) {
        (Some("BEGIN" | "START"), _) => true,
        (Some("COMMIT" | "END" | "ABORT"), _) => false,
        (Some("ROLLBACK"), Some("TO")) => was_in_transaction,
        (Some("ROLLBACK"), _) => false,
        (Some("PREPARE"), Some("TRANSACTION")) => false,
        _ => was_in_transaction,
    }
}

/// Cancels the session's running statement.
///
/// A Postgres cancel opens its own connection to the server, so it runs on a
/// short-lived thread and never blocks the caller.
struct PostgresCancelHandle {
    token: CancelToken,
    tls: MakeTlsConnector,
}

impl CancelHandle for PostgresCancelHandle {
    fn cancel(&self) {
        cancel_in_background(self.token.clone(), self.tls.clone());
    }
}

fn cancel_in_background(token: CancelToken, tls: MakeTlsConnector) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if let Ok(runtime) = runtime {
            // If the cancel can't reach the server, the statement simply runs to the end.
            let _ = runtime.block_on(token.cancel_query(tls));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::transaction_state_after;

    #[test]
    fn follows_statements_that_open_and_close_transactions() {
        assert!(transaction_state_after("BEGIN", false));
        assert!(transaction_state_after(
            "start transaction read only",
            false
        ));
        assert!(!transaction_state_after("COMMIT", true));
        assert!(!transaction_state_after("rollback", true));
        assert!(transaction_state_after("ROLLBACK TO SAVEPOINT a", true));
        assert!(transaction_state_after("SELECT 1", true));
        assert!(!transaction_state_after("SELECT 1", false));
    }
}
