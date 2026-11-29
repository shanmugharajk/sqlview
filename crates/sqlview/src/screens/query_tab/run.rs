//! Running SQL in a tab: what ⌘↩ runs, the checks before it runs
//! (staged edits, destructive SQL, a closed connection), connecting the
//! tab's own session, and the updates that stream back until the run
//! finishes and is recorded in the history.

use std::ops::Range;
use std::time::Instant;

use gpui_kit::*;
use sqlview_driver::{Dialect, DriverError, ExecutionError, ExecutionEvent, StatementKind};
use sqlview_sql::{TokenKind, dangers, statement_at, tokenize};

use crate::database::connection::State;
use crate::database::query_history;
use crate::database::session_worker::{ExecutionUpdate, RequestId, SessionHandle};
use crate::results::result_set::ResultSet;
use crate::screens::format::line_and_column;
use crate::shell::actions::{CancelQuery, RunQuery};

use super::{
    PendingRun, QueryTab, READ_BEFORE_CONFIRMING, RUN_BYTE_CAP, Run, RunOutcome, RunState,
    TableView, UnconfirmedRun, editing,
};

impl QueryTab {
    /// ⌘↩: runs the selection, or the statement under the cursor.
    pub(super) fn run_query(&mut self, _: &RunQuery, _: &mut Window, cx: &mut Context<Self>) {
        let Some((sql, start)) = self.sql_to_run(cx) else {
            return;
        };
        // ⌘↩ again while asked to connect is the answer.
        if let Some(pending) = &self.awaiting_connection
            && pending.sql == sql
        {
            self.connect_and_run(cx);
            return;
        }
        // ⌘↩ again on the same SQL is the confirmation, once there's been
        // time to read the warning: a double-tap or a held key isn't a decision.
        if let Some(unconfirmed) = &self.unconfirmed
            && unconfirmed.sql == sql
        {
            if unconfirmed.shown_at.elapsed() >= READ_BEFORE_CONFIRMING {
                self.start_run(sql, Some(start), cx);
            }
            return;
        }
        let dangers = self.dangers_in(&sql);
        if !dangers.is_empty() && !self.connection.read(cx).read_only() {
            self.unconfirmed = Some(UnconfirmedRun {
                sql,
                start,
                dangers,
                shown_at: Instant::now(),
            });
            cx.notify();
            return;
        }
        self.start_run(sql, Some(start), cx);
    }

    /// The SQL to run, and the line and column it starts at in the editor.
    pub(super) fn sql_to_run(&self, cx: &App) -> Option<(String, (usize, usize))> {
        let editor = self.editor.read(cx);
        let text = editor.value();
        let selection = editor.selected_range();
        let range: Range<usize> = if selection.is_empty() {
            statement_at(&text, editor.cursor(), self.dialect)?
        } else {
            selection
        };
        let sql = text.get(range.clone())?.to_string();
        let start = line_and_column(&text, range.start);
        (!sql.trim().is_empty()).then_some((sql, start))
    }

    /// What the statements in `sql` would destroy, one line each.
    pub(super) fn dangers_in(&self, sql: &str) -> Vec<String> {
        dangers(sql, self.dialect)
    }

    /// Runs what was held back for confirmation.
    pub(super) fn confirm_run(&mut self, cx: &mut Context<Self>) {
        if let Some(unconfirmed) = self.unconfirmed.take() {
            self.start_run(unconfirmed.sql, Some(unconfirmed.start), cx);
        }
    }

    /// Shows the rows of relation `relation` in namespace `namespace` of the
    /// connection's schema.
    pub fn open_relation(&mut self, namespace: usize, relation: usize, cx: &mut Context<Self>) {
        let Some(schema) = self.connection.read(cx).schema().cloned() else {
            return;
        };
        let Some(namespace) = schema.namespaces.get(namespace) else {
            return;
        };
        let Some(relation) = namespace.relations.get(relation) else {
            return;
        };
        let name = self.dialect.qualified_name(&namespace.name, &relation.name);
        // A table's rows can be edited when they can be found again: by the
        // primary key, or else by SQLite's rowid, selected for the purpose.
        let is_table = relation.kind == sqlview_driver::RelationKind::Table;
        let read_only = self.connection.read(cx).read_only();
        // SQLite's rowid goes by three names; a table can use one or two of
        // them for columns of its own.
        let rowid_name = ["rowid", "_rowid_", "oid"].into_iter().find(|name| {
            !relation
                .columns
                .iter()
                .any(|column| column.name.eq_ignore_ascii_case(name))
        });
        let (sql, key) = match rowid_name {
            _ if !is_table || read_only => (format!("SELECT * FROM {name}"), Vec::new()),
            _ if !relation.primary_key.is_empty() => (
                format!("SELECT * FROM {name}"),
                relation.primary_key.clone(),
            ),
            Some(rowid) if self.dialect == Dialect::Sqlite => (
                format!("SELECT {rowid}, * FROM {name}"),
                vec![rowid.to_string()],
            ),
            _ => (format!("SELECT * FROM {name}"), Vec::new()),
        };
        let table_view = (!key.is_empty()).then(|| TableView {
            namespace: namespace.name.clone(),
            table: relation.name.clone(),
            key,
            sql: sql.clone(),
        });
        let no_key = is_table && table_view.is_none() && !read_only;
        self.show_table(sql, table_view, cx);
        if no_key {
            self.note = Some(format!(
                "Read-only: {} has no primary key to find its rows by.",
                relation.name
            ));
        } else if is_table && read_only {
            self.note = Some("Read-only: the connection was opened read-only.".into());
        }
    }

