//! One open database: its tables on the left, a SQL editor and results on the right.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::TestSupportExt;
use gpui_kit::base::input::{EditorState, InputHighlighter};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Editor;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Icon, IconName, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{
    ConnectionConfig, Dialect, ExecutionError, ExecutionEvent, Relation, RelationKind, Schema,
};
use sqlview_sql::statement_at;

use crate::actions::{CancelQuery, CopyRow, CopySelection, RunQuery};
use crate::result_set::ResultSet;
use crate::results_table::ResultsTable;
use crate::session_worker::{ExecutionUpdate, RequestId, SessionHandle};
use crate::sql_highlighter::SqlHighlighter;

/// Results stop loading past this size; the status line says so.
const RESULT_BYTE_CAP: usize = 256 * 1024 * 1024;
const SIDEBAR_WIDTH: Pixels = px(240.);
const TITLE_BAR_HEIGHT: Pixels = px(40.);

pub struct DatabaseView {
    name: SharedString,
    dialect: Dialect,
    session: SessionHandle,
    connection: ConnectionState,
    schema: Option<Schema>,
    editor: Entity<EditorState>,
    results: Entity<TableState<ResultsTable>>,
    run: RunState,
    /// Tables and views whose columns are showing in the sidebar, as (namespace, name).
    expanded: HashSet<(String, String)>,
}

