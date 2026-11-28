//! The sidebar: the database's tables and views, each expandable to its columns.
//!
//! It's its own view so it only re-renders when the schema or its own state
//! changes, not on every keystroke or every batch of rows.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::TestSupportExt;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{Relation, RelationKind, Schema};

const TITLE_BAR_HEIGHT: Pixels = px(40.);

pub struct Sidebar {
    name: SharedString,
    status: Status,
    schema: Option<Arc<Schema>>,
    /// Relations showing their columns, as (namespace name, relation name),
    /// so they stay open when the schema reloads.
    expanded: HashSet<(String, String)>,
}

enum Status {
    Connecting,
    Ready,
    Failed(String),
}

/// The user picked a relation: the indexes of its namespace and of the
/// relation within it, in the schema the sidebar was showing.
pub struct OpenRelation {
    pub namespace: usize,
    pub relation: usize,
}

impl EventEmitter<OpenRelation> for Sidebar {}

impl Sidebar {
    pub fn new(name: SharedString) -> Self {
        Self {
            name,
            status: Status::Connecting,
            schema: None,
            expanded: HashSet::new(),
        }
    }

    pub fn show_schema(&mut self, schema: Arc<Schema>, cx: &mut Context<Self>) {
        self.schema = Some(schema);
        self.status = Status::Ready;
        cx.notify();
    }

    pub fn show_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.status = Status::Failed(message);
        cx.notify();
    }

    fn toggle_expanded(&mut self, namespace: usize, relation: usize, cx: &mut Context<Self>) {
        let Some(schema) = &self.schema else { return };
        let namespace = &schema.namespaces[namespace];
        let key = (
            namespace.name.clone(),
            namespace.relations[relation].name.clone(),
        );
        if !self.expanded.remove(&key) {
            self.expanded.insert(key);
        }
        cx.notify();
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.schema.is_some() {
            crate::trace::tables_rendered(window);
        }
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                div()
                    .h(TITLE_BAR_HEIGHT)
                    .flex_none()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .px(px(16.))
                    .pb(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Icon::default()
                            .path(crate::assets::icon::DATABASE)
                            .small()
                            .text_color(theme.primary),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(self.name.clone()),
                    ),
            )
            .child(
                div()
                    .id("sidebar-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .pb(px(12.))
                    .children(self.render_contents(cx)),
            )
    }
}

impl Sidebar {
    fn render_contents(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let schema = match (&self.status, &self.schema) {
            (Status::Failed(message), _) => {
                return vec![note(message.clone(), cx.theme().danger).into_any_element()];
            }
            (Status::Connecting, _) | (Status::Ready, None) => {
                return vec![
                    note("Connecting…".into(), cx.theme().muted_foreground).into_any_element(),
                ];
            }
            (Status::Ready, Some(schema)) => schema.clone(),
        };

        let mut elements = Vec::new();
        let show_namespace = schema.namespaces.len() > 1;
        for (namespace_index, namespace) in schema.namespaces.iter().enumerate() {
            for (heading, kinds) in [
                ("Tables", &[RelationKind::Table][..]),
                (
                    "Views",
                    &[RelationKind::View, RelationKind::MaterializedView][..],
                ),
            ] {
                let mut relations = namespace
                    .relations
                    .iter()
                    .enumerate()
                    .filter(|(_, relation)| kinds.contains(&relation.kind))
                    .peekable();
                if relations.peek().is_none() {
                    continue;
                }
                let heading = if show_namespace {
                    format!("{} · {heading}", namespace.name)
                } else {
                    heading.to_string()
                };
                elements.push(section_heading(heading, cx).into_any_element());
                for (relation_index, relation) in relations {
                    let expanded = self
                        .expanded
                        .contains(&(namespace.name.clone(), relation.name.clone()));
                    elements.push(
                        self.render_relation(
                            &namespace.name,
                            namespace_index,
                            relation_index,
                            relation,
                            expanded,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
            }
        }
        elements
    }

    fn render_relation(
        &self,
        namespace_name: &str,
        namespace: usize,
        relation_index: usize,
        relation: &Relation,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (hover, muted) = (theme.list_hover, theme.muted_foreground);
        // Debug formatting quotes both names, so no two relations share an id.
        let id = format!("{namespace_name:?}.{:?}", relation.name);
        let icon = if relation.kind == RelationKind::Table {
            crate::assets::icon::TABLE
        } else {
            crate::assets::icon::VIEW
        };
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };

        let row = div()
            .id(SharedString::from(format!("relation:{id}")))
            .flex()
            .items_center()
            .gap(px(6.))
            .pr(px(8.))
            .py(px(4.))
            .rounded(theme.radius)
            .text_sm()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(OpenRelation {
                    namespace,
                    relation: relation_index,
                });
            }))
            .test_support()
            .child(
                div()
                    .id(SharedString::from(format!("expand:{id}")))
                    .p(px(2.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_expanded(namespace, relation_index, cx);
                    }))
                    .test_support()
                    .child(Icon::new(chevron).xsmall().text_color(muted)),
            )
            .child(Icon::default().path(icon).xsmall().text_color(muted))
            .child(div().truncate().child(relation.name.clone()));

        div().flex().flex_col().child(row).when(expanded, |list| {
            list.children(relation.columns.iter().map(|column| {
                let is_key = relation.primary_key.contains(&column.name);
                let is_reference = relation
                    .foreign_keys
                    .iter()
                    .any(|key| key.columns.contains(&column.name));
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(46.))
                    .pr(px(8.))
                    .py(px(2.))
                    .text_xs()
                    .child(div().truncate().child(column.name.clone()))
                    .when(is_key, |line| line.child(key_badge("PK", cx)))
                    .when(is_reference, |line| line.child(key_badge("FK", cx)))
                    .child(
                        div()
                            .ml_auto()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(11.))
                            .text_color(muted.opacity(0.75))
                            .child(column.type_name.to_lowercase()),
                    )
            }))
        })
    }
}

/// A small tag next to a key column: teal for a primary key, violet for a
/// foreign key, the brand's two outer colours.
fn key_badge(label: &'static str, cx: &App) -> impl IntoElement {
    let dark = cx.theme().mode.is_dark();
    let color = match (label, dark) {
        ("PK", true) => rgb(0x4FE3C1),
        ("PK", false) => rgb(0x0E9F85),
        (_, true) => rgb(0xB39DFF),
        (_, false) => rgb(0x6B46D9),
    };
    let color: Hsla = color.into();
    div()
        .flex_none()
        .h(px(14.))
        .px(px(4.))
        .flex()
        .items_center()
        .rounded(px(3.))
        .bg(color.opacity(0.13))
        .text_color(color)
        .text_size(px(9.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn section_heading(text: String, cx: &App) -> impl IntoElement {
    div()
        .px(px(8.))
        .pt(px(12.))
        .pb(px(4.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground.opacity(0.8))
        .child(text.to_uppercase())
}

fn note(text: String, color: Hsla) -> impl IntoElement {
    div().px(px(8.)).text_sm().text_color(color).child(text)
}
