//! The pill that names a tab's connection and says how it is.

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::database::connection::{Connection, State};

/// The home screen and sidebar show a dot only after a connection attempt.
pub(super) fn connection_dot(state: &State, cx: &App) -> Option<Div> {
    let theme = cx.theme();
    let color = match state {
        State::Open => theme.success,
        State::Connecting => theme.warning,
        State::Failed(_) => theme.danger,
        State::Closed => return None,
    };
    Some(div().flex_none().size(px(6.)).rounded_full().bg(color))
}

/// A tab shows its own session failures and flags read-only connections in amber.
pub fn connection_badge(
    connection: &Entity<Connection>,
    session_failed: bool,
    cx: &App,
) -> impl IntoElement + use<> {
    let connection = connection.read(cx);
    let read_only = connection.read_only();
    let theme = cx.theme();
    let dot = match (connection.state(), read_only) {
        _ if session_failed => theme.danger,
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
        .child(connection.description())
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
