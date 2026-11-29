//! A query tab: a SQL file attached to a saved connection, with its results.
//!
//! The tab never connects on its own. Its session opens on its first run:
//! straight away for SQLite or a connection already open, after asking for a
//! closed Postgres connection.
//!
//! - `run`: running SQL, from ⌘↩ to the finished run in the history.
//! - `editing`: editing a table's rows in the grid and committing them.
//! - `render`: drawing the tab.
//!
//! This file holds the tab's state, how it's built, and its smaller commands:
//! formatting, copying, exporting and the history panel.

mod editing;
mod render;
mod run;

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::input::{EditorState, InputEvent, InputHighlighter};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::*;
use sqlview_driver::Dialect;

use crate::database::connection::{Connection, State};
use crate::database::session_worker::{RequestId, SessionHandle};
use crate::editor::sql_completion::SqlCompletionProvider;
use crate::editor::sql_highlighter::SqlHighlighter;
use crate::results::export;
use crate::results::results_table::ResultsTable;
use crate::screens::format::count_of;
use crate::screens::history_panel::{HistoryPanel, Picked};
use crate::shell::actions::{CopyRow, CopySelection, FormatSql, ShowHistory};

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
                .set_completion_highlighter(Rc::new(crate::editor::sql_completion::matched_ranges));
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
