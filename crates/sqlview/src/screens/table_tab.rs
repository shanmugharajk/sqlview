//! A table's tab: its rows a page at a time, narrowed by a filter, ordered
//! by a click on a column, and edited in place when the table has a key.
//! It says how many rows there are when that's free to know (they fit one
//! page) or when asked: counting a large table is the database's work.
//!
//! The tab writes the query for the page it shows
//! ([`crate::results::table_query`]); its [`ResultsPane`] runs it and holds
//! the grid and its edits.

use gpui_kit::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{Dialect, Relation, RelationKind};

use crate::database::connection::Connection;
use crate::results::table_query::{PAGE_ROWS, Position, ReadOnly, ShownTable, Sort};
use crate::screens::connection_badge::connection_badge;
use crate::screens::format::{count_of, format_count};
use crate::screens::results_pane::{Origin, PaneEvent, Request, ResultsPane};
use crate::shell::actions::{CommitEdits, Refresh};
use crate::shell::assets::icon;

const TOOLBAR_HEIGHT: Pixels = px(40.);

pub struct TableTab {
    connection: Entity<Connection>,
    dialect: Dialect,
    table: ShownTable,
    kind: RelationKind,
    /// A condition as it would follow `WHERE`; ↩ applies it.
    filter: Entity<InputState>,
    sort: Option<Sort>,
    /// Where the page showing starts.
    position: Position,
    /// How many rows pass the filter, as far as that's known.
    total: Total,
    /// Waits for the count under way; replacing or dropping it stops waiting.
    counting: Option<Task<()>>,
    pane: Entity<ResultsPane>,
    /// Holds focus until the grid has rows to take it, so shortcuts work.
    focus_handle: FocusHandle,
}

/// What's known of how many rows pass the filter.
enum Total {
    Unknown,
    Counting,
    Known(u64),
}

