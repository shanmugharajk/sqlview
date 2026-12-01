//! The queries run on a database, latest first, to find and run again.
//! Clicking one puts it back in the editor; the × on a row forgets that
//! query, and Clear forgets them all. Completion forgets with them.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{IconName, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_store::history::Entry;

use crate::database::connection::Connection;
use crate::database::query_history;
use crate::screens::format::{ago, count_of, format_duration};

/// A query was picked: put this SQL in the editor.
pub struct Picked(pub String);

pub struct HistoryPanel {
    /// The connection whose history it lists.
    connection: Entity<Connection>,
    filter: Entity<InputState>,
    entries: Vec<Entry>,
    /// The read under way; replacing it cancels it.
    loading: Option<Task<()>>,
    /// Whether Clear was clicked once and waits for the second click.
    confirming_clear: bool,
}

impl EventEmitter<Picked> for HistoryPanel {}

impl HistoryPanel {
    pub fn new(
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            confirming_clear: false,
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        // Typing in the filter is a change of mind about clearing.
        self.confirming_clear = false;
        let filter = self.filter.read(cx).value().to_string();
        let read = query_history::entries(self.history_key(cx), filter, cx);
        self.loading = Some(cx.spawn(async move |this, cx| {
            let entries = read.await;
            let _ = this.update(cx, |this, cx| {
                this.entries = entries;
                cx.notify();
            });
        }));
    }

    /// Forgets one query, then lists what's left.
    fn forget(&mut self, sql: String, cx: &mut Context<Self>) {
        let forgotten = query_history::forget(self.history_key(cx), sql, cx);
        self.reload_after(forgotten, cx);
    }

    /// Clear asks once ("Clear all?"); the second click forgets everything
    /// run on this database.
    fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.confirming_clear {
            self.confirming_clear = true;
            cx.notify();
            return;
        }
        self.confirming_clear = false;
        let cleared = query_history::clear(self.history_key(cx), cx);
        self.reload_after(cleared, cx);
    }

    /// Once `change` is made: completion relearns what's left, and the list shows it.
    fn reload_after(&mut self, change: Task<()>, cx: &mut Context<Self>) {
        self.loading = Some(cx.spawn(async move |this, cx| {
            change.await;
            let _ = this.update(cx, |this, cx| {
                this.connection
                    .update(cx, |connection, cx| connection.learn_usage(cx));
                this.reload(cx);
            });
        }));
    }

    /// The key the connection's history is kept under.
    fn history_key(&self, cx: &App) -> String {
        self.connection.read(cx).saved().key()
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
        let forgotten = run.sql.clone();
        div()
            .id(("history", index))
            .group("history-entry")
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
            .child(
                div()
                    .flex_none()
                    .invisible()
                    .group_hover("history-entry", |style| style.visible())
                    .child(
                        Button::new(("forget", index))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .tooltip("Remove from history")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.forget(forgotten.clone(), cx)
                            })),
                    ),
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
        let empty = rows.is_empty();
        let clear = Button::new("clear-history")
            .label(if self.confirming_clear {
                "Clear all?"
            } else {
                "Clear"
            })
            .ghost()
            .xsmall()
            .when(self.confirming_clear, |button| button.danger())
            .tooltip("Forget every query run on this database")
            .on_click(cx.listener(|this, _, _, cx| this.clear(cx)));
        let theme = cx.theme();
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
                    .child(div().w(px(260.)).child(Input::new(&self.filter).small()))
                    .child(div().flex_1())
                    .when(!empty, |bar| bar.child(clear)),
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
