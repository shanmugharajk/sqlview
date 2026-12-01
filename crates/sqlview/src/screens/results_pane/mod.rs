//! The results half of a tab: the tab's session, the run on it, and the
//! grid its rows land in.
//!
//! A query tab puts it under its editor; a table's tab is little more than
//! one. Either asks it to run SQL and it does the rest: holds the run back
//! until a destructive statement is confirmed or a closed connection may be
//! opened, connects, streams the rows into the grid, and says how it went.
//!
//! - `run`: from a request to a finished run in the history.
//! - `editing`: editing a table's rows in the grid and committing them.
//! - `row_panel`: one row as a form beside the grid, to read or edit whole.
//! - `render`: drawing the grid, or what stands in for it, and the status line.

mod editing;
mod render;
mod row_panel;
mod run;

use std::time::{Duration, Instant};

use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::*;
use sqlview_driver::Dialect;
use sqlview_sql::row_edits::Value;

use crate::database::connection::Connection;
use crate::database::session_worker::{RequestId, SessionHandle};
use crate::results::export;
use crate::results::results_table::ResultsTable;
use crate::results::table_query::{ShownTable, Sort};
use crate::screens::format::count_of;
use crate::shell::actions::{CopyRow, CopySelection};

/// A run stops loading rows once its results hold this much; the status line says so.
const RUN_BYTE_CAP: usize = 256 * 1024 * 1024;
/// A query beside the grid returns one small value.
const ASIDE_BYTE_CAP: usize = 64 * 1024;
/// Dense enough for data, roomy enough to read.
const GRID_ROW_HEIGHT: f32 = 24.;
const GRID_HEADER_HEIGHT: f32 = 28.;
/// How long the warning shows before ⌘↩ again confirms it.
const READ_BEFORE_CONFIRMING: Duration = Duration::from_millis(600);

pub struct ResultsPane {
    /// The saved connection the pane's session is opened on.
    connection: Entity<Connection>,
    dialect: Dialect,
    /// The tab's own session, opened on its first run.
    session: Option<SessionHandle>,
    /// Whether the session failed to connect, last time it tried.
    session_failed: bool,
    grid: Entity<TableState<ResultsTable>>,
    run: RunState,
    /// Whether the session has a transaction open, as of the last run.
    in_transaction: bool,
    /// A run held back until the user says to go on.
    held: Option<Held>,
    /// A word for the status line: how the last export or commit went.
    note: Option<String>,
    /// What shows in place of the results while it's open: the history.
    cover: Option<(AnyView, Subscription)>,
    /// The field a grid cell is being typed in, while one is.
    cell_input: Option<Subscription>,
    /// Whether the SQL of the staged edits shows in place of the rows.
    reviewing: bool,
    /// Whether a commit of grid edits is under way.
    committing: bool,
    /// The grid cell last right-clicked, which its menu acts on.
    menu_cell: Option<(usize, usize)>,
    /// One row as a form beside the grid, while it's open.
    row_panel: Option<row_panel::RowPanel>,
    /// A query running beside the grid (a row count), which the next run
    /// cancels rather than wait behind.
    aside: Option<RequestId>,
}

/// What the tab around the pane may want to act on.
pub enum PaneEvent {
    /// This many edits from the grid are in the database: time to read the
    /// table again.
    Committed { changes: usize },
    /// A column header was clicked for this order, or for none.
    SortRequested(Option<Sort>),
}

impl EventEmitter<PaneEvent> for ResultsPane {}

/// SQL to run, and where it comes from.
pub struct Request {
    pub sql: String,
    pub origin: Origin,
}

/// Where a run's SQL comes from.
#[derive(Clone)]
pub enum Origin {
    /// The user's own SQL, starting at this 1-based line and column of the
    /// editor. It's checked for statements that destroy data, errors are
    /// placed in the editor, and it goes in the history.
    Editor { line: usize, column: usize },
    /// SQL sqlview wrote to show a table. With a key, its grid can be edited.
    Table(ShownTable),
    /// SQL a button stands for: `COMMIT`, `ROLLBACK`.
    Command,
}

/// A run waiting for the user.
enum Held {
    /// It would destroy data: Run anyway, or ⌘↩ again.
    Unconfirmed {
        request: Request,
        dangers: Vec<String>,
        shown_at: Instant,
    },
    /// Its connection is closed, and opening it is the user's call.
    AwaitingConnection(Request),
}

impl Held {
    fn sql(&self) -> &str {
        match self {
            Held::Unconfirmed { request, .. } | Held::AwaitingConnection(request) => &request.sql,
        }
    }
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
    origin: Origin,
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

impl ResultsPane {
    /// A pane on `connection`, which it doesn't open.
    pub fn new(
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dialect = connection.read(cx).config().dialect();
        let grid = cx.new(|cx| {
            TableState::new(ResultsTable::default(), window, cx)
                .cell_selectable(true)
                .row_selectable(true)
                // An empty strip of click targets reads as a layout bug.
                .row_header(false)
        });
        cx.subscribe_in(&grid, window, Self::on_grid_event).detach();
        cx.observe_in(&grid, window, Self::follow_sorting).detach();
        Self {
            connection,
            dialect,
            session: None,
            session_failed: false,
            grid,
            run: RunState::Idle,
            in_transaction: false,
            held: None,
            note: None,
            cover: None,
            cell_input: None,
            reviewing: false,
            committing: false,
            menu_cell: None,
            row_panel: None,
            aside: None,
        }
    }

