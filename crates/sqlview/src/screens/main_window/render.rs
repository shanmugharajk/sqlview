//! Drawing the main window: the tab strip in the title bar, then the sidebar
//! beside the tab showing, or else the welcome screen or the Postgres form.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{MainWindow, SIDEBAR_WIDTH, TAB_STRIP_HEIGHT, TRAFFIC_LIGHTS_WIDTH, Tab, TabView};
use crate::shell::actions::NewTab;

impl MainWindow {
    /// The title bar: the traffic lights, then one tab per Untitled-N, then +.
    fn render_tab_strip(&self, cx: &mut Context<Self>) -> Div {
        // Worked out once per frame, not once per tab.
        let first_connection = self.tabs.first().map(|tab| tab.connection(cx));
        let one_connection = self
            .tabs
            .iter()
            .all(|tab| Some(tab.connection(cx)) == first_connection);
        let tabs: Vec<Stateful<Div>> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| self.render_tab(index, tab, one_connection, cx))
            .collect();
        let has_connections = !self.connections.read(cx).is_empty();
        let theme = cx.theme();
        div()
            .h(TAB_STRIP_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(TRAFFIC_LIGHTS_WIDTH)
            .pr(px(10.))
            .bg(theme.sidebar)
            // An empty strip (the welcome screen) needs no line under it.
            .when(has_connections, |strip| {
                strip.border_b_1().border_color(theme.border)
            })
            .window_control_area(WindowControlArea::Drag)
            .children(tabs)
            .when(has_connections, |strip| {
                strip.child(
                    Button::new("new-tab")
                        .icon(IconName::Plus)
                        .ghost()
                        .xsmall()
                        .tooltip_with_action("New Tab", &NewTab, None)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.new_tab(&NewTab, window, cx)),
                        ),
                )
            })
    }

    fn render_tab(
        &self,
        index: usize,
        tab: &Tab,
        one_connection: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_active = index == self.active && self.postgres_form.is_none();
        // The connection's name only says something when tabs are on different ones.
        let connection_name = (!one_connection).then(|| tab.connection(cx).read(cx).name());
        let title = tab.title(cx);
        let dirty = tab.document().is_some_and(|document| document.dirty);
        let table_icon = matches!(tab.view, TabView::Table(_)).then(|| {
            Icon::default()
                .path(crate::shell::assets::icon::TABLE)
                .xsmall()
                .flex_none()
        });
        let theme = cx.theme();
        // The close button shows on the tab showing and on hover. A tab with
        // unsaved changes shows a dot in its place instead, as editors do.
        let close = Button::new(("close-tab", index))
            .icon(IconName::Close)
            .ghost()
            .xsmall()
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close_tab(index, window, cx)
            }));
        let slot = div()
            .flex_none()
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center();
        let close_slot = if dirty {
            slot.child(
                div()
                    .group_hover("tab", |style| style.invisible())
                    .size(px(7.))
                    .rounded_full()
                    .bg(theme.foreground.opacity(0.6)),
            )
            .child(
                div()
                    .absolute()
                    .invisible()
                    .group_hover("tab", |style| style.visible())
                    .child(close),
            )
        } else {
            slot.child(
                div()
                    .when(!is_active, |button| {
                        button
                            .invisible()
                            .group_hover("tab", |style| style.visible())
                    })
                    .child(close),
            )
        };
        div()
            .id(("tab", index))
            .group("tab")
            .h(px(28.))
            .min_w(px(0.))
            .max_w(px(220.))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(10.))
            .pr(px(4.))
            .rounded(theme.radius)
            .text_sm()
            .when(is_active, |tab| {
                tab.bg(theme.background).text_color(theme.foreground)
            })
            .when(!is_active, |tab| {
                tab.text_color(theme.muted_foreground)
                    .hover(|style| style.bg(theme.background.opacity(0.5)))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
            .children(table_icon)
            .child(div().flex_none().child(title))
            .children(connection_name.map(|name| {
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(name)
            }))
            .child(close_slot)
    }

    /// What shows beside the sidebar: the tab showing, or a hint.
    fn render_tab_area(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(tab) = self.tabs.get(self.active) {
            return tab.element();
        }
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child("Pick a connection on the left to open a tab on it.")
            .into_any_element()
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_strip = self.render_tab_strip(cx);
        let content: AnyElement = if let Some((form, _)) = &self.postgres_form {
            form.clone().into_any_element()
        } else if self.connections.read(cx).is_empty() {
            self.welcome.clone().into_any_element()
        } else {
            let tab_area = self.render_tab_area(cx);
            div()
                .size_full()
                .flex()
                .child(
                    div().w(SIDEBAR_WIDTH).flex_none().h_full().child(
                        self.sidebar
                            .clone()
                            .cached(StyleRefinement::default().size_full()),
                    ),
                )
                .child(div().flex_1().min_w_0().h_full().child(tab_area))
                .into_any_element()
        };
        let holds_focus = self.tabs.is_empty() && self.postgres_form.is_none();
        let theme = cx.theme();
        let drop_highlight = theme.drop_target;
        div()
            // Only screens with no field of their own hold focus at the root;
            // elsewhere a click must never pull focus off the editor.
            .when(holds_focus, |root| root.track_focus(&self.focus_handle))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .flex()
            .flex_col()
            .on_action(cx.listener(Self::open_sqlite_file))
            .on_action(cx.listener(Self::show_postgres_form))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_active_tab))
            .on_action(cx.listener(Self::reopen_closed_tab))
            .on_action(cx.listener(Self::save_file))
            .on_action(cx.listener(Self::open_folder))
            .on_action(cx.listener(Self::save_file_as))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_drop(cx.listener(Self::open_dropped_paths))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_highlight))
            .child(tab_strip)
            .child(div().flex_1().min_h_0().child(content))
    }
}
