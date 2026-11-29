//! The queries run on a database, latest first, to find and run again.
//! Clicking one puts it back in the editor.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_store::history::Entry;

use crate::database::query_history;
use crate::screens::format::{ago, count_of, format_duration};

/// A query was picked: put this SQL in the editor.
pub struct Picked(pub String);

pub struct HistoryPanel {
    /// The connection's history key.
    connection: String,
    filter: Entity<InputState>,
    entries: Vec<Entry>,
    /// The read under way; replacing it cancels it.
    loading: Option<Task<()>>,
}

impl EventEmitter<Picked> for HistoryPanel {}

impl HistoryPanel {
    pub fn new(connection: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter history"));
        cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.reload(cx);
            }
        })
        .detach();
        filter.update(cx, |filter, cx| filter.focus(window, cx));
        let mut panel = Self {
            connection,
            filter,
            entries: Vec::new(),
            loading: None,
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value().to_string();
        let read = query_history::entries(self.connection.clone(), filter, cx);
        self.loading = Some(cx.spawn(async move |this, cx| {
            let entries = read.await;
            let _ = this.update(cx, |this, cx| {
                this.entries = entries;
                cx.notify();
            });
        }));
    }

    fn render_entry(
        &self,
        index: usize,
        entry: &Entry,
        now: u64,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let run = &entry.latest;
        // One line: the SQL with its line breaks and runs of spaces folded.
        let sql: String = run.sql.split_whitespace().collect::<Vec<_>>().join(" ");
        let outcome = match (&run.error, run.rows) {
            (Some(_), _) => "failed".to_string(),
            (None, Some(rows)) => count_of(usize::try_from(rows).unwrap_or(usize::MAX), "row"),
            (None, None) => "done".to_string(),
        };
        let mut details = vec![
            outcome,
            format_duration(run.duration),
            ago(now.saturating_sub(run.ran_at)),
        ];
        if entry.times_run > 1 {
            details.push(format!("run {} times", entry.times_run));
        }
        let picked = run.sql.clone();
        div()
            .id(("history", index))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .py(px(7.))
            .border_b_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|row| row.bg(theme.muted))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Picked(picked.clone()))))
            .child(
                div()
                    .size(px(6.))
                    .flex_none()
                    .rounded_full()
                    .bg(if run.error.is_some() {
                        theme.danger
                    } else {
                        theme.success.opacity(0.6)
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.mono_font_family.clone())
                    .text_sm()
                    .child(sql),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(details.join(" · ")),
            )
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let rows: Vec<Stateful<Div>> = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| self.render_entry(index, entry, now, cx))
            .collect();
        let theme = cx.theme();
        let empty = rows.is_empty();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(16.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().text_sm().font_semibold().child("History"))
                    .child(div().w(px(260.)).child(Input::new(&self.filter).small())),
            )
            .child(
                div()
                    .id("history-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .p(px(16.))
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("Queries you run on this database show up here."),
                        )
                    }),
            )
    }
}
