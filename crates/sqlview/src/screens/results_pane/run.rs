//! Running SQL in the pane. A request passes through these stages, in the
//! order this file reads:
//!
//! 1. `request`: SQL that would destroy data is held (`Held::Unconfirmed`)
//!    until the user confirms it. Asking again for the held SQL confirms it.
//! 2. `start`: staged grid edits must be committed or discarded first, and a
//!    closed connection that isn't opened unasked is held
//!    (`Held::AwaitingConnection`) until the user says Connect.
//! 3. `connect`, then `execute`: the request goes to the tab's session and
//!    the run is `RunState::Running`.
//! 4. `apply`: each update from the session streams into the grid.
//! 5. `finish`: the run is `RunState::Finished`, and the user's own SQL goes
//!    in the history.
//!
//! Beside the run, `first_value` asks the session one small question (a
//! table's row count) that the next run cancels rather than wait behind.

use std::time::Instant;

use gpui_kit::*;
use sqlview_driver::{Dialect, DriverError, ExecutionError, ExecutionEvent, StatementKind};
use sqlview_sql::{TokenKind, dangers, tokenize};

use crate::database::connection::State;
use crate::database::query_history;
use crate::database::session_worker::{ExecutionUpdate, RequestId, SessionHandle};
use crate::results::result_set::{ResultSet, copy_text};
use crate::screens::format::line_and_column;

use super::{
    ASIDE_BYTE_CAP, Held, Origin, READ_BEFORE_CONFIRMING, RUN_BYTE_CAP, Request, ResultsPane, Run,
    RunOutcome, RunState, editing,
};