impl TableTab {
    /// A tab showing the first page of `relation`, in `namespace` of
    /// `connection`'s schema.
    pub fn new(
        connection: Entity<Connection>,
        namespace: &str,
        relation: &Relation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (dialect, connection_is_read_only) = {
            let connection = connection.read(cx);
            (connection.config().dialect(), connection.read_only())
        };
        let table = ShownTable::of(namespace, relation, dialect, connection_is_read_only);

        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter rows: status = 'paid' and total > 100")
        });
        cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.show(cx, |this| {
                    this.position = Position::default();
                    // Another filter passes another number of rows.
                    this.total = Total::Unknown;
                });
            }
        })
        .detach();

        let pane = cx.new(|cx| ResultsPane::new(connection.clone(), window, cx));
        cx.subscribe(&pane, Self::on_pane_event).detach();
        cx.observe(&pane, Self::follow_run).detach();

        let mut tab = Self {
            connection,
            dialect,
            table,
            kind: relation.kind,
            filter,
            sort: None,
            position: Position::default(),
            total: Total::Unknown,
            counting: None,
            pane,
            focus_handle: cx.focus_handle(),
        };
        tab.load(None, cx);
        tab
    }

    fn on_pane_event(&mut self, _: Entity<ResultsPane>, event: &PaneEvent, cx: &mut Context<Self>) {
        match event {
            PaneEvent::Committed { changes } => {
                let note = format!("Committed {}.", count_of(*changes, "change"));
                // Rows may have come or gone.
                self.total = Total::Unknown;
                self.load(Some(note), cx);
            }
            PaneEvent::SortRequested(sort) => {
                let sort = sort.clone();
                self.show(cx, |this| {
                    this.sort = sort;
                    this.position = Position::default();
                });
            }
        }
    }

    /// The pager follows the run: how many rows came, whether more may
    /// follow. A first page that isn't full is the whole table, counted.
    fn follow_run(&mut self, pane: Entity<ResultsPane>, cx: &mut Context<Self>) {
        let pane = pane.read(cx);
        let rows = pane.row_count(cx);
        let is_everything = self.position.is_first() && rows < PAGE_ROWS && pane.succeeded();
        if is_everything && !matches!(self.total, Total::Known(_)) {
            self.total = Total::Known(rows as u64);
        }
        cx.notify();
    }

    /// Asks the database how many rows pass the filter.
    fn count_rows(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value().to_string();
        let sql = self.table.count_sql(&filter, self.dialect);
        let counted = self.pane.update(cx, |pane, cx| pane.first_value(sql, cx));
        self.total = Total::Counting;
        self.counting = Some(cx.spawn(async move |this, cx| {
            let count = counted.await.and_then(|text| text.parse().ok());
            let _ = this.update(cx, |this, cx| {
                this.total = count.map_or(Total::Unknown, Total::Known);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn connection(&self) -> &Entity<Connection> {
        &self.connection
    }

    /// The table's name, for the tab's title.
    pub fn title(&self) -> String {
        self.table.name.clone()
    }

    /// Whether the tab shows `name` in `namespace`.
    pub fn shows(&self, namespace: &str, name: &str) -> bool {
        self.table.namespace == namespace && self.table.name == name
    }

    /// Whether staged edits stand in the way of losing them; if so, the
    /// status line says what to do, and the caller goes no further.
    pub fn staged_edits_come_first(&mut self, cx: &mut Context<Self>) -> bool {
        self.pane
            .update(cx, |pane, cx| pane.staged_edits_come_first(cx))
    }

    /// Shows `note` in the status line until the next run.
    pub fn show_note(&mut self, note: String, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| pane.show_note(note, cx));
    }

    /// Closes the tab's session, as when its connection is disconnected.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| pane.disconnect(cx));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    /// Types into a grid cell, as a double-click on it does.
    pub fn begin_cell_edit(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane
            .update(cx, |pane, cx| pane.begin_cell_edit(row, column, window, cx));
    }

    /// Shows `row` as a form beside the grid, as Space on it does.
    pub fn show_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.pane
            .update(cx, |pane, cx| pane.show_row(row, window, cx));
    }

    /// Changes what's shown (the page, the order, the filter as typed) and
    /// reads it, unless staged edits would be lost: those come first.
    fn show(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        if self.staged_edits_come_first(cx) {
            return;
        }
        change(self);
        self.load(None, cx);
    }

    /// Reads the page showing; `note`, or else why the table is read-only,
    /// goes in the status line.
    fn load(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value().to_string();
        // A count still under way would hold the page up: the page comes first.
        if matches!(self.total, Total::Counting) {
            self.total = Total::Unknown;
            self.counting = None;
        }
        let sql = self
            .table
            .page_sql(&filter, self.sort.as_ref(), &self.position, self.dialect);
        let request = Request {
            sql,
            origin: Origin::Table(self.table.clone()),
        };
        let note = note.or_else(|| self.read_only_note());
        self.pane.update(cx, |pane, cx| {
            pane.show_sort(self.sort.clone(), cx);
            pane.request(request, cx);
            if let Some(note) = note {
                pane.show_note(note, cx);
            }
        });
    }

    fn read_only_note(&self) -> Option<String> {
        match self.table.read_only? {
            // A view isn't expected to be edited: nothing to explain.
            ReadOnly::NotATable => None,
            ReadOnly::Connection => Some("Read-only: the connection was opened read-only.".into()),
            ReadOnly::NoKey => Some(format!(
                "Read-only: {} has no primary key to find its rows by.",
                self.table.name
            )),
        }
    }

    /// The next page starts after the last row showing: by its key, where
    /// the rows have one.
    fn next_page(&mut self, cx: &mut Context<Self>) {
        let last_key = self.pane.read(cx).last_row_values(&self.table.key, cx);
        self.show(cx, |this| this.position.forward(last_key));
    }

    fn previous_page(&mut self, cx: &mut Context<Self>) {
        self.show(cx, |this| this.position.back());
    }

    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.show(cx, |_| {});
    }

    /// Whether another page may follow: this one came back full.
    fn may_have_more(&self, cx: &App) -> bool {
        let pane = self.pane.read(cx);
        !pane.is_running() && pane.row_count(cx) >= PAGE_ROWS
    }

    /// "1–1,000", the rows of the table the page shows; with "of 48,210"
    /// once the total is known.
    fn shown_rows(&self, cx: &App) -> String {
        let rows = self.pane.read(cx).row_count(cx);
        let first = self.position.rows_before();
        let range = if rows == 0 {
            format_count(first)
        } else {
            format!("{}–{}", format_count(first + 1), format_count(first + rows))
        };
        match self.total {
            Total::Known(total) => {
                let total = usize::try_from(total).unwrap_or(usize::MAX);
                format!("{range} of {}", format_count(total))
            }
            Total::Counting => format!("{range} of …"),
            Total::Unknown => range,
        }
    }
}

impl Render for TableTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("TableTab")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::refresh))
            // ⌘S commits wherever the cursor is in the tab, not only in the grid.
            .on_action(cx.listener(|this, action: &CommitEdits, window, cx| {
                this.pane
                    .update(cx, |pane, cx| pane.commit_edits(action, window, cx));
            }))
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_toolbar(cx))
            .child(div().flex_1().min_h_0().child(self.pane.clone()))
    }
}

