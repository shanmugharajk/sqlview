//! Drawing a query tab: the toolbar, the editor, and below it the results,
//! or whatever stands in for them (a confirmation, a prompt to connect, the
//! history, an error), with the status line under it all.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Editor;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::table::DataTable;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{FocusableExt, Icon, IconName, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::database::connection::State;
use crate::results::export;
use crate::screens::format::{count_of, format_duration};
use crate::shell::actions::{CancelQuery, FormatSql, RunQuery, ShowHistory};
use crate::shell::assets::icon;

use super::{
    GRID_HEADER_HEIGHT, GRID_ROW_HEIGHT, QueryTab, Run, RunOutcome, RunState, TOOLBAR_HEIGHT,
    UnconfirmedRun,
};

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
        // An error reads as a message to act on: at the top, with where it happened.
        if let RunState::Finished(_, RunOutcome::Failed { message, location }) = &self.run {
            return area.child(render_error(message.clone(), location.clone(), cx));
        }
        let theme = cx.theme();
        area.child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px(px(24.))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(self.describe_run()),
                ),
        )
    }

    /// What the results area says when there are no rows to show.
    fn describe_run(&self) -> String {
        match &self.run {
            RunState::Idle => "Run a query, or pick a table on the left, to see rows here.".into(),
            RunState::Running(_) => "Running…".into(),
            // How long it took is in the status line; here, only what changed.
            RunState::Finished(run, RunOutcome::Succeeded { .. }) if run.rows_affected > 0 => {
                format!("{} changed", count_of(run.rows_affected as usize, "row"))
            }
            // Something ran (a CREATE, a DELETE that matched nothing): say so,
            // so it doesn't look as if nothing happened.
            RunState::Finished(_, RunOutcome::Succeeded { .. }) => "Done · nothing returned".into(),
            RunState::Finished(_, RunOutcome::Cancelled) => "Cancelled".into(),
            RunState::Finished(_, RunOutcome::Failed { message, .. }) => message.clone(),
        }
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

/// A failed run: the database's message in red, and where in the editor it
/// happened, if the database said.
fn render_error(message: String, location: Option<String>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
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
                    .children(location.map(|location| {
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(location)
                    })),
            ),
    )
}
