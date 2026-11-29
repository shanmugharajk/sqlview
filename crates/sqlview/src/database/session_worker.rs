//! Runs a database session on its own thread, so the UI never waits on a database.
//!
//! The UI holds a [`SessionHandle`]. Each request goes to the worker thread
//! over a channel, and its results come back over another one, which the UI
//! awaits without blocking a frame. Requests run one at a time, in order.

use std::sync::{Arc, Mutex};
use std::thread;

use sqlview_driver::{
    CancelHandle, ConnectionConfig, Dialect, DriverError, ExecutionError, ExecutionEvent, Flow,
    Schema, Session,
};

use crate::database::drivers;

/// Identifies one request, so a cancel can only ever stop the request it was meant for.
pub type RequestId = u64;

/// What the UI receives while its SQL runs.
#[derive(Debug)]
pub enum ExecutionUpdate {
    Event(ExecutionEvent),
    /// Whether the session has a transaction open once the request is done.
    /// Sent just before `Finished`.
    Transaction(bool),
    /// Always the last update for a request.
    Finished(Result<(), ExecutionError>),
}

/// A running SQL request: its id (for cancelling) and its stream of updates.
pub struct Execution {
    pub id: RequestId,
    pub updates: flume::Receiver<ExecutionUpdate>,
}

enum Request {
    Execute {
        id: RequestId,
        sql: String,
        /// Stop reading rows once this run's results take this many bytes.
        result_byte_cap: usize,
        updates: flume::Sender<ExecutionUpdate>,
    },
    LoadSchema {
        reply: flume::Sender<Result<Schema, DriverError>>,
    },
    /// Edits from a table's grid, committed together or not at all.
    Commit {
        statements: Vec<String>,
        reply: flume::Sender<Commit>,
    },
}

/// How a commit of grid edits went, and whether a transaction is open after it.
#[derive(Debug)]
pub struct Commit {
    pub outcome: Result<(), String>,
    pub in_transaction: bool,
}

/// The UI's side of a session running on a worker thread.
///
/// Dropping the handle closes the session once its current request finishes.
pub struct SessionHandle {
    requests: flume::Sender<Request>,
    canceller: Arc<Canceller>,
    next_request_id: RequestId,
}

impl SessionHandle {
    /// Starts connecting on a new worker thread and returns at once.
    ///
    /// The returned receiver reports the outcome of connecting. Requests sent
    /// before then wait their turn and run once the session is open.
    /// `password`, when given, is used instead of the one in the Keychain.
    pub fn connect(
        config: ConnectionConfig,
        password: Option<String>,
    ) -> (Self, flume::Receiver<Result<Dialect, DriverError>>) {
        let (requests, incoming) = flume::unbounded();
        let (connected, connection_outcome) = flume::bounded(1);
        let canceller = Arc::new(Canceller::default());

        let worker_canceller = canceller.clone();
        thread::Builder::new()
            .name("sqlview-session".into())
            .spawn(move || run_worker(config, password, incoming, connected, worker_canceller))
            .expect("the OS can start a thread");

        let handle = Self {
            requests,
            canceller,
            next_request_id: 1,
        };
        (handle, connection_outcome)
    }

    /// Runs `sql` (one or more statements). Once the run's results hold
    /// `result_byte_cap` bytes, further rows are cut off and their statements closed.
    pub fn execute(&mut self, sql: String, result_byte_cap: usize) -> Execution {
        let id = self.next_request_id;
        self.next_request_id += 1;
        let (updates, receiver) = flume::unbounded();
        self.send(Request::Execute {
            id,
            sql,
            result_byte_cap,
            updates,
        });
        Execution {
            id,
            updates: receiver,
        }
    }

    pub fn load_schema(&self) -> flume::Receiver<Result<Schema, DriverError>> {
        let (reply, receiver) = flume::bounded(1);
        self.send(Request::LoadSchema { reply });
        receiver
    }

    /// Commits edits from a table's grid: every statement must change exactly
    /// one row, or none of them is kept.
    pub fn commit(&self, statements: Vec<String>) -> flume::Receiver<Commit> {
        let (reply, receiver) = flume::bounded(1);
        self.send(Request::Commit { statements, reply });
        receiver
    }

    /// Cancels request `id` if it's still running. Does nothing otherwise.
    pub fn cancel(&self, id: RequestId) {
        self.canceller.cancel(id);
    }

    fn send(&self, request: Request) {
        // The worker only stops when this handle is dropped, so it's still listening.
        let _ = self.requests.send(request);
    }
}

