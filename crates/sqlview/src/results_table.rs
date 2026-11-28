//! The results grid: a virtualized table over a [`ResultSet`].

use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{
    Column as TableColumn, TableDelegate, TableSelection, TableState,
};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::*;
use sqlview_driver::{Cell, TypeKind};

use crate::actions::CopyRow;
use crate::result_set::{ResultSet, copy_text, display_text};

/// Column width limits, and the rough width of one character in the grid's font.
const MIN_COLUMN_WIDTH: f32 = 64.;
const MAX_COLUMN_WIDTH: f32 = 360.;
const CHAR_WIDTH: f32 = 7.0;
/// Data reads best a little smaller than the interface around it.
const CELL_TEXT_SIZE: f32 = 12.;
const NULL_TEXT_SIZE: f32 = 10.5;

/// Digits of equal width, so numbers line up down a column.
static TABULAR_DIGITS: std::sync::LazyLock<FontFeatures> =
    std::sync::LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
const CELL_PADDING: f32 = 24.;
/// How many rows to sample when sizing columns.
const ROWS_SAMPLED_FOR_WIDTH: usize = 200;

/// Every result set a run returned, and which one the grid shows.
#[derive(Default)]
pub struct ResultsTable {
    results: Vec<ShownResult>,
    active: usize,
    /// Shown while a run has produced no result set yet.
    empty: ShownResult,
    /// The row the context menu was last opened on.
    context_menu_row: Option<usize>,
}

#[derive(Default)]
struct ShownResult {
    result: ResultSet,
    /// Sized once the first rows arrive; empty until then.
    column_widths: Vec<Pixels>,
}

impl ResultsTable {
    /// Forgets every result, ready for a new run.
    pub fn clear(&mut self) {
        self.results.clear();
        self.active = 0;
        self.context_menu_row = None;
    }

    /// Starts a new result set and shows it.
    pub fn start_result(&mut self, result: ResultSet) {
        self.results.push(ShownResult {
            result,
            column_widths: Vec::new(),
        });
        self.active = self.results.len() - 1;
        self.context_menu_row = None;
    }

    /// Adds rows to the newest result set. Returns whether the shown
    /// columns changed size, in which case the table needs a refresh.
    pub fn append(&mut self, batch: sqlview_driver::RowBatch) -> bool {
        let newest = self.results.len().saturating_sub(1);
        let Some(shown) = self.results.last_mut() else {
            return false;
        };
        shown.result.append(batch);
        if shown.column_widths.is_empty() && shown.result.row_count() > 0 {
            shown.column_widths = measure_column_widths(&shown.result);
            return newest == self.active;
        }
        false
    }

    /// Shows result set `index`.
    pub fn show(&mut self, index: usize) {
        if index < self.results.len() {
            self.active = index;
            self.context_menu_row = None;
        }
    }

