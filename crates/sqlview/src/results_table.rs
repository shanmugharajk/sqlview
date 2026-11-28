//! The results grid: a virtualized table over a [`ResultSet`].

use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{
    Column as TableColumn, TableDelegate, TableSelection, TableState,
};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::*;
use sqlview_driver::{Cell, TypeKind};

use crate::actions::{CopyRow, CopySelection};
use crate::result_set::{ResultSet, copy_text, display_text};

/// Column width limits, and the rough width of one character in the grid's mono font.
const MIN_COLUMN_WIDTH: f32 = 64.;
const MAX_COLUMN_WIDTH: f32 = 360.;
const CHAR_WIDTH: f32 = 8.0;
const CELL_PADDING: f32 = 24.;
/// How many rows to sample when sizing columns.
const ROWS_SAMPLED_FOR_WIDTH: usize = 200;

#[derive(Default)]
pub struct ResultsTable {
    result: ResultSet,
    column_widths: Vec<Pixels>,
    /// The row the context menu was last opened on.
    context_menu_row: Option<usize>,
}

impl ResultsTable {
    /// Shows a new, empty result. Column widths are sized once its first rows arrive.
    pub fn reset(&mut self, result: ResultSet) {
        self.result = result;
        self.column_widths.clear();
        self.context_menu_row = None;
    }

    /// Adds rows to the result being shown. Returns whether the columns
    /// changed size, in which case the table needs a refresh.
    pub fn append(&mut self, batch: sqlview_driver::RowBatch) -> bool {
        self.result.append(batch);
        if self.column_widths.is_empty() && self.result.row_count() > 0 {
            self.column_widths = self.measure_column_widths();
            return true;
        }
        false
    }

    pub fn result(&self) -> &ResultSet {
        &self.result
    }

    /// The selection as text: a cell's value, a tab-separated row, or a
    /// column's values one per line.
    pub fn copy_selection(&self, selection: TableSelection) -> Option<String> {
        let result = &self.result;
        match selection {
            TableSelection::None => None,
            TableSelection::Cell(row, column) => Some(copy_text(result.cell(row, column))),
            TableSelection::Row(row) => Some(self.row_text(row)),
            TableSelection::Column(column) => Some(
                (0..result.row_count())
                    .map(|row| copy_text(result.cell(row, column)))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        }
    }

    /// The context menu's row, or else the selection's row, tab-separated.
    pub fn copy_row(&self, selection: TableSelection) -> Option<String> {
        let row = self.context_menu_row.or(match selection {
            TableSelection::Row(row) | TableSelection::Cell(row, _) => Some(row),
            _ => None,
        })?;
        Some(self.row_text(row))
    }

    fn row_text(&self, row: usize) -> String {
        (0..self.result.columns.len())
            .map(|column| copy_text(self.result.cell(row, column)))
            .collect::<Vec<_>>()
            .join("\t")
    }

    /// Widths that fit each column's header and its first rows, within limits.
    fn measure_column_widths(&self) -> Vec<Pixels> {
        let rows = self.result.row_count().min(ROWS_SAMPLED_FOR_WIDTH);
        self.result
            .columns
            .iter()
            .enumerate()
            .map(|(column, info)| {
                let widest_value = (0..rows)
                    .map(|row| display_text(self.result.cell(row, column)).chars().count())
                    .max()
                    .unwrap_or(0);
                let chars = widest_value.max(info.name.chars().count());
                let width = chars as f32 * CHAR_WIDTH + CELL_PADDING;
                px(width.clamp(MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH))
            })
            .collect()
    }
}

impl TableDelegate for ResultsTable {
    fn columns_count(&self, _: &App) -> usize {
        self.result.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.result.row_count()
    }

    fn column(&self, index: usize, _: &App) -> TableColumn {
        let info = &self.result.columns[index];
        let width = self
            .column_widths
            .get(index)
            .copied()
            .unwrap_or(px(MIN_COLUMN_WIDTH * 2.));
        let column =
            TableColumn::new(SharedString::from(index.to_string()), info.name.clone()).width(width);
        if info.kind == TypeKind::Numeric {
            column.text_right()
        } else {
            column
        }
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let cell = self.result.cell(row, column);
        let text = div()
            .font_family(theme.mono_font_family.clone())
            .text_size(theme.mono_font_size)
            .truncate()
            .child(display_text(cell));
        if cell == Cell::Null {
            text.text_color(theme.muted_foreground).italic()
        } else {
            text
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
        menu.menu("Copy", Box::new(CopySelection))
            .menu("Copy Row", Box::new(CopyRow))
    }

    fn cell_text(&self, row: usize, column: usize, _: &App) -> String {
        display_text(self.result.cell(row, column))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::table::TableSelection;
    use sqlview_driver::{Column, RowBatch, TypeKind};

    use super::ResultsTable;
    use crate::result_set::ResultSet;

    fn table() -> ResultsTable {
        let column = |name: &str| Column {
            name: name.into(),
            type_name: String::new(),
            kind: TypeKind::Other,
        };
        let mut result = ResultSet::new(vec![column("id"), column("note")]);
        let mut batch = RowBatch::new(2);
        batch.push_row().int(1).text("first");
        batch.push_row().int(2).null();
        result.append(batch);
        let mut table = ResultsTable::default();
        table.reset(result);
        table
    }

    #[test]
    fn copies_cells_rows_and_columns() {
        let table = table();
        let copy = |selection| table.copy_selection(selection);
        assert_eq!(copy(TableSelection::Cell(0, 1)).as_deref(), Some("first"));
        assert_eq!(copy(TableSelection::Row(1)).as_deref(), Some("2\t"));
        assert_eq!(copy(TableSelection::Column(0)).as_deref(), Some("1\n2"));
        assert_eq!(copy(TableSelection::None), None);
    }

    #[test]
    fn copy_row_prefers_the_context_menu_row() {
        let mut table = table();
        assert_eq!(
            table.copy_row(TableSelection::Cell(0, 0)).as_deref(),
            Some("1\tfirst")
        );
        table.context_menu_row = Some(1);
        assert_eq!(
            table.copy_row(TableSelection::Cell(0, 0)).as_deref(),
            Some("2\t")
        );
    }
}
