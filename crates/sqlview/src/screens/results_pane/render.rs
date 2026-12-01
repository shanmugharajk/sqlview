//! Drawing the pane: the grid, or whatever stands in for it (a
//! confirmation, a prompt to connect, the history, an error), with the
//! status line under it.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::table::DataTable;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{FocusableExt, Icon, IconName, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::results::export;
use crate::screens::format::{count_of, format_duration};
use crate::shell::actions::RunQuery;

use super::{GRID_HEADER_HEIGHT, GRID_ROW_HEIGHT, Held, ResultsPane, Run, RunOutcome, RunState};

impl Render for ResultsPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("ResultsPane")
            .on_action(cx.listener(Self::commit_edits))
            .on_action(cx.listener(Self::discard_edits))
            .on_action(cx.listener(Self::add_row))
            .on_action(cx.listener(Self::delete_row))
            .on_action(cx.listener(Self::set_null))
            .on_action(cx.listener(Self::cancel_cell_edit))
            .on_action(cx.listener(Self::copy_selection))
            .on_action(cx.listener(Self::copy_row))
            .on_action(cx.listener(Self::toggle_row_panel))
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_area(cx))
            .child(self.render_status(cx))
    }
}

impl ResultsPane {
    /// The grid when there are columns to show; otherwise what's in its way,
    /// or a message that says what happened.
    fn render_area(&self, cx: &mut Context<Self>) -> Div {
        let area = div().flex_1().min_h_0().flex().flex_col();
        match &self.held {
            Some(Held::Unconfirmed { dangers, .. }) => {
                return area.child(self.render_confirmation(dangers, cx));
            }
            Some(Held::AwaitingConnection(_)) => return area.child(self.render_connect_prompt(cx)),
            None => {}
        }
        if let Some((cover, _)) = &self.cover {
            return area.child(cover.clone());
        }

        let table = self.grid.read(cx).delegate();
        if !table.result().columns.is_empty() {
            let several_results = table.result_count() > 1;
            let switcher =
                several_results.then(|| self.render_result_switcher(cx).into_any_element());
            let edits_bar = self.render_edits_bar(cx).map(IntoElement::into_any_element);
            let area = area.children(switcher).children(edits_bar);
            if self.reviewing {
                return area.child(self.render_review(cx).into_any_element());
            }
            // The selected cell shows where focus is; a ring around the
            // whole grid only reads as a stray line.
            let grid = DataTable::new(&self.grid)
                .focus_ring(false)
                .bordered(false)
                .with_size(px(GRID_ROW_HEIGHT))
                .header_row_height(px(GRID_HEADER_HEIGHT));
            return area.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(div().flex_1().min_w_0().h_full().child(grid))
                    .children(self.render_row_panel(cx)),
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
            // Plain words only: a symbol the interface font lacks (⌘, ↩) sends
            // the first frame of every new tab looking for a fallback font,
            // which cost it about 8 ms.
            RunState::Idle => "Run a query to see its rows here.".into(),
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
                        .on_click(cx.listener(|this, _, _, cx| this.connect_held(cx))),
                )
                .child(
                    Button::new("cancel-connect")
                        .label("Cancel")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.drop_held(cx))),
                ),
        )
    }

    /// Asks before running SQL that would destroy data: what it would
    /// destroy, and Run or Cancel. ⌘↩ again runs it too.
    fn render_confirmation(&self, dangers: &[String], cx: &mut Context<Self>) -> impl IntoElement {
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
                    dangers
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
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_held(cx))),
                        )
                        .child(
                            Button::new("cancel-run")
                                .label("Cancel")
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| this.drop_held(cx))),
                        ),
                ),
        )
    }

    /// One small tab per result set, when a script returned several.
    fn render_result_switcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let table = self.grid.read(cx).delegate();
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
        let rows = self.row_count(cx);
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
        let has_result = !self.grid.read(cx).delegate().result().columns.is_empty();
        if !has_result || self.is_running() {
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