enum ConnectionState {
    Connecting,
    Ready,
    Failed(String),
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
    /// Where the SQL starts in the editor, to place errors; `None` for SQL we generated.
    editor_offset: Option<usize>,
    first_rows_after: Option<Duration>,
    rows_affected: u64,
    statements_done: usize,
    cut_off: bool,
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

impl DatabaseView {
    pub fn new(config: ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = SharedString::from(config.display_name());
        let dialect = config.dialect();
        let (session, connected) = SessionHandle::connect(config);

        cx.spawn(async move |this, cx| {
            let outcome = connected.recv_async().await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(Ok(_)) => {
                    this.connection = ConnectionState::Ready;
                    this.reload_schema(cx);
                }
                Ok(Err(error)) => this.connection = ConnectionState::Failed(error.message),
                Err(_) => this.connection = ConnectionState::Failed("The session stopped.".into()),
            });
        })
        .detach();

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
            editor
        });
        // The cursor waits in the editor, ready to type.
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        let results = cx.new(|cx| {
            TableState::new(ResultsTable::default(), window, cx)
                .cell_selectable(true)
                .row_selectable(true)
        });

        Self {
            name,
            dialect,
            session,
            connection: ConnectionState::Connecting,
            schema: None,
            editor,
            results,
            run: RunState::Idle,
            expanded: HashSet::new(),
        }
    }

    fn reload_schema(&mut self, cx: &mut Context<Self>) {
        let reply = self.session.load_schema();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(schema)) = reply.recv_async().await {
                let _ = this.update(cx, |this, cx| {
                    this.schema = Some(schema);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// ⌘↩: runs the selection, or the statement under the cursor.
    fn run_query(&mut self, _: &RunQuery, _: &mut Window, cx: &mut Context<Self>) {
        let Some((sql, offset)) = self.sql_to_run(cx) else {
            return;
        };
        self.start_run(sql, Some(offset), cx);
    }

    /// The SQL to run and where it starts in the editor.
    fn sql_to_run(&self, cx: &App) -> Option<(String, usize)> {
        let editor = self.editor.read(cx);
        let text = editor.value();
        let selection = editor.selected_range();
        let range: Range<usize> = if selection.is_empty() {
            statement_at(&text, editor.cursor(), self.dialect)?
        } else {
            selection
        };
        let sql = text.get(range.clone())?.to_string();
        (!sql.trim().is_empty()).then_some((sql, range.start))
    }

    /// Shows a table's rows.
    fn open_relation(&mut self, namespace: &str, relation: &Relation, cx: &mut Context<Self>) {
        let quoted = self.dialect.quote_identifier(&relation.name);
        let qualified = if namespace == "main" {
            quoted
        } else {
            format!("{}.{quoted}", self.dialect.quote_identifier(namespace))
        };
        self.start_run(format!("SELECT * FROM {qualified}"), None, cx);
    }

    fn start_run(&mut self, sql: String, editor_offset: Option<usize>, cx: &mut Context<Self>) {
        if let RunState::Running(run) = &self.run {
            self.session.cancel(run.id);
        }
        let execution = self.session.execute(sql, RESULT_BYTE_CAP);
        let id = execution.id;
        self.run = RunState::Running(Run {
            id,
            started: Instant::now(),
            editor_offset,
            first_rows_after: None,
            rows_affected: 0,
            statements_done: 0,
            cut_off: false,
        });
        self.update_results(cx, |table| table.clear());

        cx.spawn(async move |this, cx| {
            while let Ok(update) = execution.updates.recv_async().await {
                let still_open = this.update(cx, |this, cx| this.apply(id, update, cx));
                if still_open.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn cancel_query(&mut self, _: &CancelQuery, _: &mut Window, _: &mut Context<Self>) {
        if let RunState::Running(run) = &self.run {
            self.session.cancel(run.id);
        }
    }

    fn copy_selection(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        let table = self.results.read(cx);
        if let Some(text) = table.delegate().copy_selection(table.selection()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn copy_row(&mut self, _: &CopyRow, _: &mut Window, cx: &mut Context<Self>) {
        let table = self.results.read(cx);
        if let Some(text) = table.delegate().copy_row(table.selection()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn apply(&mut self, id: RequestId, update: ExecutionUpdate, cx: &mut Context<Self>) {
        let RunState::Running(run) = &mut self.run else {
            return;
        };
        if run.id != id {
            return;
        }
        match update {
            ExecutionUpdate::Event(ExecutionEvent::ResultStarted { columns, .. }) => {
                self.update_results(cx, |table| table.start_result(ResultSet::new(columns)));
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
            }
            ExecutionUpdate::Event(ExecutionEvent::Notice(_)) => {}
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
            Err(ExecutionError::Statement { message, position }) => {
                let editor_position = run
                    .editor_offset
                    .zip(position)
                    .map(|(start, at)| start + at);
                RunOutcome::Failed {
                    message,
                    location: editor_position.map(|at| self.describe_position(at, cx)),
                }
            }
            Err(ExecutionError::Session(error)) => RunOutcome::Failed {
                message: error.message,
                location: None,
            },
        };
        // DDL can change the tables; refresh the sidebar after anything that wrote.
        if matches!(outcome, RunOutcome::Succeeded { .. }) && run.statements_done > 0 {
            self.reload_schema(cx);
        }
        self.run = RunState::Finished(run, outcome);
    }

    /// "line 3, column 14" for a byte offset in the editor.
    fn describe_position(&self, offset: usize, cx: &App) -> String {
        let text = self.editor.read(cx).value();
        let before = &text[..offset.min(text.len())];
        let line = before.matches('\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        format!("line {line}, column {column}")
    }

    /// Changes which results the grid holds or shows, then refreshes its columns.
    fn update_results(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ResultsTable)) {
        self.results.update(cx, |table, cx| {
            change(table.delegate_mut());
            table.refresh(cx);
            cx.notify();
        });
    }
}

impl Render for DatabaseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("DatabaseView")
            .on_action(cx.listener(Self::run_query))
            .on_action(cx.listener(Self::cancel_query))
            .on_action(cx.listener(Self::copy_selection))
            .on_action(cx.listener(Self::copy_row))
            .size_full()
            .flex()
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_toolbar(cx))
                    .child(
                        div()
                            .h(relative(0.42))
                            .min_h(px(120.))
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(Editor::new(&self.editor).h_full().bordered(false)),
                    )
                    .child(self.render_results_area(cx))
                    .child(self.render_status(cx)),
            )
    }
}

impl DatabaseView {
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (background, border, accent, danger) = (
            theme.sidebar,
            theme.sidebar_border,
            theme.primary,
            theme.danger,
        );
        let mut list = div()
            .id("sidebar-list")
            .flex_1()
            .overflow_y_scroll()
            .px(px(8.))
            .pb(px(12.));

        match (&self.connection, &self.schema) {
            (ConnectionState::Failed(message), _) => {
                list = list.child(
                    div()
                        .px(px(8.))
                        .text_sm()
                        .text_color(danger)
                        .child(message.clone()),
                );
            }
            (_, None) => {
                list = list.child(sidebar_note("Connecting…", cx));
            }
            (_, Some(schema)) => {
                for namespace in &schema.namespaces {
                    for (heading, kinds) in [
                        ("Tables", &[RelationKind::Table][..]),
                        (
                            "Views",
                            &[RelationKind::View, RelationKind::MaterializedView][..],
                        ),
                    ] {
                        let relations: Vec<&Relation> = namespace
                            .relations
                            .iter()
                            .filter(|relation| kinds.contains(&relation.kind))
                            .collect();
                        if relations.is_empty() {
                            continue;
                        }
                        let heading = if schema.namespaces.len() > 1 {
                            format!("{} · {heading}", namespace.name)
                        } else {
                            heading.to_string()
                        };
                        list = list.child(sidebar_heading(heading, cx));
                        for relation in relations {
                            list = list.child(self.render_relation(&namespace.name, relation, cx));
                        }
                    }
                }
            }
        }

        div()
            .w(SIDEBAR_WIDTH)
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(background)
            .border_r_1()
            .border_color(border)
            .child(
                div()
                    .h(TITLE_BAR_HEIGHT)
                    .flex_none()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .px(px(16.))
                    .pb(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Icon::new(IconName::HardDrive).small().text_color(accent))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(self.name.clone()),
                    ),
            )
            .child(list)
    }

    fn render_relation(
        &self,
        namespace: &str,
        relation: &Relation,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (hover, muted) = (theme.list_hover, theme.muted_foreground);
        let key = (namespace.to_string(), relation.name.clone());
        let is_expanded = self.expanded.contains(&key);
        let icon = if relation.kind == RelationKind::Table {
            IconName::LayoutDashboard
        } else {
            IconName::Eye
        };
        let chevron = if is_expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let id = format!("{namespace}-{}", relation.name);
        let toggle_key = key.clone();
        let namespace = namespace.to_string();
        let target = relation.clone();

        let row = div()
            .id(SharedString::from(format!("relation-{id}")))
            .flex()
            .items_center()
            .gap(px(6.))
            .pr(px(8.))
            .py(px(4.))
            .rounded(theme.radius)
            .text_sm()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(
                cx.listener(move |this, _, _, cx| this.open_relation(&namespace, &target, cx)),
            )
            .test_support()
            .child(
                div()
                    .id(SharedString::from(format!("expand-{id}")))
                    .p(px(2.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_expanded(toggle_key.clone(), cx);
                    }))
                    .test_support()
                    .child(Icon::new(chevron).xsmall().text_color(muted)),
            )
            .child(Icon::new(icon).xsmall().text_color(muted))
            .child(div().truncate().child(relation.name.clone()));

        div()
            .flex()
            .flex_col()
            .child(row)
            .when(is_expanded, |column_list| {
                column_list.children(relation.columns.iter().map(|column| {
                    let is_key = relation.primary_key.contains(&column.name);
                    let is_reference = relation
                        .foreign_keys
                        .iter()
                        .any(|key| key.columns.contains(&column.name));
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .pl(px(46.))
                        .pr(px(8.))
                        .py(px(2.))
                        .text_xs()
                        .child(div().truncate().child(column.name.clone()))
                        .when(is_key, |line| line.child(key_badge("PK", cx)))
                        .when(is_reference, |line| line.child(key_badge("FK", cx)))
                        .child(
                            div()
                                .ml_auto()
                                .flex_none()
                                .text_color(muted)
                                .child(column.type_name.to_lowercase()),
                        )
                }))
            })
    }

    fn toggle_expanded(&mut self, key: (String, String), cx: &mut Context<Self>) {
        if !self.expanded.remove(&key) {
            self.expanded.insert(key);
        }
        cx.notify();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let running = matches!(self.run, RunState::Running(_));
        div()
            .h(TITLE_BAR_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .border_b_1()
            .border_color(cx.theme().border)
            .window_control_area(WindowControlArea::Drag)
            .child(
                Button::new("run")
                    .icon(IconName::Play)
                    .label("Run")
                    .small()
                    .primary()
                    .disabled(running)
                    .tooltip("Run the statement under the cursor (⌘↩)")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run_query(&RunQuery, window, cx)),
                    ),
            )
            .when(running, |toolbar| {
                toolbar.child(
                    Button::new("cancel")
                        .label("Cancel")
                        .small()
                        .ghost()
                        .tooltip("Stop the running query (⌘.)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_query(&CancelQuery, window, cx)
                        })),
                )
            })
    }

    /// The grid when there are columns to show; otherwise a message that says what happened.
    fn render_results_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let table = self.results.read(cx).delegate();
        let has_columns = !table.result().columns.is_empty();
        let area = div().flex_1().min_h_0().flex().flex_col();
        if has_columns {
            let switcher = (table.result_count() > 1).then(|| self.render_result_switcher(cx));
            return area.children(switcher).child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(DataTable::new(&self.results).bordered(false).small()),
            );
        }
        let theme = cx.theme();
        let (message, detail, color) = match &self.run {
            RunState::Idle => (
                "Run a query, or pick a table on the left, to see rows here.".to_string(),
                None,
                theme.muted_foreground,
            ),
            RunState::Running(_) => ("Running…".to_string(), None, theme.muted_foreground),
            RunState::Finished(run, RunOutcome::Succeeded { elapsed }) => (
                if run.rows_affected > 0 {
                    format!("{} changed", count_of(run.rows_affected as usize, "row"))
                } else {
                    "Done".to_string()
                },
                Some(format!("in {}", format_duration(*elapsed))),
                theme.muted_foreground,
            ),
            RunState::Finished(_, RunOutcome::Cancelled) => {
                ("Cancelled".to_string(), None, theme.muted_foreground)
            }
            RunState::Finished(_, RunOutcome::Failed { message, location }) => {
                (message.clone(), location.clone(), theme.danger)
            }
        };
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
                    .selected(index == active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_results(cx, |table| table.show(index));
                    }))
            }))
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
            RunState::Finished(run, RunOutcome::Succeeded { elapsed }) => (
                describe_success(run, rows, *elapsed),
                theme.muted_foreground,
            ),
            RunState::Finished(_, RunOutcome::Cancelled) => {
                ("Cancelled".to_string(), theme.muted_foreground)
            }
            RunState::Finished(_, RunOutcome::Failed { message, location }) => (
                match location {
                    Some(location) => format!("{message} ({location})"),
                    None => message.clone(),
                },
                theme.danger,
            ),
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
            .child(div().truncate().child(text))
    }
}

fn describe_success(run: &Run, rows: usize, elapsed: Duration) -> String {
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
    if let Some(after) = run.first_rows_after {
        parts.push(format!("first rows in {}", format_duration(after)));
    }
    parts.push(format!("done in {}", format_duration(elapsed)));
    if run.cut_off {
        parts.push("stopped at the result size limit".to_string());
    }
    parts.join(" · ")
}

fn format_duration(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.0;
    if ms < 10.0 {
        format!("{ms:.1} ms")
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.2} s", ms / 1000.0)
    }
}

/// "1 row", "2 rows", "1,024 rows".
fn count_of(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {noun}{plural}", format_count(count))
}

/// `1234567` → `1,234,567`.
fn format_count(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// A small tag next to a key column in the sidebar.
fn key_badge(label: &'static str, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex_none()
        .px(px(4.))
        .rounded(px(3.))
        .bg(theme.accent)
        .text_color(theme.primary)
        .text_size(px(9.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn sidebar_heading(text: String, cx: &App) -> impl IntoElement {
    div()
        .px(px(8.))
        .pt(px(12.))
        .pb(px(4.))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text.to_uppercase())
}

fn sidebar_note(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .px(px(8.))
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
