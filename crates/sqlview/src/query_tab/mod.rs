//! A query tab: a SQL file attached to a saved connection, with its results.
//!
//! The tab never connects on its own. Its session opens on its first run:
//! straight away for SQLite or a connection already open, after asking for a
//! closed Postgres connection.

mod editing;

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::input::{EditorState, InputEvent, InputHighlighter};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Editor;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{FocusableExt, Icon, IconName, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{Dialect, DriverError, ExecutionError, ExecutionEvent, StatementKind};
use sqlview_sql::{TokenKind, dangers, statement_at, tokenize};

use crate::actions::{CancelQuery, CopyRow, CopySelection, FormatSql, RunQuery, ShowHistory};
use crate::assets::icon;
use crate::connection::{Connection, State};
use crate::export;
use crate::format::{count_of, format_duration, line_and_column};
use crate::history_panel::{HistoryPanel, Picked};
use crate::query_history;
use crate::result_set::ResultSet;
use crate::results_table::ResultsTable;
use crate::session_worker::{ExecutionUpdate, RequestId, SessionHandle};
use crate::sql_completion::SqlCompletionProvider;
use crate::sql_highlighter::SqlHighlighter;

/// A run stops loading rows once its results hold this much; the status line says so.
const RUN_BYTE_CAP: usize = 256 * 1024 * 1024;
const TOOLBAR_HEIGHT: Pixels = px(40.);
/// Dense enough for data, roomy enough to read.
const GRID_ROW_HEIGHT: f32 = 24.;
const GRID_HEADER_HEIGHT: f32 = 28.;

/// The editor's text changed: the tab has something to save.
pub struct Edited;

impl EventEmitter<Edited> for QueryTab {}

pub struct QueryTab {
    /// The saved connection the tab runs on.
    connection: Entity<Connection>,
    dialect: Dialect,
    /// The tab's own session, opened on its first run.
    session: Option<SessionHandle>,
    editor: Entity<EditorState>,
    /// Suggests from the connection's schema; shared with the editor.
    completion: Rc<SqlCompletionProvider>,
    results: Entity<TableState<ResultsTable>>,
    run: RunState,
    /// Whether the session has a transaction open, as of the last run.
    in_transaction: bool,
    /// A run held back until it's confirmed, because it would destroy data.
    unconfirmed: Option<UnconfirmedRun>,
    /// A run held back until the user agrees to connect.
    awaiting_connection: Option<PendingRun>,
    /// A word for the status line: how the last export went, or why a save
    /// didn't happen.
    note: Option<String>,
    /// The history panel, while it's open in place of the results.
    history: Option<(Entity<HistoryPanel>, Subscription)>,
    /// The field a grid cell is being typed in, while one is.
    cell_input: Option<Subscription>,
    /// Whether the SQL of the staged edits shows in place of the rows.
    reviewing: bool,
    /// Whether a commit of grid edits is under way.
    committing: bool,
    /// The table the grid shows whole, to show again after a commit.
    shown_table: Option<TableView>,
    /// The grid cell last right-clicked, which its menu acts on.
    menu_cell: Option<(usize, usize)>,
    /// The connection's state as the toolbar last drew it.
    shown_state: State,
    /// Whether this tab's own session failed to connect, last time it tried.
    session_failed: bool,
}

/// SQL waiting to run, and where it starts in the editor.
struct PendingRun {
    sql: String,
    editor_start: Option<(usize, usize)>,
}

enum RunState {
    Idle,
    Running(Run),
    Finished(Run, RunOutcome),
}

/// One run of some SQL, and what we've learned about it so far.
struct Run {
    id: RequestId,
    started: Instant,
    /// The SQL as submitted, to place errors even if the editor changed since.
    sql: String,
    /// The 1-based line and column where `sql` starts in the editor; `None`
    /// for SQL we generated, like opening a table.
    editor_start: Option<(usize, usize)>,
    first_rows_after: Option<Duration>,
    rows_affected: u64,
    statements_done: usize,
    cut_off: bool,
    /// Whether a statement may have changed tables or views, so the sidebar should reload.
    schema_may_have_changed: bool,
    /// Whether the SQL ends a transaction or rolls one back: only then can a
    /// transaction statement change the schema (by undoing DDL). A `BEGIN`
    /// or `SAVEPOINT` never does, and reloading a big schema isn't free.
    ends_a_transaction: bool,
    /// For a table opened from the sidebar, the table and its key, so its
    /// grid can be edited once the rows arrive.
    table_view: Option<TableView>,
}

/// A table shown whole in the grid, and the columns that find its rows.
#[derive(Clone)]
pub(crate) struct TableView {
    namespace: String,
    table: String,
    key: Vec<String>,
    /// The query that shows it, to show it again after a commit.
    sql: String,
}

enum RunOutcome {
    Succeeded {
        elapsed: Duration,
    },
    Failed {
        message: String,
        location: Option<String>,
    },
    Cancelled,
}

impl QueryTab {
    /// A tab on `connection`, which it doesn't open.
    pub fn new(
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dialect = connection.read(cx).config().dialect();
        // Completion follows the connection's schema as it loads and reloads.
        // Nothing on screen changes with it, so the tab doesn't redraw: the
        // frame that shows a connection's tables stays cheap.
        cx.observe(&connection, |this, connection, cx| {
            let connection = connection.read(cx);
            if let Some(schema) = connection.completion_schema() {
                this.completion.set_schema(schema.clone());
            }
            // The toolbar's dot shows the connection's state: redraw when that
            // changes, not when a schema arrives.
            if *connection.state() != this.shown_state {
                this.shown_state = connection.state().clone();
                cx.notify();
            }
        })
        .detach();

        let completion = SqlCompletionProvider::new(dialect);
        let editor_completion = completion.clone();
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("sql")
                .placeholder("Write SQL here. ⌘↩ runs the statement under the cursor.");
            editor.set_highlighter_factory(
                Rc::new(move |_| {
                    Some(Box::new(SqlHighlighter::new(dialect)) as Box<dyn InputHighlighter>)
                }),
                cx,
            );
            editor.lsp_mut().completion_provider = Some(editor_completion);
            editor
                .lsp_mut()
                .set_completion_highlighter(Rc::new(crate::sql_completion::matched_ranges));
            editor
        });
        cx.subscribe(&editor, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.emit(Edited);
            }
        })
        .detach();
        // The cursor waits in the editor, ready to type.
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        let results = cx.new(|cx| {
            TableState::new(ResultsTable::default(), window, cx)
                .cell_selectable(true)
                .row_selectable(true)
                // An empty strip of click targets reads as a layout bug.
                .row_header(false)
        });

        if let Some(schema) = connection.read(cx).completion_schema() {
            completion.set_schema(schema.clone());
        }
        // Double-click a cell of an editable grid to type in it.
        cx.subscribe_in(
            &results,
            window,
            |this, _, event: &TableEvent, window, cx| match event {
                TableEvent::DoubleClickedCell(row, column) => {
                    this.begin_cell_edit(*row, *column, window, cx)
                }
                TableEvent::RightClickedCell(row, column) => this.menu_cell = Some((*row, *column)),
                _ => {}
            },
        )
        .detach();
        let shown_state = connection.read(cx).state().clone();
        Self {
            connection,
            dialect,
            session: None,
            editor,
            completion,
            results,
            run: RunState::Idle,
            in_transaction: false,
            unconfirmed: None,
            awaiting_connection: None,
            note: None,
            history: None,
            cell_input: None,
            reviewing: false,
            committing: false,
            shown_table: None,
            menu_cell: None,
            shown_state,
            session_failed: false,
        }
    }

    pub fn connection(&self) -> &Entity<Connection> {
        &self.connection
    }

    /// The editor's text.
    pub fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    /// The cursor, as a byte offset into the text.
    pub fn cursor(&self, cx: &App) -> usize {
        self.editor.read(cx).cursor()
    }

    /// Puts back text and a cursor saved in an earlier session.
    pub fn restore_text(
        &mut self,
        text: &str,
        cursor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            editor.set_value(text.to_string(), window, cx);
            let cursor = text.floor_char_boundary(cursor.min(text.len()));
            editor.set_selected_range(cursor..cursor, cx);
        });
    }

    /// Shows `note` in the status line until the next run.
    pub fn show_note(&mut self, note: String, cx: &mut Context<Self>) {
        self.note = Some(note);
        cx.notify();
    }

    pub fn focus_editor(&self, window: &mut Window, cx: &mut App) {
        self.editor
            .update(cx, |editor, cx| editor.focus(window, cx));
    }

    /// ⌘↩: runs the selection, or the statement under the cursor.
    fn run_query(&mut self, _: &RunQuery, _: &mut Window, cx: &mut Context<Self>) {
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

    /// Asks where to save the shown result, then writes it there in the
    /// background, so even a million rows never hold up the window.
    fn export_result(&mut self, format: export::Format, cx: &mut Context<Self>) {
        let snapshot = self.results.read(cx).delegate().result().snapshot();
        let folder = std::env::var_os("HOME")
            .map(|home| std::path::PathBuf::from(home).join("Downloads"))
            .unwrap_or_default();
        let name = format!("result.{}", format.extension());
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let written = cx
                .background_spawn(async move {
                    export::export(&snapshot, format, &path).map(|rows| (rows, path))
                })
                .await;
            let note = match written {
                Ok((rows, path)) => format!(
                    "Exported {} to {}",
                    count_of(rows, "row"),
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
                Err(error) => format!("Couldn't export: {error}"),
            };
            let _ = this.update(cx, |this, cx| {
                this.note = Some(note);
                cx.notify();
            });
        })
        .detach();
    }

    /// What the statements in `sql` would destroy, one line each.
    fn dangers_in(&self, sql: &str) -> Vec<String> {
        dangers(sql, self.dialect)
    }

    /// Runs what was held back for confirmation.
    fn confirm_run(&mut self, cx: &mut Context<Self>) {
        if let Some(unconfirmed) = self.unconfirmed.take() {
            self.start_run(unconfirmed.sql, Some(unconfirmed.start), cx);
        }
    }

    /// The SQL to run, and the line and column it starts at in the editor.
    fn sql_to_run(&self, cx: &App) -> Option<(String, (usize, usize))> {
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
    fn show_table(&mut self, sql: String, table_view: Option<TableView>, cx: &mut Context<Self>) {
        self.start_run(sql, None, cx);
        if let RunState::Running(run) = &mut self.run {
            run.table_view = table_view.clone();
            self.shown_table = table_view;
        }
    }

    /// Opens the tab's session, and the connection itself (for its tables)
    /// if it's closed. A failure to connect ends the run waiting on it.
    fn connect(&mut self, cx: &mut Context<Self>) {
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
    fn connect_and_run(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.awaiting_connection.take() {
            self.connect(cx);
            self.start_run(pending.sql, pending.editor_start, cx);
        }
    }

    fn start_run(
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

    /// ⇧⌥F: formats the selection, or the whole script. Undo brings it back.
    fn format_sql(&mut self, _: &FormatSql, window: &mut Window, cx: &mut Context<Self>) {
        let dialect = self.dialect;
        self.editor.update(cx, |editor, cx| {
            let selection = editor.selected_range();
            if selection.is_empty() {
                let formatted = sqlview_sql::format::format(&editor.value(), dialect);
                editor.replace_all(formatted, window, cx);
            } else {
                let selected = editor.value()[selection].to_string();
                editor.replace(sqlview_sql::format::format(&selected, dialect), window, cx);
            }
        });
    }

    fn cancel_query(&mut self, _: &CancelQuery, _: &mut Window, _: &mut Context<Self>) {
        if let (RunState::Running(run), Some(session)) = (&self.run, &self.session) {
            session.cancel(run.id);
        }
    }

    fn copy_selection(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        let table = self.results.read(cx);
        if let Some(text) = table.delegate().copy_selection(table.selection()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn copy_row(&mut self, _: &CopyRow, _: &mut Window, cx: &mut Context<Self>) {
        let copied = self.results.update(cx, |table, _| {
            let selection = table.selection();
            table.delegate_mut().take_row_to_copy(selection)
        });
        if let Some(text) = copied {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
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

    /// ⌘Y: opens the history in place of the results, or closes it.
    fn toggle_history(&mut self, _: &ShowHistory, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.take().is_some() {
            self.focus_editor(window, cx);
        } else {
            let connection = self.connection.read(cx).saved().key();
            let panel = cx.new(|cx| HistoryPanel::new(connection, window, cx));
            let subscription =
                cx.subscribe_in(&panel, window, |this, _, Picked(sql), window, cx| {
                    this.put_in_editor(sql, window, cx);
                });
            self.history = Some((panel, subscription));
        }
        cx.notify();
    }

    /// Adds `sql` at the end of the editor, as its own paragraph, with the
    /// cursor on it ready for ⌘↩; closes the history.
    fn put_in_editor(&mut self, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().to_string();
            let separator = match text.trim_end_matches([' ', '\t']) {
                "" => "",
                kept if kept.ends_with("\n\n") => "",
                kept if kept.ends_with('\n') => "\n",
                _ => "\n\n",
            };
            let end = text.len();
            editor.set_selected_range(end..end, cx);
            editor.insert(format!("{separator}{sql}"), window, cx);
            editor.focus(window, cx);
        });
        cx.emit(Edited);
        self.history = None;
        cx.notify();
    }

    /// Changes which results the grid holds or shows, then refreshes it.
    /// The selection is cleared, since it pointed into the old rows.
    fn update_results(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ResultsTable)) {
        self.results.update(cx, |table, cx| {
            change(table.delegate_mut());
            table.clear_selection(cx);
            table.refresh(cx);
            cx.notify();
        });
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

impl Render for QueryTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("QueryTab")
            .on_action(cx.listener(Self::run_query))
            .on_action(cx.listener(Self::cancel_query))
            .on_action(cx.listener(Self::format_sql))
            .on_action(cx.listener(Self::toggle_history))
            .on_action(cx.listener(Self::commit_edits))
            .on_action(cx.listener(Self::discard_edits))
            .on_action(cx.listener(Self::add_row))
            .on_action(cx.listener(Self::delete_row))
            .on_action(cx.listener(Self::set_null))
            .on_action(cx.listener(Self::cancel_cell_edit))
            .on_action(cx.listener(Self::copy_selection))
            .on_action(cx.listener(Self::copy_row))
            .size_full()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_toolbar(cx))
                    .child(
                        div().flex_1().min_h_0().child(
                            v_resizable("editor-and-results")
                                .child(
                                    resizable_panel()
                                        .size(px(260.))
                                        .size_range(px(80.)..px(2000.))
                                        .child(
                                            // Full-bleed: no field styling of its own.
                                            Editor::new(&self.editor)
                                                .h_full()
                                                .bordered(false)
                                                .appearance(false),
                                        ),
                                )
                                .child(resizable_panel().child(self.render_results_area(cx))),
                        ),
                    )
                    .child(self.render_status(cx)),
            )
    }
}

impl QueryTab {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let running = matches!(self.run, RunState::Running(_));
        let run_or_stop = if running {
            Button::new("stop")
                .icon(Icon::default().path(icon::STOP).text_color(theme.danger))
                .label("Stop")
                .outline()
                .small()
                .tooltip_with_action("Stop", &CancelQuery, Some("QueryTab"))
                .on_click(
                    cx.listener(|this, _, window, cx| this.cancel_query(&CancelQuery, window, cx)),
                )
        } else {
            // The app's main action looks like one: a labelled button.
            Button::new("run")
                .icon(Icon::default().path(icon::PLAY).text_color(theme.success))
                .label("Run")
                .outline()
                .small()
                .tooltip_with_action("Run", &RunQuery, Some("QueryTab"))
                .on_click(cx.listener(|this, _, window, cx| this.run_query(&RunQuery, window, cx)))
        };
        div()
            .h(TOOLBAR_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .border_b_1()
            .border_color(theme.border)
            .child(run_or_stop)
            .child(
                Button::new("format")
                    .icon(
                        Icon::default()
                            .path(icon::FORMAT)
                            .text_color(theme.muted_foreground),
                    )
                    .ghost()
                    .small()
                    .tooltip_with_action("Format", &FormatSql, Some("QueryTab"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.format_sql(&FormatSql, window, cx)),
                    ),
            )
            .child(
                Button::new("history")
                    .icon(
                        Icon::default()
                            .path(icon::HISTORY)
                            .text_color(theme.muted_foreground),
                    )
                    .ghost()
                    .small()
                    .selected(self.history.is_some())
                    .tooltip_with_action("History", &ShowHistory, Some("QueryTab"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_history(&ShowHistory, window, cx)
                    })),
            )
            .child(div().flex_1())
            .children(self.in_transaction.then(|| render_transaction_badge(cx)))
            .child(self.render_connection_badge(cx))
    }

    /// "Postgres · shop on localhost", and a read-only tag when it is.
    fn render_connection_badge(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (description, read_only) = {
            let connection = self.connection.read(cx);
            (connection.description(), connection.read_only())
        };
        let theme = cx.theme();
        // A pill: a dot that says how the connection is, the same as the
        // sidebar's (green open, amber read-only or connecting, red failed,
        // grey closed), then its name.
        let dot = match (self.connection.read(cx).state(), read_only) {
            // This tab couldn't open its own session, whatever the connection says.
            _ if self.session_failed => theme.danger,
            (State::Open, false) => theme.success,
            (State::Open, true) | (State::Connecting, _) => theme.warning,
            (State::Failed(_), _) => theme.danger,
            (State::Closed, _) => theme.muted_foreground.opacity(0.4),
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(22.))
            .px(px(8.))
            .rounded(theme.radius)
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().size(px(6.)).rounded_full().bg(dot))
            .child(description)
            .when(read_only, |badge| {
                badge.child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme.warning.opacity(0.15))
                        .text_color(theme.warning)
                        .child("read-only"),
                )
            })
    }

    /// The grid when there are columns to show; otherwise a message that says what happened.
    fn render_results_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let table = self.results.read(cx).delegate();
        let has_columns = !table.result().columns.is_empty();
        let area = div().flex_1().min_h_0().flex().flex_col();
        if let Some(unconfirmed) = &self.unconfirmed {
            return area.child(self.render_confirmation(unconfirmed, cx));
        }
        if self.awaiting_connection.is_some() {
            return area.child(self.render_connect_prompt(cx));
        }
        if let Some((panel, _)) = &self.history {
            return area.child(panel.clone());
        }
        if has_columns {
            let several_results = table.result_count() > 1;
            let switcher =
                several_results.then(|| self.render_result_switcher(cx).into_any_element());
            let edits_bar = self.render_edits_bar(cx).map(IntoElement::into_any_element);
            let area = area.children(switcher).children(edits_bar);
            if self.reviewing {
                return area.child(self.render_review(cx).into_any_element());
            }
            return area.child(
                div().flex_1().min_h_0().child(
                    // The selected cell shows where focus is; a ring around
                    // the whole grid only reads as a stray line.
                    DataTable::new(&self.results)
                        .focus_ring(false)
                        .bordered(false)
                        .with_size(px(GRID_ROW_HEIGHT))
                        .header_row_height(px(GRID_HEADER_HEIGHT)),
                ),
            );
        }
        let theme = cx.theme();
        let hint = "Run a query, or pick a table on the left, to see rows here.";
        let (message, detail, color) = match &self.run {
            RunState::Idle => (hint.to_string(), None, theme.muted_foreground),
            RunState::Running(_) => ("Running…".to_string(), None, theme.muted_foreground),
            // How long it took is in the status line; here, only what changed.
            RunState::Finished(run, RunOutcome::Succeeded { .. }) if run.rows_affected > 0 => (
                format!("{} changed", count_of(run.rows_affected as usize, "row")),
                None,
                theme.muted_foreground,
            ),
            // Something ran (a CREATE, a DELETE that matched nothing): say so,
            // so it doesn't look as if nothing happened.
            RunState::Finished(_, RunOutcome::Succeeded { .. }) => (
                "Done · nothing returned".to_string(),
                None,
                theme.muted_foreground,
            ),
            RunState::Finished(_, RunOutcome::Cancelled) => {
                ("Cancelled".to_string(), None, theme.muted_foreground)
            }
            RunState::Finished(_, RunOutcome::Failed { message, location }) => {
                (message.clone(), location.clone(), theme.danger)
            }
        };
        // An error reads as a message to act on: at the top, with where it happened.
        if let RunState::Finished(_, RunOutcome::Failed { .. }) = &self.run {
            return area.child(
                div().p(px(16.)).child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .p(px(12.))
                        .rounded(theme.radius)
                        .bg(theme.danger.opacity(0.08))
                        .border_1()
                        .border_color(theme.danger.opacity(0.25))
                        .child(
                            // Centred on the title's first line.
                            Icon::new(IconName::CircleX)
                                .small()
                                .text_color(theme.danger)
                                .flex_none()
                                .mt(px(3.)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.danger)
                                        .child(message),
                                )
                                .children(detail.map(|detail| {
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(detail)
                                })),
                        ),
                ),
            );
        }
        area.child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .px(px(24.))
                .child(div().text_sm().text_color(color).child(message))
                .children(detail.map(|detail| {
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(detail)
                })),
        )
    }

    /// Asks before connecting a closed Postgres connection to run something.
    fn render_connect_prompt(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.connection.read(cx).name();
        let theme = cx.theme();
        div().p(px(16.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .p(px(14.))
                .rounded(theme.radius)
                .bg(theme.muted)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .child(format!("Not connected to {name}. Connect and run?")),
                )
                .child(
                    Button::new("connect-and-run")
                        .label("Connect")
                        .primary()
                        .small()
                        .tooltip_with_action("Connect and run", &RunQuery, Some("QueryTab"))
                        .on_click(cx.listener(|this, _, _, cx| this.connect_and_run(cx))),
                )
                .child(
                    Button::new("cancel-connect")
                        .label("Cancel")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.awaiting_connection = None;
                            cx.notify();
                        })),
                ),
        )
    }

    /// Asks before running SQL that would destroy data: what it would
    /// destroy, and Run or Cancel. ⌘↩ again runs it too.
    fn render_confirmation(
        &self,
        unconfirmed: &UnconfirmedRun,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        div().p(px(16.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(14.))
                .rounded(theme.radius)
                .bg(theme.warning.opacity(0.08))
                .border_1()
                .border_color(theme.warning.opacity(0.3))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.warning)
                        .child("This destroys data. Run it?"),
                )
                .children(
                    unconfirmed
                        .dangers
                        .iter()
                        .map(|danger| div().text_sm().child(format!("It {danger}."))),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            Button::new("confirm-run")
                                .label("Run anyway")
                                .danger()
                                .small()
                                .tooltip_with_action("Run", &RunQuery, Some("QueryTab"))
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_run(cx))),
                        )
                        .child(
                            Button::new("cancel-run")
                                .label("Cancel")
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.unconfirmed = None;
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    /// One small tab per result set, when a script returned several.
    fn render_result_switcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let table = self.results.read(cx).delegate();
        let active = table.active_index();
        let row_counts = table.row_counts();
        div()
            .flex()
            .flex_none()
            .gap(px(4.))
            .px(px(8.))
            .py(px(6.))
            .border_b_1()
            .border_color(cx.theme().border)
            .children(row_counts.into_iter().enumerate().map(|(index, rows)| {
                Button::new(("result", index))
                    .label(format!("Result {} · {}", index + 1, count_of(rows, "row")))
                    .xsmall()
                    .ghost()
                    // Only the result shown reads at full strength.
                    .when(index != active, |button| {
                        button.text_color(cx.theme().muted_foreground)
                    })
                    .selected(index == active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_results(cx, |table| table.show(index));
                    }))
            }))
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_muted = cx.theme().muted_foreground;
        let theme = cx.theme();
        let rows = self.results.read(cx).delegate().result().row_count();
        let (text, color) = match &self.run {
            RunState::Idle => (String::new(), theme.muted_foreground),
            RunState::Running(run) => (
                format!("Running… {} so far", count_of(rows, "row"))
                    + &run
                        .first_rows_after
                        .map(|after| format!(" · first rows in {}", format_duration(after)))
                        .unwrap_or_default(),
                theme.muted_foreground,
            ),
            RunState::Finished(run, RunOutcome::Succeeded { .. }) => {
                (describe_success(run, rows), theme.muted_foreground)
            }
            RunState::Finished(_, RunOutcome::Cancelled) => {
                ("Cancelled".to_string(), theme.muted_foreground)
            }
            RunState::Finished(_, RunOutcome::Failed { location, .. }) => {
                // The results area shows the message; here, just that it failed and where.
                let text = match location {
                    Some(location) => format!("Failed · {location}"),
                    None => "Failed".to_string(),
                };
                (text, theme.danger)
            }
        };
        div()
            .h(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(12.))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.status_bar)
            .text_xs()
            .text_color(color)
            .child(div().flex_1().truncate().child(text))
            .children(self.note.clone().map(|note| {
                div()
                    .flex_none()
                    .mr(px(12.))
                    .text_color(theme_muted)
                    .child(note)
            }))
            .children(self.render_export_buttons(cx))
            .children(self.render_timings(cx))
    }

    /// Export buttons, once there's a result with columns to export.
    fn render_export_buttons(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let has_result = !self.results.read(cx).delegate().result().columns.is_empty();
        if !has_result || matches!(self.run, RunState::Running(_)) {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let button = |id: &'static str, label: &'static str, format: export::Format| {
            Button::new(id)
                .label(label)
                .ghost()
                .xsmall()
                .text_color(muted)
                .on_click(cx.listener(move |this, _, _, cx| this.export_result(format, cx)))
        };
        Some(
            div()
                .flex()
                .flex_none()
                .mr(px(14.))
                .gap(px(10.))
                .child(button("export-csv", "Export CSV", export::Format::Csv))
                .child(button("export-json", "Export JSON", export::Format::Json)),
        )
    }

    /// How fast the run was, on the right: the numbers readable, their labels quiet.
    fn render_timings(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let RunState::Finished(run, RunOutcome::Succeeded { elapsed }) = &self.run else {
            return None;
        };
        let theme = cx.theme();
        let timing = |label: &'static str, duration: Duration| {
            div()
                .flex()
                .gap(px(4.))
                .child(div().text_color(theme.muted_foreground).child(label))
                .child(
                    div()
                        .text_color(theme.foreground)
                        .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
                        .child(format_duration(duration)),
                )
        };
        Some(
            div()
                .flex()
                .flex_none()
                .gap(px(14.))
                .children(
                    run.first_rows_after
                        .map(|after| timing("first rows", after)),
                )
                .child(timing("done", *elapsed)),
        )
    }
}

