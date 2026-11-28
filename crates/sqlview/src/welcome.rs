//! The first screen: clear ways to open a database, so nobody is left
//! looking at an empty window.

use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, IconName, Sizable};
use std::sync::{Arc, LazyLock};

use gpui_kit::*;

use crate::actions::{ConnectToPostgres, OpenSqliteFile};

/// Height of the strip at the top that drags the window, under the traffic lights.
const TITLE_BAR_HEIGHT: Pixels = px(40.);
const CONTENT_WIDTH: Pixels = px(560.);

pub struct Welcome;

impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(title_bar())
            .child(
                div().flex_1().flex().justify_center().pt(px(72.)).child(
                    div()
                        .w(CONTENT_WIDTH)
                        .flex()
                        .flex_col()
                        .gap(px(36.))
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
                        .child(drop_hint(cx)),
                ),
            )
    }
}

fn title_bar() -> impl IntoElement {
    div()
        .h(TITLE_BAR_HEIGHT)
        .w_full()
        .flex_none()
        .window_control_area(WindowControlArea::Drag)
}

/// The brand mark, decoded once and kept by GPUI's image cache.
static MARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../assets/brand/mark-128.png").to_vec(),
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

/// One quiet line: the whole window takes a dropped file. (Recent databases
/// join this screen once sqlview remembers them.)
fn drop_hint(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_sm()
        .text_color(theme.muted_foreground.opacity(0.75))
        .child(Icon::new(IconName::File).xsmall())
        .child("Or drop a SQLite file anywhere on this window")
}
