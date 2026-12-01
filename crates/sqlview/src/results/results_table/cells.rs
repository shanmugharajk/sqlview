//! The grid's side of the table component: its columns, what each cell
//! shows, how that's drawn, and the menu on a row.

use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column as TableColumn, TableDelegate, TableState};
use gpui_kit::component::theme::{ActiveTheme, Theme};
use gpui_kit::*;
use sqlview_driver::{Cell, TypeKind};
use sqlview_sql::row_edits::Value;

use crate::results::grid_edits::{Shown, value_text};
use crate::results::result_set::{ResultSet, display_text};
use crate::shell::actions::{CopyRow, DeleteRow, SetNull, ShowRow};

use super::ResultsTable;

/// Column width limits, and the rough width of one character in the grid's font.
const MIN_COLUMN_WIDTH: f32 = 64.;
const MAX_COLUMN_WIDTH: f32 = 360.;
const CHAR_WIDTH: f32 = 7.0;
const CELL_PADDING: f32 = 24.;
/// How many rows to sample when sizing columns.
const ROWS_SAMPLED_FOR_WIDTH: usize = 200;
/// Data reads best a little smaller than the interface around it.
const CELL_TEXT_SIZE: f32 = 12.;
const NULL_TEXT_SIZE: f32 = 10.5;

/// Digits of equal width, so numbers line up down a column.
static TABULAR_DIGITS: std::sync::LazyLock<FontFeatures> =
    std::sync::LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));

/// What a cell of the grid shows, before it's styled.
enum CellContent<'a> {
    /// The field it's being typed in.
    Typing(Entity<InputState>),
    /// A value staged over the database's: amber.
    Changed(Value),
    /// A value typed into a new row: green.
    NewValue(Value),
    /// A new row's cell left to its column's default.
    Default,
    /// The database's value in a row marked to be deleted: struck through.
    Deleted(Cell<'a>),
    /// The database's value, untouched.
    Original(Cell<'a>),
}

impl ResultsTable {
    fn content(&self, row: usize, column: usize) -> CellContent<'_> {
        if let Some(editing) = &self.editing
            && (editing.row, editing.column) == (row, column)
        {
            return CellContent::Typing(editing.input.clone());
        }
        match self.staged(row, column) {
            Shown::Changed(value) => CellContent::Changed(value),
            Shown::New(Some(value)) => CellContent::NewValue(value),
            Shown::New(None) => CellContent::Default,
            Shown::Original if self.is_deleted_row(row) => {
                CellContent::Deleted(self.cell(row, column))
            }
            Shown::Original => CellContent::Original(self.cell(row, column)),
        }
    }
}

impl TableDelegate for ResultsTable {
    fn columns_count(&self, _: &App) -> usize {
        self.result().columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.row_count_with_edits()
    }

    fn column(&self, index: usize, _: &App) -> TableColumn {
        let shown = self.shown();
        let info = &shown.result.columns[index];
        let width = shown
            .column_widths
            .get(index)
            .copied()
            .unwrap_or(px(MIN_COLUMN_WIDTH * 2.));
        let column = TableColumn::new(SharedString::from(index.to_string()), info.name.clone())
            .width(width)
            .sort(self.header_arrow(index));
        if info.kind == TypeKind::Numeric {
            column.text_right()
        } else {
            column
        }
    }

    fn perform_sort(
        &mut self,
        column: usize,
        sort: gpui_kit::component::table::ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.header_clicked(column, sort, cx);
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        match self.content(row, column) {
            CellContent::Typing(input) => div()
                .key_context("CellEditor")
                .child(Input::new(&input).xsmall().appearance(false))
                .into_any_element(),
            CellContent::Changed(value) => edited_cell(value, theme.warning),
            CellContent::NewValue(value) => edited_cell(value, theme.success),
            CellContent::Default => muted_cell("DEFAULT", theme),
            CellContent::Deleted(cell) => div()
                .text_size(px(CELL_TEXT_SIZE))
                .truncate()
                .line_through()
                .text_color(theme.danger.opacity(0.8))
                .child(display_text(cell))
                .into_any_element(),
            CellContent::Original(Cell::Null) => muted_cell("NULL", theme),
            CellContent::Original(cell) => {
                let kind = self.result().columns[column].kind;
                value_cell(cell, kind, theme)
            }
        }
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        self.context_menu_row = Some(row);
        let menu = menu
            .menu("Show Row", Box::new(ShowRow))
            .menu("Copy Row", Box::new(CopyRow));
        if self.edits.is_some() {
            menu.separator()
                .menu("Set to NULL", Box::new(SetNull))
                .menu("Delete Row", Box::new(DeleteRow))
        } else {
            menu
        }
    }

    fn cell_text(&self, row: usize, column: usize, _: &App) -> String {
        display_text(self.cell(row, column))
    }
}

/// A value as the database has it. Structured values keep the monospace
/// font; everything else reads as text, its digits lined up.
fn value_cell(cell: Cell<'_>, kind: TypeKind, theme: &Theme) -> AnyElement {
    let structured = matches!(kind, TypeKind::Json | TypeKind::Binary | TypeKind::Array);
    let text = div()
        .text_size(px(CELL_TEXT_SIZE))
        .truncate()
        .child(display_text(cell));
    if structured {
        text.font_family(theme.mono_font_family.clone())
            .into_any_element()
    } else {
        text.font_features(TABULAR_DIGITS.clone())
            .into_any_element()
    }
}

/// A cell whose value was edited, in `color`.
fn edited_cell(value: Value, color: Hsla) -> AnyElement {
    match value_text(&value) {
        // A NULL staged by an edit is tinted too, unlike one already there.
        None => div()
            .text_size(px(NULL_TEXT_SIZE))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color.opacity(0.8))
            .child("NULL")
            .into_any_element(),
        Some(text) => div()
            .text_size(px(CELL_TEXT_SIZE))
            .truncate()
            .text_color(color)
            .child(text)
            .into_any_element(),
    }
}

/// NULL or DEFAULT, small and quiet.
fn muted_cell(label: &'static str, theme: &Theme) -> AnyElement {
    div()
        .text_size(px(NULL_TEXT_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground.opacity(0.7))
        .child(label)
        .into_any_element()
}

/// Widths that fit each column's header and its first rows, within limits.
pub(super) fn measure_column_widths(result: &ResultSet) -> Vec<Pixels> {
    let rows = result.row_count().min(ROWS_SAMPLED_FOR_WIDTH);
    result
        .columns
        .iter()
        .enumerate()
        .map(|(column, info)| {
            let widest_value = (0..rows)
                .map(|row| display_text(result.cell(row, column)).chars().count())
                .max()
                .unwrap_or(0);
            let chars = widest_value.max(info.name.chars().count());
            let width = chars as f32 * CHAR_WIDTH + CELL_PADDING;
            px(width.clamp(MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH))
        })
        .collect()
}