/// SQL held back until it's confirmed, and what it would destroy.
struct UnconfirmedRun {
    sql: String,
    /// Where `sql` starts in the editor, as `start_run` takes it.
    start: (usize, usize),
    dangers: Vec<String>,
    shown_at: Instant,
}

/// How long the warning shows before ⌘↩ again confirms it.
const READ_BEFORE_CONFIRMING: Duration = Duration::from_millis(600);

/// An open transaction, in amber: changes aren't visible to anyone else, and
/// locks may be held, until it's committed or rolled back.
fn render_transaction_badge(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .id("transaction-open")
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .rounded(theme.radius)
        .bg(theme.warning.opacity(0.12))
        .text_xs()
        .text_color(theme.warning)
        .child(div().size(px(6.)).rounded_full().bg(theme.warning))
        .child("Transaction open")
        .tooltip(|window, cx| {
            gpui_kit::component::tooltip::Tooltip::new("COMMIT or ROLLBACK to finish it")
                .build(window, cx)
        })
}

/// What a finished run produced: "60 rows · 2 statements".
fn describe_success(run: &Run, rows: usize) -> String {
    let mut parts = vec![count_of(rows, "row")];
    if run.rows_affected > 0 {
        parts.push(format!(
            "{} changed",
            count_of(run.rows_affected as usize, "row")
        ));
    }
    if run.statements_done > 1 {
        parts.push(count_of(run.statements_done, "statement"));
    }
    if run.cut_off {
        parts.push("stopped at the result size limit".to_string());
    }
    parts.join(" · ")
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
