//! sqlview's Postgres driver, built on tokio-postgres.
//!
//! The driver traits are synchronous, so each session owns a small
//! single-threaded Tokio runtime and blocks on it. The runtime only exists
//! once someone connects to Postgres, so startup never pays for it.
//!
//! Laid out like the SQLite driver: `connect` opens a session, `execute`
//! runs a script and streams its results, `types` turns Postgres's values into
//! cells, `schema` reads the catalog, and `cancel` interrupts a running
//! statement. Postgres adds `transaction` (following transactions from the
//! statements run), `url` and `pgpass`.

mod cancel;
mod connect;
mod execute;
mod pgpass;
mod schema;
mod transaction;
mod types;
mod url;

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

use postgres_native_tls::MakeTlsConnector;
use sqlview_driver::{
    CancelHandle, Dialect, DriverError, ExecutionError, ExecutionEvent, Flow, Schema, Session,
};
use tokio::runtime::Runtime;
use tokio_postgres::Client;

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
    /// Cancels sent from other threads that the server hasn't received yet.
    cancels_in_flight: Arc<AtomicUsize>,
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
        self.run_script(sql, on_event)
    }

    fn in_transaction(&self) -> bool {
        self.in_transaction
    }

    fn is_connected(&self) -> bool {
        !self.client.is_closed()
    }

    fn load_schema(&mut self) -> Result<Schema, DriverError> {
        self.runtime.block_on(schema::load(&self.client))
    }

    fn cancel_handle(&self) -> Box<dyn CancelHandle> {
        cancel::handle(self)
    }
}