impl TableTab {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let badge = connection_badge(&self.connection, self.pane.read(cx).session_failed(), cx);
        let theme = cx.theme();
        let table_icon = if self.kind == RelationKind::Table {
            icon::TABLE
        } else {
            icon::VIEW
        };
        let named_schema = (self.table.namespace != self.dialect.default_namespace())
            .then(|| format!("{}.", self.table.namespace));
        div()
            .h(TOOLBAR_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .border_b_1()
            .border_color(theme.border)
            .child(
                Icon::default()
                    .path(table_icon)
                    .small()
                    .text_color(theme.muted_foreground),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .children(
                        named_schema
                            .map(|schema| div().text_color(theme.muted_foreground).child(schema)),
                    )
                    .child(self.table.name.clone()),
            )
            .child(
                div()
                    .id("table-filter")
                    .flex_1()
                    .min_w_0()
                    .rounded(theme.radius)
                    .bg(theme.muted.opacity(0.6))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.filter
                            .update(cx, |filter, cx| filter.focus(window, cx));
                    }))
                    .test_support()
                    .child(
                        Input::new(&self.filter)
                            .small()
                            .appearance(false)
                            .prefix(
                                Icon::default()
                                    .path(icon::FILTER)
                                    .xsmall()
                                    .text_color(theme.muted_foreground),
                            )
                            .cleanable(true),
                    ),
            )
            .child(
                Button::new("refresh-table")
                    .icon(Icon::new(IconName::RefreshCw).text_color(theme.muted_foreground))
                    .ghost()
                    .small()
                    .tooltip_with_action("Read the table again", &Refresh, Some("TableTab"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.refresh(&Refresh, window, cx)),
                    ),
            )
            .child(self.render_pager(cx))
            .child(badge)
    }

    /// ‹ 1–1,000 ›: the rows showing, and the pages either side.
    fn render_pager(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let turn = |id: &'static str, glyph: IconName, tip: &'static str, enabled: bool| {
            Button::new(id)
                .icon(Icon::new(glyph).text_color(theme.muted_foreground))
                .ghost()
                .xsmall()
                .disabled(!enabled)
                .tooltip(tip)
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .child(
                turn(
                    "previous-page",
                    IconName::ChevronLeft,
                    "Previous page",
                    !self.position.is_first(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.previous_page(cx))),
            )
            .child(
                div()
                    .px(px(4.))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.shown_rows(cx)),
            )
            .child(
                turn(
                    "next-page",
                    IconName::ChevronRight,
                    "Next page",
                    self.may_have_more(cx),
                )
                .on_click(cx.listener(|this, _, _, cx| this.next_page(cx))),
            )
            .when(matches!(self.total, Total::Unknown), |pager| {
                pager.child(
                    Button::new("count-rows")
                        .label("Count")
                        .ghost()
                        .xsmall()
                        .text_color(theme.muted_foreground)
                        .tooltip("Count the rows that pass the filter")
                        .on_click(cx.listener(|this, _, _, cx| this.count_rows(cx))),
                )
            })
    }
}