    /// A click on a column's sort arrow either leaves a request with the
    /// grid, for the tab to answer with a new query, or reorders the rows
    /// the grid holds, and then the row panel's row is another row.
    fn follow_sorting(
        &mut self,
        grid: Entity<TableState<ResultsTable>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (request, reordered) = grid.update(cx, |grid, _| {
            let table = grid.delegate_mut();
            (table.take_sort_request(), table.take_reordered())
        });
        if let Some(sort) = request {
            cx.emit(PaneEvent::SortRequested(sort));
        }
        if reordered {
            self.refresh_row_panel(window, cx);
        }
    }

    fn on_grid_event(
        &mut self,
        _: &Entity<TableState<ResultsTable>>,
        event: &TableEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // Double-click a cell of an editable grid to type in it.
            TableEvent::DoubleClickedCell(row, column) => {
                self.begin_cell_edit(*row, *column, window, cx)
            }
            TableEvent::RightClickedCell(row, column) => self.menu_cell = Some((*row, *column)),
            // An open row panel follows the selection.
            TableEvent::SelectCell(row, _) | TableEvent::SelectRow(row)
                if self.panel_row().is_some_and(|shown| shown != *row) =>
            {
                self.show_row(*row, window, cx)
            }
            _ => {}
        }
    }

    pub fn connection(&self) -> &Entity<Connection> {
        &self.connection
    }

    /// Moves the pane to another connection. Its session closes, and what it
    /// showed is cleared: those were the other database's rows.
    pub fn set_connection(&mut self, connection: Entity<Connection>, cx: &mut Context<Self>) {
        self.cancel();
        self.dialect = connection.read(cx).config().dialect();
        self.connection = connection;
        self.session = None;
        self.aside = None;
        self.session_failed = false;
        self.in_transaction = false;
        self.run = RunState::Idle;
        self.held = None;
        self.note = None;
        self.reviewing = false;
        self.row_panel = None;
        self.update_results(cx, |table| table.clear());
        cx.notify();
    }

    /// Closes the session, as when the connection is disconnected. What the
    /// grid shows stays; the next run connects again.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.cancel();
        self.session = None;
        self.aside = None;
        self.session_failed = false;
        self.in_transaction = false;
        cx.notify();
    }

    pub fn is_running(&self) -> bool {
        matches!(self.run, RunState::Running(_))
    }

    /// Whether the last run finished without an error.
    pub fn succeeded(&self) -> bool {
        matches!(
            self.run,
            RunState::Finished(_, RunOutcome::Succeeded { .. })
        )
    }

    pub fn in_transaction(&self) -> bool {
        self.in_transaction
    }

    /// Whether the session couldn't connect, last time it tried.
    pub fn session_failed(&self) -> bool {
        self.session_failed
    }

    /// How many rows the grid's result holds.
    pub fn row_count(&self, cx: &App) -> usize {
        self.grid.read(cx).delegate().result().row_count()
    }

    /// The values the last row showing holds in the columns named `names`:
    /// the key the next page of a table starts after.
    pub fn last_row_values(&self, names: &[String], cx: &App) -> Option<Vec<Value>> {
        let table = self.grid.read(cx).delegate();
        let last = table.result().row_count().checked_sub(1)?;
        table.row_values(last, names)
    }

    /// Shows `note` in the status line until the next run.
    pub fn show_note(&mut self, note: String, cx: &mut Context<Self>) {
        self.note = Some(note);
        cx.notify();
    }

    /// Shows `view` in place of the results until a run starts or
    /// `remove_cover` is called. `subscription` lives as long as it shows.
    pub fn set_cover(&mut self, view: AnyView, subscription: Subscription, cx: &mut Context<Self>) {
        self.cover = Some((view, subscription));
        cx.notify();
    }

    pub fn remove_cover(&mut self, cx: &mut Context<Self>) {
        self.cover = None;
        cx.notify();
    }

    pub fn has_cover(&self) -> bool {
        self.cover.is_some()
    }

    /// Lets column headers ask for an order (`PaneEvent::SortRequested`),
    /// and shows `sort` as the one in force.
    pub fn show_sort(&mut self, sort: Option<Sort>, cx: &mut Context<Self>) {
        self.grid
            .update(cx, |grid, _| grid.delegate_mut().sort_by_owner(sort));
    }

    pub fn focus_grid(&self, window: &mut Window, cx: &mut App) {
        let grid = self.grid.focus_handle(cx);
        window.focus(&grid, cx);
    }

    /// Asks where to save the shown result, then writes it there in the
    /// background, so even a million rows never hold up the window.
    fn export_result(&mut self, format: export::Format, cx: &mut Context<Self>) {
        let snapshot = self.grid.read(cx).delegate().result().snapshot();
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
            let _ = this.update(cx, |this, cx| this.show_note(note, cx));
        })
        .detach();
    }

    fn copy_selection(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        let table = self.grid.read(cx);
        if let Some(text) = table.delegate().copy_selection(table.selection()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn copy_row(&mut self, _: &CopyRow, _: &mut Window, cx: &mut Context<Self>) {
        let copied = self.grid.update(cx, |table, _| {
            let selection = table.selection();
            table.delegate_mut().take_row_to_copy(selection)
        });
        if let Some(text) = copied {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Changes which results the grid holds or shows, then refreshes it.
    /// The selection is cleared, since it pointed into the old rows.
    fn update_results(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ResultsTable)) {
        self.grid.update(cx, |table, cx| {
            change(table.delegate_mut());
            table.clear_selection(cx);
            table.refresh(cx);
            cx.notify();
        });
    }
}