impl ResultsPane {
    /// Runs `request`, unless something stands in the way: it would destroy
    /// data (the pane asks first), or its connection is closed and isn't
    /// opened unasked. Asking again for the run that's held is the go-ahead.
    pub fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        match self.held.take() {
            Some(held) if held.sql() == request.sql => self.go_ahead(held, cx),
            _ => self.start_unless_destructive(request, cx),
        }
    }

    /// The user asked again for the run that was held.
    fn go_ahead(&mut self, held: Held, cx: &mut Context<Self>) {
        match held {
            Held::AwaitingConnection(request) => self.connect_and_run(request, cx),
            Held::Unconfirmed {
                request,
                dangers,
                shown_at,
            } => {
                // Too soon to have read the warning: a double-tap or a held
                // key isn't a decision.
                if shown_at.elapsed() < READ_BEFORE_CONFIRMING {
                    self.held = Some(Held::Unconfirmed {
                        request,
                        dangers,
                        shown_at,
                    });
                } else {
                    self.start(request, cx);
                }
            }
        }
    }

    /// Starts `request`, or holds it for confirmation if it would destroy data.
    fn start_unless_destructive(&mut self, request: Request, cx: &mut Context<Self>) {
        let dangers = self.dangers_in(&request, cx);
        if dangers.is_empty() {
            self.start(request, cx);
            return;
        }
        self.held = Some(Held::Unconfirmed {
            request,
            dangers,
            shown_at: Instant::now(),
        });
        cx.notify();
    }

    /// What the user's own SQL would destroy, one line each. SQL sqlview
    /// wrote destroys nothing, and nothing can on a read-only connection.
    fn dangers_in(&self, request: &Request, cx: &App) -> Vec<String> {
        let by_the_user = matches!(request.origin, Origin::Editor { .. });
        if !by_the_user || self.connection.read(cx).read_only() {
            return Vec::new();
        }
        dangers(&request.sql, self.dialect)
    }

    /// Run anyway: runs what was held back for confirmation.
    pub(super) fn confirm_held(&mut self, cx: &mut Context<Self>) {
        match self.held.take() {
            Some(Held::Unconfirmed { request, .. }) => self.start(request, cx),
            other => self.held = other,
        }
    }

    /// Connect: connects, then runs what was waiting for it.
    pub(super) fn connect_held(&mut self, cx: &mut Context<Self>) {
        match self.held.take() {
            Some(Held::AwaitingConnection(request)) => self.connect_and_run(request, cx),
            other => self.held = other,
        }
    }

    pub(super) fn drop_held(&mut self, cx: &mut Context<Self>) {
        self.held = None;
        cx.notify();
    }

    fn connect_and_run(&mut self, request: Request, cx: &mut Context<Self>) {
        self.connect(cx);
        self.execute(request, cx);
    }

    /// Runs `request` once nothing would be lost to it and its session may
    /// be opened.
    fn start(&mut self, request: Request, cx: &mut Context<Self>) {
        // A new run would lose them.
        if self.staged_edits_come_first(cx) {
            return;
        }
        if self.session.handle.is_none() {
            if !self.may_connect(cx) {
                self.held = Some(Held::AwaitingConnection(request));
                cx.notify();
                return;
            }
            self.connect(cx);
        }
        self.execute(request, cx);
    }

    /// Whether the session may be opened without asking: the connection is
    /// open or opening, which was the user's say-so, or it's a local file.
    fn may_connect(&self, cx: &App) -> bool {
        let connection = self.connection.read(cx);
        matches!(connection.state(), State::Open | State::Connecting)
            || connection.opens_without_asking()
    }

    /// Opens the pane's session, and the connection itself (for its tables)
    /// if it's closed. A failure to connect ends the run waiting on it.
    fn connect(&mut self, cx: &mut Context<Self>) {
        self.connection
            .update(cx, |connection, cx| connection.open(cx));
        let (config, password) = {
            let connection = self.connection.read(cx);
            (connection.config().clone(), connection.password_for_a_tab())
        };
        let (session, connected) = SessionHandle::connect(config, password.typed);
        self.session.handle = Some(session);
        self.session.failed = false;
        cx.spawn(async move |this, cx| {
            let outcome = connected
                .recv_async()
                .await
                .unwrap_or_else(|_| Err(DriverError::new("The database session stopped.")));
            if let Err(error) = outcome {
                let _ = this.update(cx, |this, cx| {
                    this.session.handle = None;
                    this.session.failed = true;
                    this.finish(Err(ExecutionError::Session(error)), cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Sends `request` to the session, in place of whatever was running.
    fn execute(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session.handle else {
            return;
        };
        if let RunState::Running(run) = &self.run {
            session.cancel(run.id);
        }
        if let Some(aside) = self.session.aside.take() {
            session.cancel(aside);
        }
        let Request { sql, origin } = request;
        let execution = session.execute(sql.clone(), RUN_BYTE_CAP);
        let id = execution.id;
        self.run = RunState::Running(Run {
            id,
            started: Instant::now(),
            ends_a_transaction: sqlview_sql::ends_a_transaction(&sql, self.dialect),
            sql,
            origin,
            first_rows_after: None,
            rows_affected: 0,
            statements_done: 0,
            cut_off: false,
            schema_may_have_changed: false,
        });
        self.held = None;
        self.note = None;
        self.cover = None;
        self.reviewing = false;
        self.row_panel = None;
        self.update_results(cx, |table| table.clear());

        cx.spawn(async move |this, cx| {
            while let Ok(update) = execution.updates.recv_async().await {
                if this
                    .update(cx, |this, cx| this.apply(id, update, cx))
                    .is_err()
                {
                    return;
                }
            }
            // The worker hung up without saying how the run ended.
            let stopped = Err(ExecutionError::Session(DriverError::new(
                "The database session stopped unexpectedly.",
            )));
            let _ = this.update(cx, |this, cx| {
                this.apply(id, ExecutionUpdate::Finished(stopped), cx)
            });
        })
        .detach();
        cx.notify();
    }

    /// Stops the run under way, if there is one.
    pub fn cancel(&self) {
        if let (RunState::Running(run), Some(session)) = (&self.run, &self.session.handle) {
            session.cancel(run.id);
        }
    }

    /// Applies one update from run `id`. Updates from older runs are ignored.
    fn apply(&mut self, id: RequestId, update: ExecutionUpdate, cx: &mut Context<Self>) {
        let RunState::Running(run) = &mut self.run else {
            return;
        };
        if run.id != id {
            return;
        }
        match update {
            ExecutionUpdate::Event(ExecutionEvent::ResultStarted { columns, .. }) => {
                // A table shown whole can be edited, once its key columns are found.
                let edits = match &run.origin {
                    Origin::Table(table) => editing::edits_for(table, &columns),
                    Origin::Editor { .. } | Origin::Command => None,
                };
                self.update_results(cx, |table| {
                    table.start_result(ResultSet::new(columns));
                    table.set_edits(edits);
                });
            }
            ExecutionUpdate::Event(ExecutionEvent::Rows(batch)) => {
                run.first_rows_after
                    .get_or_insert_with(|| run.started.elapsed());
                self.grid.update(cx, |table, cx| {
                    if table.delegate_mut().append(batch) {
                        table.refresh(cx);
                    }
                    cx.notify();
                });
            }
            ExecutionUpdate::Event(ExecutionEvent::StatementDone { summary, .. }) => {
                run.statements_done += 1;
                run.rows_affected += summary.rows_affected.unwrap_or(0);
                run.cut_off |= summary.stopped_early;
                run.schema_may_have_changed |= match summary.kind {
                    StatementKind::SchemaChange => true,
                    StatementKind::Transaction => run.ends_a_transaction,
                    _ => false,
                };
            }
            ExecutionUpdate::Event(ExecutionEvent::Notice(_)) => {}
            ExecutionUpdate::Transaction(open) => self.session.in_transaction = open,
            ExecutionUpdate::Finished(outcome) => self.finish(outcome, cx),
        }
        cx.notify();
    }

    fn finish(&mut self, outcome: Result<(), ExecutionError>, cx: &mut Context<Self>) {
        let RunState::Running(run) = std::mem::replace(&mut self.run, RunState::Idle) else {
            return;
        };
        let outcome = match outcome {
            Ok(()) => RunOutcome::Succeeded {
                elapsed: run.started.elapsed(),
            },
            Err(ExecutionError::Cancelled) => RunOutcome::Cancelled,
            Err(ExecutionError::Statement { message, position }) => RunOutcome::Failed {
                location: position.and_then(|at| run.describe_location(at)),
                message,
            },
            Err(ExecutionError::Session(error)) => RunOutcome::Failed {
                message: error.message,
                location: None,
            },
        };
        if run.schema_may_have_changed {
            self.connection
                .update(cx, |connection, cx| connection.reload_schema(cx));
        }
        self.record_in_history(&run, &outcome, cx);
        self.run = RunState::Finished(run, outcome);
    }

    /// Records SQL the user ran (not SQL we wrote, like opening a table).
    fn record_in_history(&self, run: &Run, outcome: &RunOutcome, cx: &mut Context<Self>) {
        let by_the_user = matches!(run.origin, Origin::Editor { .. });
        if !by_the_user || sets_a_password(&run.sql, self.dialect) {
            return;
        }
        let mut recorded = sqlview_store::history::Run::now(run.sql.trim(), run.started.elapsed());
        match outcome {
            RunOutcome::Succeeded { .. } => {
                let returned = self.row_count(cx);
                let rows = if returned > 0 {
                    returned as u64
                } else {
                    run.rows_affected
                };
                recorded.rows = Some(rows);
                // What ran without an error teaches completion the names in use.
                self.connection.update(cx, |connection, cx| {
                    connection.learn_from(&recorded.sql, cx)
                });
            }
            RunOutcome::Failed { message, .. } => recorded.error = Some(message.clone()),
            RunOutcome::Cancelled => return,
        }
        let connection = self.connection.read(cx).saved().key();
        query_history::record(connection, recorded, cx);
    }

    /// Runs `sql` beside what the grid shows, and gives its first value as
    /// text: a table's row count. It takes its turn on the pane's session,
    /// and the next run cancels it rather than wait behind it. `None` when
    /// there's no session to ask, or it failed or was cancelled.
    pub fn first_value(&mut self, sql: String, cx: &mut Context<Self>) -> Task<Option<String>> {
        let Some(session) = &mut self.session.handle else {
            return Task::ready(None);
        };
        if let Some(earlier) = self.session.aside.take() {
            session.cancel(earlier);
        }
        let execution = session.execute(sql, ASIDE_BYTE_CAP);
        let id = execution.id;
        self.session.aside = Some(id);
        cx.spawn(async move |this, cx| {
            let mut value = None;
            let mut succeeded = false;
            while let Ok(update) = execution.updates.recv_async().await {
                match update {
                    ExecutionUpdate::Event(ExecutionEvent::Rows(batch)) if value.is_none() => {
                        value = Some(copy_text(batch.cell(0, 0)));
                    }
                    ExecutionUpdate::Finished(outcome) => succeeded = outcome.is_ok(),
                    _ => {}
                }
            }
            let _ = this.update(cx, |this, _| {
                if this.session.aside == Some(id) {
                    this.session.aside = None;
                }
            });
            value.filter(|_| succeeded)
        })
    }
}

/// Whether `sql` sets a password (`ALTER ROLE … PASSWORD '…'`): such SQL is
/// never written to the history, where it would sit in plain text.
fn sets_a_password(sql: &str, dialect: Dialect) -> bool {
    tokenize(sql, dialect).iter().any(|token| {
        token.kind == TokenKind::Word && sql[token.range.clone()].eq_ignore_ascii_case("PASSWORD")
    })
}

impl Run {
    /// "line 3, column 14" for a byte offset in the run's SQL, counted in
    /// the editor. `None` for SQL that isn't in the editor.
    fn describe_location(&self, offset: usize) -> Option<String> {
        let Origin::Editor {
            line: start_line,
            column: start_column,
        } = self.origin
        else {
            return None;
        };
        let (line, column) = line_and_column(&self.sql, offset);
        let column = if line == 1 {
            start_column + column - 1
        } else {
            column
        };
        Some(format!("line {}, column {column}", start_line + line - 1))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that brings in GPUI's own `test` attribute.
    use super::{Dialect, sets_a_password};

    #[test]
    fn knows_sql_that_sets_a_password() {
        assert!(sets_a_password(
            "ALTER ROLE app PASSWORD 'secret'",
            Dialect::Postgres
        ));
        assert!(sets_a_password(
            "create user app with password 'x'",
            Dialect::Postgres
        ));
        assert!(!sets_a_password(
            "SELECT password_hash FROM users",
            Dialect::Postgres
        ));
        assert!(!sets_a_password("SELECT 'password'", Dialect::Postgres));
    }
}
