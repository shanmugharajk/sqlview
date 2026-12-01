//! The row panel: one row of the grid as a form beside it, a field per
//! column. It shows values the grid has to cut short (long text, JSON,
//! line breaks) in full, and in a table's tab each field edits its cell:
//! what's typed is staged with the grid's other edits, to commit together.

use gpui_kit::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::TypeKind;
use sqlview_sql::row_edits::Value;

use super::ResultsPane;
use crate::results::grid_edits::{Shown, typed_value, value_of, value_text};
use crate::results::result_set::copy_text;
use crate::results::results_table::ResultsTable;
use crate::shell::actions::ShowRow;

const PANEL_WIDTH: Pixels = px(340.);
/// A field grows with its text up to this many lines, then scrolls.
const FIELD_MAX_LINES: usize = 10;

/// The row showing in the panel, and its fields.
pub(super) struct RowPanel {
    row: usize,
    fields: Vec<Field>,
}

/// One column's field.
struct Field {
    column: usize,
    input: Entity<TextareaState>,
    /// The text the field started with, and the value behind it: typing
    /// the same text back restores that value exactly (a NULL stays NULL).
    opened_with: String,
    opened: Opened,
    /// Whether typing in it stages an edit.
    editable: bool,
    _typing: Subscription,
}

/// What a field's cell held when the panel showed it.
#[derive(Clone)]
enum Opened {
    /// What the database has.
    Original,
    /// A value staged earlier.
    Staged(Value),
    /// A new row's cell left to the column's default.
    Default,
}

impl ResultsPane {
    /// Space in the grid, or Show Row in its menu: opens the panel on the
    /// row the menu or the selection points at, or closes it.
    pub(super) fn toggle_row_panel(
        &mut self,
        _: &ShowRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.grid.update(cx, |table, _| {
            let selection = table.selection();
            table.delegate_mut().take_menu_row(selection)
        });
        match (target, &self.row_panel) {
            (Some(row), Some(panel)) if panel.row != row => self.show_row(row, window, cx),
            (_, Some(_)) => self.close_row_panel(cx),
            (Some(row), None) => self.show_row(row, window, cx),
            (None, None) => {}
        }
    }

    pub(super) fn close_row_panel(&mut self, cx: &mut Context<Self>) {
        self.row_panel = None;
        cx.notify();
    }

    /// The row the panel shows, while it's open.
    pub(super) fn panel_row(&self) -> Option<usize> {
        self.row_panel.as_ref().map(|panel| panel.row)
    }