/// Lets the UI cancel the running request from its own thread.
///
/// One lock covers switching requests and cancelling, so a cancel aimed at one
/// request can never land on the next. The `cancelled` flag catches a cancel
/// that arrives while nothing is executing, such as between two statements
/// of a script: the worker stops at the next statement boundary.
#[derive(Default)]
struct Canceller {
    state: Mutex<CancelState>,
}

#[derive(Default)]
struct CancelState {
    session_cancel: Option<Box<dyn CancelHandle>>,
    running: Option<RequestId>,
    cancelled: bool,
}

impl Canceller {
    fn cancel(&self, id: RequestId) {
        let mut state = self.state.lock().expect("canceller lock");
        if state.running == Some(id) {
            state.cancelled = true;
            if let Some(cancel) = &state.session_cancel {
                cancel.cancel();
            }
        }
    }

    fn cancel_running(&self) {
        let running = self.state.lock().expect("canceller lock").running;
        if let Some(id) = running {
            self.cancel(id);
        }
    }

    fn set_session(&self, cancel: Box<dyn CancelHandle>) {
        self.state.lock().expect("canceller lock").session_cancel = Some(cancel);
    }

    fn set_running(&self, id: Option<RequestId>) {
        let mut state = self.state.lock().expect("canceller lock");
        state.running = id;
        state.cancelled = false;
    }

    fn is_cancelled(&self) -> bool {
        self.state.lock().expect("canceller lock").cancelled
    }
}

impl Drop for SessionHandle {
    /// A closed tab shouldn't leave a long query running on the server.
    fn drop(&mut self) {
        self.canceller.cancel_running();
    }
}

/// The worker thread: opens the session, then answers requests one at a time
/// until the handle is dropped.
fn run_worker(
    config: ConnectionConfig,
    password: Option<String>,
    incoming: flume::Receiver<Request>,
    connected: flume::Sender<Result<Dialect, DriverError>>,
    canceller: Arc<Canceller>,
) {
    let session = match drivers::open_session(&config, password.as_deref()) {
        Ok(session) => session,
        Err(error) => {
            let _ = connected.send(Err(error.clone()));
            fail_all(incoming, error);
            return;
        }
    };
    canceller.set_session(session.cancel_handle());
    let _ = connected.send(Ok(session.dialect()));
    let mut worker = Worker {
        session,
        config,
        password,
        canceller,
        lost_transaction: false,
    };
    for request in incoming.iter() {
        worker.answer(request);
    }
}

/// What the worker thread holds: the session, and what it takes to open a
/// fresh one when the connection drops.
struct Worker {
    session: Box<dyn Session>,
    config: ConnectionConfig,
    password: Option<String>,
    canceller: Arc<Canceller>,
    /// A drop noticed while a transaction was open, not yet reported to the user.
    lost_transaction: bool,
}

impl Worker {
    /// Answers one request, reconnecting first if the connection dropped
    /// since the last one.
    fn answer(&mut self, request: Request) {
        // Mark the request running first, so a cancel during a reconnect still counts.
        if let Request::Execute { id, .. } = &request {
            self.canceller.set_running(Some(*id));
        }
        if !self.session.is_connected()
            && let Err(error) = self.reconnect()
        {
            self.canceller.set_running(None);
            answer_with_error(request, error);
            return;
        }
        match request {
            Request::Execute {
                sql,
                result_byte_cap,
                updates,
                ..
            } => self.execute(&sql, result_byte_cap, &updates),
            Request::LoadSchema { reply } => {
                let _ = reply.send(self.load_schema());
            }
            Request::Commit { statements, reply } => {
                let _ = reply.send(self.commit(&statements));
            }
        }
    }

    /// Runs `sql`, sending its updates, and last whether a transaction is
    /// open and how the run ended.
    fn execute(
        &mut self,
        sql: &str,
        result_byte_cap: usize,
        updates: &flume::Sender<ExecutionUpdate>,
    ) {
        let mut outcome = if std::mem::take(&mut self.lost_transaction) {
            // Never carry on as if the lost transaction were still open.
            Err(ExecutionError::Session(connection_lost(true)))
        } else if self.canceller.is_cancelled() {
            Err(ExecutionError::Cancelled)
        } else {
            run_and_forward(
                self.session.as_mut(),
                sql,
                result_byte_cap,
                updates,
                &self.canceller,
            )
        };
        if !self.session.is_connected() {
            // This run found the connection gone. Say what was lost, and
            // reconnect now so the next run works. Never retry the SQL:
            // it may already have reached the server.
            outcome = Err(ExecutionError::Session(connection_lost(
                self.session.in_transaction(),
            )));
            let _ = self.reconnect();
        }
        self.canceller.set_running(None);
        let _ = updates.send(ExecutionUpdate::Transaction(self.session.in_transaction()));
        let _ = updates.send(ExecutionUpdate::Finished(outcome));
    }