    /// Runs `sql`, which shows a table whole; `table_view` makes its grid editable.
    pub(super) fn show_table(
        &mut self,
        sql: String,
        table_view: Option<TableView>,
        cx: &mut Context<Self>,
    ) {
        self.start_run(sql, None, cx);
        if let RunState::Running(run) = &mut self.run {
            run.table_view = table_view.clone();
            self.shown_table = table_view;
        }
    }

    /// Opens the tab's session, and the connection itself (for its tables)
    /// if it's closed. A failure to connect ends the run waiting on it.
    pub(super) fn connect(&mut self, cx: &mut Context<Self>) {
        self.connection
            .update(cx, |connection, cx| connection.open(cx));
        let (config, password) = {
            let connection = self.connection.read(cx);
            (connection.config().clone(), connection.password_for_a_tab())
        };
        let (session, connected) = SessionHandle::connect(config, password.typed);
        self.session = Some(session);
        self.session_failed = false;
        cx.spawn(async move |this, cx| {
            let outcome = connected
                .recv_async()
                .await
                .unwrap_or_else(|_| Err(DriverError::new("The database session stopped.")));
            if let Err(error) = outcome {
                let _ = this.update(cx, |this, cx| {
                    this.session = None;
                    this.session_failed = true;
                    this.finish(Err(ExecutionError::Session(error)), cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Connects, then runs what was waiting for it.
    pub(super) fn connect_and_run(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.awaiting_connection.take() {
            self.connect(cx);
            self.start_run(pending.sql, pending.editor_start, cx);
        }
    }

    pub(super) fn start_run(
        &mut self,
        sql: String,
        editor_start: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        // Staged edits would be lost to a new run: they're committed or
        // discarded first.
        if self.has_staged_edits(cx) {
            self.note = Some("Commit (⌘S) or discard the staged changes first.".into());
            cx.notify();
            return;
        }
        // Whatever was waiting for confirmation is moot: something else runs.
        self.unconfirmed = None;
        self.shown_table = None;
        self.reviewing = false;
        self.awaiting_connection = None;
        if self.session.is_none() {
            let may_connect = {
                let connection = self.connection.read(cx);
                // Opening it, or already open, is the user's say-so.
                matches!(connection.state(), State::Open | State::Connecting)
                    || connection.opens_without_asking()
            };
            if !may_connect {
                self.awaiting_connection = Some(PendingRun { sql, editor_start });
                cx.notify();
                return;
            }
            self.connect(cx);
        }
        let Some(session) = &mut self.session else {
            return;
        };
        if let RunState::Running(run) = &self.run {
            session.cancel(run.id);
        }
        self.note = None;
        self.history = None;
        let execution = session.execute(sql.clone(), RUN_BYTE_CAP);
        let id = execution.id;
        let ends_a_transaction = sqlview_sql::ends_a_transaction(&sql, self.dialect);
        self.run = RunState::Running(Run {
            id,
            started: Instant::now(),
            ends_a_transaction,
            table_view: None,
            sql,
            editor_start,
            first_rows_after: None,
            rows_affected: 0,
            statements_done: 0,
            cut_off: false,
            schema_may_have_changed: false,
        });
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

    pub(super) fn cancel_query(&mut self, _: &CancelQuery, _: &mut Window, _: &mut Context<Self>) {
        if let (RunState::Running(run), Some(session)) = (&self.run, &self.session) {
            session.cancel(run.id);
        }
    }

    /// Applies one update from run `id`. Updates from older runs are ignored.
    pub(super) fn apply(&mut self, id: RequestId, update: ExecutionUpdate, cx: &mut Context<Self>) {
        let RunState::Running(run) = &mut self.run else {
            return;
        };
        if run.id != id {
            return;
        }
        match update {
            ExecutionUpdate::Event(ExecutionEvent::ResultStarted { columns, .. }) => {
                // A table shown whole can be edited, once its key columns are found.
                let edits = run
                    .table_view
                    .take()
                    .and_then(|view| editing::edits_for(view, &columns));
                self.update_results(cx, |table| {
                    table.start_result(ResultSet::new(columns));
                    table.set_edits(edits);
                });
            }
            ExecutionUpdate::Event(ExecutionEvent::Rows(batch)) => {
                run.first_rows_after
                    .get_or_insert_with(|| run.started.elapsed());
                self.results.update(cx, |table, cx| {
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
            ExecutionUpdate::Transaction(open) => self.in_transaction = open,
            ExecutionUpdate::Finished(outcome) => self.finish(outcome, cx),
        }
        cx.notify();
    }

    pub(super) fn finish(&mut self, outcome: Result<(), ExecutionError>, cx: &mut Context<Self>) {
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
    pub(super) fn record_in_history(
        &self,
        run: &Run,
        outcome: &RunOutcome,
        cx: &mut Context<Self>,
    ) {
        if run.editor_start.is_none() || sets_a_password(&run.sql, self.dialect) {
            return;
        }
        let mut recorded = sqlview_store::history::Run::now(run.sql.trim(), run.started.elapsed());
        match outcome {
            RunOutcome::Succeeded { .. } => {
                let returned = self.results.read(cx).delegate().result().row_count();
                let rows = if returned > 0 {
                    returned as u64
                } else {
                    run.rows_affected
                };
                recorded.rows = Some(rows);
            }
            RunOutcome::Failed { message, .. } => recorded.error = Some(message.clone()),
            RunOutcome::Cancelled => return,
        }
        let connection = self.connection.read(cx).saved().key();
        query_history::record(connection, recorded, cx);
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
    /// "line 3, column 14" for a byte offset in the run's SQL, counted in the editor.
    fn describe_location(&self, offset: usize) -> Option<String> {
        let (start_line, start_column) = self.editor_start?;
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