    /// Shows `row` in the panel, with its staged edits applied.
    pub fn show_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let committing = self.committing;
        let cells: Vec<(String, Opened, bool)> = {
            let table = self.grid.read(cx).delegate();
            let columns = 0..table.result().columns.len();
            columns
                .map(|column| {
                    let (text, opened) = opened_cell(table, row, column);
                    let editable = table.edits().is_some()
                        && !committing
                        && table.result().columns[column].kind != TypeKind::Binary;
                    (text, opened, editable)
                })
                .collect()
        };
        let fields = cells
            .into_iter()
            .enumerate()
            .map(|(column, (text, opened, editable))| {
                let placeholder = match opened {
                    Opened::Default => "DEFAULT",
                    _ if text.is_empty() => "NULL",
                    _ => "",
                };
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, FIELD_MAX_LINES)
                        .placeholder(placeholder)
                        .default_value(text.clone())
                });
                let typing = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.stage_field(column, cx);
                    }
                });
                Field {
                    column,
                    input,
                    opened_with: text,
                    opened,
                    editable,
                    _typing: typing,
                }
            })
            .collect();
        self.row_panel = Some(RowPanel { row, fields });
        cx.notify();
    }

    /// Shows the panel's row again, after its cells changed some other way
    /// (typed in the grid, discarded).
    pub(super) fn refresh_row_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = {
            let table = self.grid.read(cx).delegate();
            table.row_count_with_edits()
        };
        match self.panel_row() {
            Some(row) if row < rows => self.show_row(row, window, cx),
            Some(_) => self.close_row_panel(cx),
            None => {}
        }
    }

    /// Stages what field `column` holds now. Its starting text typed back
    /// puts the cell back exactly as the panel found it.
    fn stage_field(&mut self, column: usize, cx: &mut Context<Self>) {
        let Some(panel) = &self.row_panel else {
            return;
        };
        let Some(field) = panel.fields.get(column) else {
            return;
        };
        if !field.editable {
            return;
        }
        let row = panel.row;
        let text = field.input.read(cx).value().to_string();
        let restored = (text == field.opened_with).then(|| field.opened.clone());
        self.grid.update(cx, |table, cx| {
            let Some((edits, result)) = table.delegate_mut().edits_mut() else {
                return;
            };
            let original = || value_of(result.cell(row, column));
            match restored {
                Some(Opened::Original) => edits.set(result, row, column, original()),
                Some(Opened::Staged(value)) => edits.set(result, row, column, value),
                Some(Opened::Default) => edits.leave_to_default(result, row, column),
                None if edits.is_new(result, row) => {
                    edits.set(result, row, column, Value::Text(text))
                }
                None => edits.set(result, row, column, typed_value(&text, &original())),
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Sets field `column`'s cell to NULL.
    fn set_field_null(&mut self, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.panel_row() else {
            return;
        };
        self.grid.update(cx, |table, cx| {
            if let Some((edits, result)) = table.delegate_mut().edits_mut() {
                edits.set(result, row, column, Value::Null);
            }
            cx.notify();
        });
        self.show_row(row, window, cx);
    }

    /// Shows the row above (`-1`) or below (`1`), selecting it in the grid.
    fn step_row(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.panel_row() else {
            return;
        };
        let rows = self.grid.read(cx).delegate().row_count_with_edits();
        let Some(next) = row.checked_add_signed(by).filter(|next| *next < rows) else {
            return;
        };
        self.grid.update(cx, |table, cx| {
            let column = table.selected_cell().map_or(0, |(_, column)| column);
            table.set_selected_cell(next, column, cx);
            table.scroll_to_row(next, cx);
        });
        self.show_row(next, window, cx);
    }

    pub(super) fn render_row_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let panel = self.row_panel.as_ref()?;
        let table = self.grid.read(cx).delegate();
        let rows = table.row_count_with_edits();
        let is_new = panel.row >= table.result().row_count();
        let is_deleted = table
            .edits()
            .is_some_and(|edits| edits.is_deleted(panel.row));
        let title = if is_new {
            "New row".to_string()
        } else {
            format!("Row {}", panel.row + 1)
        };
        let fields: Vec<AnyElement> = panel
            .fields
            .iter()
            .map(|field| self.render_field(field, cx))
            .collect();
        let theme = cx.theme();
        let step = |id: &'static str, glyph: IconName, by: isize, enabled: bool| {
            Button::new(id)
                .icon(glyph)
                .ghost()
                .xsmall()
                .disabled(!enabled)
                .on_click(cx.listener(move |this, _, window, cx| this.step_row(by, window, cx)))
        };
        Some(
            div()
                .w(PANEL_WIDTH)
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .h(px(34.))
                        .pl(px(12.))
                        .pr(px(6.))
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .child(step("previous-row", IconName::ChevronUp, -1, panel.row > 0))
                        .child(step(
                            "next-row",
                            IconName::ChevronDown,
                            1,
                            panel.row + 1 < rows,
                        ))
                        .child(
                            Button::new("close-row-panel")
                                .icon(IconName::Close)
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(|this, _, _, cx| this.close_row_panel(cx))),
                        ),
                )
                .when(is_deleted, |panel| {
                    panel.child(
                        div()
                            .flex_none()
                            .px(px(12.))
                            .py(px(6.))
                            .text_xs()
                            .text_color(theme.danger)
                            .child("Marked to be deleted."),
                    )
                })
                .child(
                    div()
                        .id("row-fields")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .children(fields),
                ),
        )
    }

    /// A column's name and type over its value, which edits the cell when
    /// the grid can be edited and is otherwise only read and copied.
    fn render_field(&self, field: &Field, cx: &mut Context<Self>) -> AnyElement {
        let column = field.column;
        let (name, type_name) = {
            let info = &self.grid.read(cx).delegate().result().columns[column];
            (info.name.clone(), info.type_name.to_lowercase())
        };
        let theme = cx.theme();
        let set_null = Button::new(("field-null", column))
            .label("NULL")
            .ghost()
            .xsmall()
            .text_color(theme.muted_foreground)
            .tooltip("Set to NULL")
            .on_click(
                cx.listener(move |this, _, window, cx| this.set_field_null(column, window, cx)),
            );
        let input = field.input.clone();
        div()
            .id(("row-field", column))
            .group("row-field")
            .flex()
            .flex_col()
            .gap(px(4.))
            // A click on the label puts the cursor in its field too.
            .on_click(move |_, window, cx| input.update(cx, |input, cx| input.focus(window, cx)))
            .test_support()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(18.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground.opacity(0.75))
                            .child(type_name),
                    )
                    .child(div().flex_1())
                    .when(field.editable, |label| {
                        label.child(
                            div()
                                .invisible()
                                .group_hover("row-field", |style| style.visible())
                                .child(set_null),
                        )
                    }),
            )
            .child(
                Textarea::new(&field.input)
                    .small()
                    .readonly(!field.editable),
            )
            .into_any_element()
    }
}

/// The text field `column` of `row` starts with, and the value behind it.
fn opened_cell(table: &ResultsTable, row: usize, column: usize) -> (String, Opened) {
    let result = table.result();
    let shown = match table.edits() {
        Some(edits) => edits.shown(result, row, column),
        None => Shown::Original,
    };
    match shown {
        Shown::Original => (copy_text(result.cell(row, column)), Opened::Original),
        Shown::Changed(value) | Shown::New(Some(value)) => {
            let text = value_text(&value).unwrap_or_default();
            (text, Opened::Staged(value))
        }
        Shown::New(None) => (String::new(), Opened::Default),
    }
}
