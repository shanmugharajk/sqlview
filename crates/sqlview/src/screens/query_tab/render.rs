//! Drawing a query tab: the toolbar, the editor, and its results pane below.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Editor;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::screens::connection_badge::connection_badge;
use crate::shell::actions::{CancelQuery, FormatSql, RunAll, RunQuery, ShowHistory};
use crate::shell::assets::icon;

use super::{QueryTab, TOOLBAR_HEIGHT};

impl Render for QueryTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("QueryTab")
            .on_action(cx.listener(Self::run_query))
            .on_action(cx.listener(Self::run_all))
            .on_action(cx.listener(Self::cancel_query))
            .on_action(cx.listener(Self::format_sql))
            .on_action(cx.listener(Self::toggle_history))
            .on_action(cx.listener(Self::accept_suggestion))
            .size_full()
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
                        .child(resizable_panel().child(self.pane.clone())),
                ),
            )
    }
}

impl QueryTab {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (running, in_transaction, history_open) = {
            let pane = self.pane.read(cx);
            (pane.is_running(), pane.in_transaction(), pane.has_cover())
        };
        let theme = cx.theme();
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
                .tooltip_with_action(
                    "Run the statement under the cursor",
                    &RunQuery,
                    Some("QueryTab"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.run_query(&RunQuery, window, cx)))
        };
        let quiet_button = |id: &'static str, icon: Icon| {
            Button::new(id)
                .icon(icon.text_color(theme.muted_foreground))
                .ghost()
                .small()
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
                quiet_button("run-all", Icon::default().path(icon::RUN_ALL))
                    .tooltip_with_action("Run the whole script", &RunAll, Some("QueryTab"))
                    .on_click(cx.listener(|this, _, window, cx| this.run_all(&RunAll, window, cx))),
            )
            .child(
                quiet_button("format", Icon::default().path(icon::FORMAT))
                    .tooltip_with_action("Format", &FormatSql, Some("QueryTab"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.format_sql(&FormatSql, window, cx)),
                    ),
            )
            .child(
                quiet_button("history", Icon::default().path(icon::HISTORY))
                    .selected(history_open)
                    .tooltip_with_action("History", &ShowHistory, Some("QueryTab"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_history(&ShowHistory, window, cx)
                    })),
            )
            .child(div().flex_1())
            .when(in_transaction, |toolbar| {
                toolbar.children(self.render_transaction_controls(cx))
            })
            .child(self.render_connection_menu(cx))
    }

    /// An open transaction, in amber: changes aren't visible to anyone else,
    /// and locks may be held, until it's committed or rolled back. The two
    /// buttons end it without typing the statement.
    fn render_transaction_controls(&self, cx: &mut Context<Self>) -> [AnyElement; 3] {
        let theme = cx.theme();
        let badge = div()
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
            .child("Transaction open");
        let end_with = |id: &'static str, label: &'static str, sql: &'static str| {
            Button::new(id)
                .label(label)
                .outline()
                .xsmall()
                .on_click(cx.listener(move |this, _, _, cx| this.run_command(sql, cx)))
        };
        [
            badge.into_any_element(),
            end_with("commit-transaction", "Commit", "COMMIT").into_any_element(),
            end_with("rollback-transaction", "Rollback", "ROLLBACK").into_any_element(),
        ]
    }

    /// "Postgres · shop on localhost" with a dot that says how the
    /// connection is; a click lists the saved connections, to move the tab
    /// to another.
    fn render_connection_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let badge = connection_badge(&self.connection, self.pane.read(cx).session_failed(), cx);
        let tab = cx.entity().downgrade();
        let connections = self.connections.clone();
        let current = self.connection.clone();
        Button::new("tab-connection")
            .ghost()
            .small()
            .child(badge)
            .tooltip("Run this tab on another connection")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let mut menu = menu.label("Run this tab on");
                for connection in connections.read(cx).all().to_vec() {
                    let name = connection.read(cx).description();
                    let (tab, chosen) = (tab.clone(), connection.clone());
                    let item = PopupMenuItem::new(name)
                        .checked(connection == current)
                        .on_click(move |_, _, cx| {
                            let _ =
                                tab.update(cx, |tab, cx| tab.set_connection(chosen.clone(), cx));
                        });
                    menu = menu.item(item);
                }
                menu
            })
    }
}
