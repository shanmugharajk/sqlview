//! The screen behind the tabs, showing whenever none is open: the ways to
//! open a database, and the saved connections to pick up from. Nobody is
//! left looking at an empty window.

use std::sync::{Arc, LazyLock};

use gpui_kit::TestSupportExt;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::database::connection::{Connection, ConnectionList, State};
use crate::shell::actions::{ConnectToPostgres, OpenSqliteFile};
use crate::shell::assets::icon;

const CONTENT_WIDTH: Pixels = px(560.);

pub struct Home {
    list: Entity<ConnectionList>,
    /// Redraws when a listed connection opens, closes or fails.
    _following: Vec<Subscription>,
}

/// A saved connection was picked: open it, with a query tab to work in.
pub struct Picked(pub Entity<Connection>);

impl EventEmitter<Picked> for Home {}

impl Home {
    pub fn new(list: Entity<ConnectionList>, cx: &mut Context<Self>) -> Self {
        cx.observe(&list, |this, list, cx| {
            let connections = list.read(cx).all().to_vec();
            this._following = connections
                .iter()
                .map(|connection| cx.observe(connection, |_, _, cx| cx.notify()))
                .collect();
            cx.notify();
        })
        .detach();
        Self {
            list,
            _following: Vec::new(),
        }
    }

    /// The saved connections, under a quiet heading; nothing when there are none.
    fn render_connections(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let connections = self.list.read(cx).all().to_vec();
        if connections.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = connections
            .into_iter()
            .enumerate()
            .map(|(index, connection)| self.render_connection(index, connection, cx))
            .collect();
        let theme = cx.theme();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground.opacity(0.8))
                        .child("CONNECTIONS"),
                )
                .child(
                    div()
                        .id("home-connections")
                        .max_h(px(300.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .rounded(theme.radius_lg)
                        .border_1()
                        .border_color(theme.border)
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    /// One saved connection: its name, where it is, and a dot when it's open.
    fn render_connection(
        &self,
        index: usize,
        connection: Entity<Connection>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (name, location, state) = {
            let connection = connection.read(cx);
            (
                connection.name(),
                connection.location(),
                connection.state().clone(),
            )
        };
        let theme = cx.theme();
        let dot = match state {
            State::Open => Some(theme.success),
            State::Connecting => Some(theme.warning),
            State::Failed(_) => Some(theme.danger),
            State::Closed => None,
        };
        let hover = theme.list_hover;
        div()
            .id(("home-connection", index))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(8.))
            .when(index > 0, |row| row.border_t_1().border_color(theme.border))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Picked(connection.clone()))))
            .test_support()
            .child(
                Icon::default()
                    .path(icon::DATABASE)
                    .small()
                    .text_color(theme.primary),
            )
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(location),
            )
            .children(dot.map(|dot| div().flex_none().size(px(6.)).rounded_full().bg(dot)))
            .into_any_element()
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connections = self.render_connections(cx);
        div().size_full().flex().flex_col().child(
            div().flex_1().flex().justify_center().pt(px(72.)).child(
                div()
                    .w(CONTENT_WIDTH)
                    .flex()
                    .flex_col()
                    .gap(px(32.))
                    .child(heading(cx))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(action_card(
                                "open-sqlite",
                                IconName::FolderOpen,
                                "Open SQLite file",
                                "A .db, .sqlite or .sqlite3 file",
                                &OpenSqliteFile,
                                window,
                                cx,
                            ))
                            .child(action_card(
                                "connect-postgres",
                                IconName::Network,
                                "Connect to Postgres",
                                "Enter a host, or paste a connection URL",
                                &ConnectToPostgres,
                                window,
                                cx,
                            )),
                    )
                    .children(connections)
                    .child(drop_hint(cx)),
            ),
        )
    }
}

/// The brand mark, decoded once and kept by GPUI's image cache.
static MARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../assets/brand/mark-128.png").to_vec(),
    ))
});

fn heading(cx: &App) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(14.))
        // The mark's tile sits inside transparent padding; nudge it to align.
        .child(img(MARK.clone()).size(px(64.)).ml(px(-7.)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(26.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("sqlview"),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("A fast SQL client for SQLite and Postgres."),
                ),
        )
}

/// A large clickable card for one of the main ways in, with its shortcut.
fn action_card(
    id: &'static str,
    icon: IconName,
    title: &'static str,
    detail: &'static str,
    action: &'static dyn Action,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let shortcut = Kbd::binding_for_action(action, None, window);

    div()
        .id(id)
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(14.))
        .p(px(16.))
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .cursor_pointer()
        .hover(|style| style.bg(theme.secondary_hover).border_color(theme.input))
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(Icon::new(icon).large().text_color(theme.primary))
                .children(shortcut),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(detail),
                ),
        )
}

/// One quiet line: the whole window takes a dropped file.
fn drop_hint(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_sm()
        .text_color(theme.muted_foreground.opacity(0.75))
        .child(Icon::new(IconName::File).xsmall())
        .child("Or drop a SQLite file, a .sql file or a folder anywhere on this window")
}