    pub fn result_count(&self) -> usize {
        self.results.len()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    /// The row count of every result set, in order.
    pub fn row_counts(&self) -> Vec<usize> {
        self.results
            .iter()
            .map(|shown| shown.result.row_count())
            .collect()
    }

    /// The result set the grid shows.
    pub fn result(&self) -> &ResultSet {
        &self.shown().result
    }

    fn shown(&self) -> &ShownResult {
        self.results.get(self.active).unwrap_or(&self.empty)
    }

    /// The selection as text: a cell's value, a tab-separated row, or a
    /// column's values one per line.
    pub fn copy_selection(&self, selection: TableSelection) -> Option<String> {
        let result = self.result();
        match selection {
            TableSelection::None => None,
            TableSelection::Cell(row, column) => Some(copy_text(result.cell(row, column))),
            TableSelection::Row(row) => Some(self.row_text(row)),
            TableSelection::Column(column) => {
                let mut text = String::new();
                for row in 0..result.row_count() {
                    if row > 0 {
                        text.push('\n');
                    }
                    text.push_str(&copy_text(result.cell(row, column)));
                }
                Some(text)
            }
        }
    }

    /// The row the context menu was opened on, or else the selection's row,
    /// tab-separated. Using the context menu's row clears it.
    pub fn take_row_to_copy(&mut self, selection: TableSelection) -> Option<String> {
        let row = self.context_menu_row.take().or(match selection {
            TableSelection::Row(row) | TableSelection::Cell(row, _) => Some(row),
            _ => None,
        })?;
        Some(self.row_text(row))
    }

    fn row_text(&self, row: usize) -> String {
        let result = self.result();
        let mut text = String::new();
        for column in 0..result.columns.len() {
            if column > 0 {
                text.push('\t');
            }
            text.push_str(&copy_text(result.cell(row, column)));
        }
        text
    }
}

/// Widths that fit each column's header and its first rows, within limits.
fn measure_column_widths(result: &ResultSet) -> Vec<Pixels> {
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

impl TableDelegate for ResultsTable {
    fn columns_count(&self, _: &App) -> usize {
        self.result().columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.result().row_count()
    }

    fn column(&self, index: usize, _: &App) -> TableColumn {
        let shown = self.shown();
        let info = &shown.result.columns[index];
        let width = shown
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
        let result = self.result();
        let cell = result.cell(row, column);
        if cell == Cell::Null {
            return div()
                .text_size(px(NULL_TEXT_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground.opacity(0.7))
                .child("NULL");
        }
        // Structured values keep the monospace font; everything else reads as text.
        let structured = matches!(
            result.columns[column].kind,
            TypeKind::Json | TypeKind::Binary | TypeKind::Array
        );
        let text = div()
            .text_size(px(CELL_TEXT_SIZE))
            .truncate()
            .child(display_text(cell));
        if structured {
            text.font_family(theme.mono_font_family.clone())
        } else {
            text.font_features(TABULAR_DIGITS.clone())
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
        menu.menu("Copy Row", Box::new(CopyRow))
    }

    fn cell_text(&self, row: usize, column: usize, _: &App) -> String {
        display_text(self.result().cell(row, column))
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
        table.start_result(result);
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
    fn copy_row_prefers_the_context_menu_row_once() {
        let mut table = table();
        assert_eq!(
            table
                .take_row_to_copy(TableSelection::Cell(0, 0))
                .as_deref(),
            Some("1\tfirst")
        );
        table.context_menu_row = Some(1);
        assert_eq!(
            table
                .take_row_to_copy(TableSelection::Cell(0, 0))
                .as_deref(),
            Some("2\t")
        );
        assert_eq!(
            table
                .take_row_to_copy(TableSelection::Cell(0, 0))
                .as_deref(),
            Some("1\tfirst")
        );
    }
}

#[cfg(test)]
mod switching_tests {
    use sqlview_driver::{Column, RowBatch, TypeKind};

    use super::ResultsTable;
    use crate::result_set::ResultSet;

    fn result_with_rows(rows: i64) -> (ResultSet, RowBatch) {
        let column = Column {
            name: "n".into(),
            type_name: String::new(),
            kind: TypeKind::Numeric,
        };
        let mut batch = RowBatch::new(1);
        for n in 0..rows {
            batch.push_row().int(n);
        }
        (ResultSet::new(vec![column]), batch)
    }

    #[test]
    fn keeps_every_result_and_switches_between_them() {
        let mut table = ResultsTable::default();
        for rows in [2, 5] {
            let (result, batch) = result_with_rows(rows);
            table.start_result(result);
            table.append(batch);
        }
        assert_eq!(table.row_counts(), [2, 5]);
        assert_eq!(table.active_index(), 1, "the newest result shows");
        table.show(0);
        assert_eq!(table.result().row_count(), 2);
        table.clear();
        assert_eq!(table.result_count(), 0);
        assert_eq!(table.result().row_count(), 0);
    }
}
