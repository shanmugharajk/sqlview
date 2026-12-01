//! The pill that names a tab's connection and says how it is.

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::database::connection::{Connection, State};

/// A pill naming `connection`: a dot that says how it is, the same as the
/// sidebar's (green open, amber read-only or connecting, red failed, grey
/// closed), its name, and a read-only tag when it is. `session_failed` is
/// for a tab that couldn't open its own session, whatever the connection says.
pub fn connection_badge(
    connection: &Entity<Connection>,
    session_failed: bool,
    cx: &App,
) -> impl IntoElement + use<> {
    let (description, read_only, state) = {
        let connection = connection.read(cx);
        (
            connection.description(),
            connection.read_only(),
            connection.state().clone(),
        )
    };
    let theme = cx.theme();
    let dot = match (state, read_only) {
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