    /// Loads the schema. A drop found on the way is remembered, so the next
    /// run reports a lost transaction, and the schema loads again on a fresh
    /// session.
    fn load_schema(&mut self) -> Result<Schema, DriverError> {
        let schema = self.session.load_schema();
        if self.session.is_connected() {
            return schema;
        }
        self.lost_transaction = self.session.in_transaction();
        self.reconnect()?;
        self.session.load_schema()
    }

    /// Commits a grid's edits ([`crate::results::commit`]).
    fn commit(&mut self, statements: &[String]) -> Commit {
        let outcome = if std::mem::take(&mut self.lost_transaction) {
            Err(connection_lost(true).message)
        } else {
            crate::results::commit::commit(self.session.as_mut(), statements)
        };
        Commit {
            outcome,
            in_transaction: self.session.in_transaction(),
        }
    }

    /// Opens a fresh session after the old one's connection dropped.
    fn reconnect(&mut self) -> Result<(), DriverError> {
        let session =
            drivers::open_session(&self.config, self.password.as_deref()).map_err(|error| {
                DriverError::new(format!(
                    "The connection was lost, and reconnecting failed: {error}"
                ))
            })?;
        self.canceller.set_session(session.cancel_handle());
        self.session = session;
        Ok(())
    }
}

fn connection_lost(was_in_transaction: bool) -> DriverError {
    DriverError::new(if was_in_transaction {
        "The connection was lost while a transaction was open, so the server rolled it back. \
         Run again to continue on a new connection."
    } else {
        "The connection was lost. Run again to continue on a new connection."
    })
}

fn answer_with_error(request: Request, error: DriverError) {
    match request {
        Request::Execute { updates, .. } => {
            let failure = Err(ExecutionError::Session(error));
            let _ = updates.send(ExecutionUpdate::Finished(failure));
        }
        Request::LoadSchema { reply } => {
            let _ = reply.send(Err(error));
        }
        Request::Commit { reply, .. } => {
            let _ = reply.send(Commit {
                outcome: Err(error.message),
                in_transaction: false,
            });
        }
    }
}

/// Runs the SQL, forwarding events, cutting off rows past the byte cap, and
/// stopping at the next statement if the request was cancelled.
fn run_and_forward(
    session: &mut dyn Session,
    sql: &str,
    result_byte_cap: usize,
    updates: &flume::Sender<ExecutionUpdate>,
    canceller: &Canceller,
) -> Result<(), ExecutionError> {
    let mut run_bytes = 0;
    session.execute(sql, &mut |event| {
        let flow = match &event {
            ExecutionEvent::Rows(batch) => {
                run_bytes += batch.byte_size();
                if run_bytes >= result_byte_cap || canceller.is_cancelled() {
                    Flow::Stop
                } else {
                    Flow::Continue
                }
            }
            ExecutionEvent::StatementDone { .. } if canceller.is_cancelled() => Flow::Stop,
            _ => Flow::Continue,
        };
        // If the UI has stopped listening, there's no point reading more rows.
        match updates.send(ExecutionUpdate::Event(event)) {
            Ok(()) => flow,
            Err(_) => Flow::Stop,
        }
    })
}

