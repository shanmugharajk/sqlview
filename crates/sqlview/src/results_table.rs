//! The results grid: a virtualized table over a [`ResultSet`].

use gpui_kit::component::table::{Column as TableColumn, TableDelegate, TableState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::*;
use sqlview_driver::{Cell, TypeKind};

use crate::result_set::{ResultSet, display_text};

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
}

impl ResultsTable {
    /// Shows a new, empty result. Column widths are sized once its first rows arrive.
    pub fn reset(&mut self, result: ResultSet) {
        self.result = result;
        self.column_widths.clear();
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

    fn cell_text(&self, row: usize, column: usize, _: &App) -> String {
        display_text(self.result.cell(row, column))
    }
}
