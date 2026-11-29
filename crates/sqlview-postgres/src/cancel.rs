//! Stopping a statement the server is running.
//!
//! A Postgres cancel isn't a message on the session's own connection: it
//! opens a separate connection to the server, which interrupts whatever the
//! session happens to be running when it arrives. Three things follow:
//!
//! - **The user's cancel** ([`handle`]) runs on a short-lived thread of its
//!   own, so it never blocks the caller, and counts itself in flight until
//!   the server has it.
//! - **Before each statement**, the session waits for any cancel still in
//!   flight ([`PostgresSession::wait_for_cancels_to_land`]), so a late cancel
//!   can't land on the statement about to start.
//! - **Cutting a result short** ([`Stopper`]) cancels the statement so the
//!   server stops sending rows, except inside a transaction, which a cancel
//!   would abort: there the rest of the rows are read and dropped.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use postgres_native_tls::MakeTlsConnector;
use sqlview_driver::CancelHandle;
use tokio_postgres::CancelToken;

use crate::PostgresSession;

/// How long a statement waits for an earlier cancel to be delivered before starting.
const CANCEL_DELIVERY_TIMEOUT: Duration = Duration::from_secs(2);

/// A handle that cancels `session`'s running statement, from any thread.
pub fn handle(session: &PostgresSession) -> Box<dyn CancelHandle> {
    Box::new(PostgresCancelHandle {
        token: session.client.cancel_token(),
        tls: session.tls.clone(),
        in_flight: session.cancels_in_flight.clone(),
    })
}

impl PostgresSession {
    /// Waits for every cancel sent earlier to reach the server, so none lands
    /// on the statement about to start.
    pub(crate) fn wait_for_cancels_to_land(&self) {
        let started = Instant::now();
        while self.cancels_in_flight.load(Ordering::Acquire) > 0
            && started.elapsed() < CANCEL_DELIVERY_TIMEOUT
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// How to stop the server sending the next statement's rows.
    pub(crate) fn stopper(&self) -> Stopper<'_> {
        Stopper {
            token: self.client.cancel_token(),
            tls: &self.tls,
            in_transaction: self.in_transaction,
        }
    }
}

struct PostgresCancelHandle {
    token: CancelToken,
    tls: MakeTlsConnector,
    in_flight: Arc<AtomicUsize>,
}

impl CancelHandle for PostgresCancelHandle {
    fn cancel(&self) {
        let (token, tls, in_flight) =
            (self.token.clone(), self.tls.clone(), self.in_flight.clone());
        in_flight.fetch_add(1, Ordering::AcqRel);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if let Ok(runtime) = runtime {
                // If the cancel can't reach the server, the statement simply runs to the end.
                let _ = runtime.block_on(token.cancel_query(tls));
            }
            in_flight.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

/// How to stop the server sending rows when the caller has seen enough.
pub struct Stopper<'a> {
    token: CancelToken,
    tls: &'a MakeTlsConnector,
    /// Inside a transaction a cancel would abort it, so the rest of the rows
    /// are read and dropped instead.
    in_transaction: bool,
}

impl Stopper<'_> {
    /// Asks the server to stop sending rows, unless that would abort the
    /// user's transaction.
    pub async fn stop_sending_rows(&self) {
        if !self.in_transaction {
            // Waiting for the cancel to be delivered keeps it from landing on
            // whatever runs next.
            let _ = self.token.cancel_query(self.tls.clone()).await;
        }
    }
}