/// Answers every request that arrives after connecting failed.
fn fail_all(incoming: flume::Receiver<Request>, error: DriverError) {
    for request in incoming.iter() {
        answer_with_error(request, error.clone());
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sqlview_driver::SqliteConfig;

    use super::*;

    fn sqlite(dir: &tempfile::TempDir) -> ConnectionConfig {
        let path = dir.path().join("test.db");
        std::fs::File::create(&path).unwrap();
        ConnectionConfig::Sqlite(SqliteConfig {
            path,
            read_only: false,
        })
    }

    fn finish(execution: &Execution) -> (Vec<ExecutionEvent>, Result<(), ExecutionError>) {
        let mut events = Vec::new();
        for update in execution.updates.iter() {
            match update {
                ExecutionUpdate::Event(event) => events.push(event),
                ExecutionUpdate::Transaction(_) => {}
                ExecutionUpdate::Finished(outcome) => return (events, outcome),
            }
        }
        panic!("the worker hung up without finishing");
    }

    /// Whether the session reports a transaction open after running `sql`.
    fn transaction_open_after(session: &mut SessionHandle, sql: &str) -> bool {
        let execution = session.execute(sql.to_string(), usize::MAX);
        let mut open = None;
        for update in execution.updates.iter() {
            match update {
                ExecutionUpdate::Transaction(state) => open = Some(state),
                ExecutionUpdate::Finished(_) => break,
                ExecutionUpdate::Event(_) => {}
            }
        }
        open.expect("the worker reports the transaction state")
    }

    #[test]
    fn reports_whether_a_transaction_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let (mut session, _) = SessionHandle::connect(sqlite(&dir), None);
        assert!(!transaction_open_after(&mut session, "SELECT 1"));
        assert!(transaction_open_after(&mut session, "BEGIN"));
        assert!(transaction_open_after(&mut session, "SELECT 1"));
        assert!(!transaction_open_after(&mut session, "COMMIT"));
    }

    #[test]
    fn requests_queue_while_connecting_and_run_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let (mut session, connected) = SessionHandle::connect(sqlite(&dir), None);
        let create = session.execute("CREATE TABLE t (x)".into(), usize::MAX);
        let insert = session.execute("INSERT INTO t VALUES (1), (2)".into(), usize::MAX);
        assert_eq!(connected.recv().unwrap(), Ok(Dialect::Sqlite));

        finish(&create).1.unwrap();
        finish(&insert).1.unwrap();
        let schema = session.load_schema().recv().unwrap().unwrap();
        assert_eq!(schema.namespaces[0].relations[0].name, "t");
    }

    #[test]
    fn results_past_the_byte_cap_are_cut_off() {
        let dir = tempfile::tempdir().unwrap();
        let (mut session, _) = SessionHandle::connect(sqlite(&dir), None);
        let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 100000) SELECT i FROM n";
        let (events, outcome) = finish(&session.execute(sql.into(), 1));
        outcome.unwrap();
        let batches = events
            .iter()
            .filter(|event| matches!(event, ExecutionEvent::Rows(_)))
            .count();
        assert_eq!(batches, 1);
    }

    #[test]
    fn cancel_stops_only_the_request_it_names() {
        let dir = tempfile::tempdir().unwrap();
        let (mut session, connected) = SessionHandle::connect(sqlite(&dir), None);
        connected.recv().unwrap().unwrap();

        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
        let running = session.execute(endless.into(), usize::MAX);
        let queued = session.execute("SELECT 1".into(), usize::MAX);

        session.cancel(queued.id); // not running yet: no effect
        std::thread::sleep(Duration::from_millis(50));
        session.cancel(running.id);

        assert_eq!(finish(&running).1, Err(ExecutionError::Cancelled));
        finish(&queued).1.unwrap();
    }

    #[test]
    fn cancelling_between_statements_stops_the_script() {
        let dir = tempfile::tempdir().unwrap();
        let (mut session, connected) = SessionHandle::connect(sqlite(&dir), None);
        connected.recv().unwrap().unwrap();
        // Many quick statements: the cancel almost certainly lands between two of them.
        let script =
            "CREATE TABLE t (x);".to_string() + &"INSERT INTO t VALUES (1);".repeat(20_000);
        let running = session.execute(script, usize::MAX);
        std::thread::sleep(Duration::from_millis(20));
        session.cancel(running.id);
        assert_eq!(finish(&running).1, Err(ExecutionError::Cancelled));
    }

    #[test]
    fn postgres_runs_through_the_worker_after_loading_the_schema() {
        let config = sqlview_driver::PostgresConfig {
            port: 54329,
            ssl_mode: sqlview_driver::SslMode::Disable,
            connect_timeout_seconds: 2,
            ..sqlview_driver::PostgresConfig::new("sqlview", "shop")
        };
        let (mut session, connected) =
            SessionHandle::connect(ConnectionConfig::Postgres(config), Some("sqlview".into()));
        if connected.recv().unwrap().is_err() {
            eprintln!("skipping: no dev Postgres");
            return;
        }
        session.load_schema().recv().unwrap().unwrap();
        let running = session.execute("SELECT * FROM \"sales\".\"orders\"".into(), usize::MAX);
        let (events, outcome) = finish(&running);
        outcome.unwrap();
        let rows: usize = events
            .iter()
            .map(|event| match event {
                ExecutionEvent::Rows(batch) => batch.row_count(),
                _ => 0,
            })
            .sum();
        assert_eq!(rows, 200);
    }

    #[test]
    fn postgres_reconnects_after_the_connection_drops() {
        let Some((mut session, mut admin)) = two_dev_postgres_sessions() else {
            return;
        };
        let pid = backend_pid(&mut session);
        finish(&admin.execute(format!("SELECT pg_terminate_backend({pid})"), usize::MAX))
            .1
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));

        // The first run notices the dropped connection and fails; it reconnects for the next.
        let _ = finish(&session.execute("SELECT 1".into(), usize::MAX));
        finish(&session.execute("SELECT 1".into(), usize::MAX))
            .1
            .unwrap();
        assert_ne!(
            backend_pid(&mut session),
            pid,
            "a new backend serves the session"
        );
    }

    #[test]
    fn a_dropped_transaction_is_reported_not_hidden() {
        let Some((mut session, mut admin)) = two_dev_postgres_sessions() else {
            return;
        };
        finish(&session.execute("BEGIN".into(), usize::MAX))
            .1
            .unwrap();
        let pid = backend_pid(&mut session);
        finish(&admin.execute(format!("SELECT pg_terminate_backend({pid})"), usize::MAX))
            .1
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));

        let mut outcomes = vec![
            finish(&session.execute("SELECT 1".into(), usize::MAX)).1,
            finish(&session.execute("SELECT 1".into(), usize::MAX)).1,
        ];
        let after_reconnect = outcomes.pop().unwrap();
        let Err(ExecutionError::Session(error)) = outcomes.pop().unwrap() else {
            panic!("the first run after the drop should say what happened");
        };
        assert!(
            error.message.contains("rolled it back"),
            "{}",
            error.message
        );
        after_reconnect.unwrap();
    }

    #[test]
    fn a_drop_found_by_a_schema_reload_still_reports_the_lost_transaction() {
        let Some((mut session, mut admin)) = two_dev_postgres_sessions() else {
            return;
        };
        finish(&session.execute("BEGIN".into(), usize::MAX))
            .1
            .unwrap();
        let pid = backend_pid(&mut session);
        finish(&admin.execute(format!("SELECT pg_terminate_backend({pid})"), usize::MAX))
            .1
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));

        // The reload notices the drop, reconnects, and still returns the schema.
        session.load_schema().recv().unwrap().unwrap();
        let Err(ExecutionError::Session(error)) =
            finish(&session.execute("UPDATE x SET y = 1".into(), usize::MAX)).1
        else {
            panic!("the next run must report the rollback, not run on a new connection");
        };
        assert!(
            error.message.contains("rolled it back"),
            "{}",
            error.message
        );
        finish(&session.execute("SELECT 1".into(), usize::MAX))
            .1
            .unwrap();
    }

    /// Two sessions on the dev Postgres: one to test, one to act on it from outside.
    fn two_dev_postgres_sessions() -> Option<(SessionHandle, SessionHandle)> {
        let connect = || {
            let config = sqlview_driver::PostgresConfig {
                port: 54329,
                ssl_mode: sqlview_driver::SslMode::Disable,
                connect_timeout_seconds: 2,
                ..sqlview_driver::PostgresConfig::new("sqlview", "shop")
            };
            let (session, connected) =
                SessionHandle::connect(ConnectionConfig::Postgres(config), Some("sqlview".into()));
            connected.recv().unwrap().ok().map(|_| session)
        };
        match (connect(), connect()) {
            (Some(session), Some(admin)) => Some((session, admin)),
            _ => {
                eprintln!("skipping: no dev Postgres");
                None
            }
        }
    }

    fn backend_pid(session: &mut SessionHandle) -> i64 {
        let (events, outcome) =
            finish(&session.execute("SELECT pg_backend_pid()".into(), usize::MAX));
        outcome.unwrap();
        events
            .iter()
            .find_map(|event| match event {
                ExecutionEvent::Rows(batch) => match batch.cell(0, 0) {
                    sqlview_driver::Cell::Int(pid) => Some(pid),
                    _ => None,
                },
                _ => None,
            })
            .expect("a pid")
    }

    #[test]
    fn a_failed_connection_fails_every_request() {
        let dir = tempfile::tempdir().unwrap();
        let missing = ConnectionConfig::Sqlite(SqliteConfig {
            path: dir.path().join("missing.db"),
            read_only: false,
        });
        let (mut session, connected) = SessionHandle::connect(missing, None);
        assert!(connected.recv().unwrap().is_err());
        let (_, outcome) = finish(&session.execute("SELECT 1".into(), usize::MAX));
        assert!(matches!(outcome, Err(ExecutionError::Session(_))));
    }
}
