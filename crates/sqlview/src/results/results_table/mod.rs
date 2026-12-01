//! The results grid: a virtualized table over the result sets a run
//! returned, one of them showing.
//!
//! Every row this module takes or gives is the grid's row, as drawn. The
//! result's own row can differ (a header click reorders a query's rows),
//! and so can the staged edits' (which name the result's rows); the grid
//! turns its rows into theirs, so its callers never have to.
//!
//! - this file: the results held, which one shows, and reading and copying it.
//! - `editing`: staging edits by the grid's row, and the cell being typed in.
//! - `sorting`: header clicks, answered by the grid or by its owner.
//! - `cells`: the grid's columns and how each cell is drawn.

mod cells;
mod editing;
mod sorting;

use gpui_kit::component::table::TableSelection;
use gpui_kit::*;
use sqlview_driver::Cell;
use sqlview_sql::row_edits::Value;

use crate::results::grid_edits::{GridEdits, value_of};
use crate::results::result_set::{ResultSet, copy_text};
use crate::results::row_order::RowOrder;

pub use editing::CellEditing;
use sorting::Sorting;

/// Every result set a run returned, and which one the grid shows.
#[derive(Default)]
pub struct ResultsTable {
    results: Vec<ShownResult>,
    active: usize,
    /// Shown while a run has produced no result set yet.
    empty: ShownResult,
    /// The row the context menu was last opened on.
    context_menu_row: Option<usize>,
    /// The cell last right-clicked, whose column the menu's Set to NULL acts on.
    right_clicked_cell: Option<(usize, usize)>,
    /// Edits staged in the grid, when it shows a table that can be edited.
    edits: Option<GridEdits>,
    /// The cell being typed in, and its field.
    editing: Option<CellEditing>,
    /// Who sorts the rows when a column's header is clicked.
    sorting: Sorting,
    /// Whether the rows were put in another order since the owner last
    /// asked: what it shows of one row (the row panel) is then stale.
    reordered: bool,
}

/// One result set, and how the grid shows it.
#[derive(Default)]
struct ShownResult {
    result: ResultSet,
    /// Sized once the first rows arrive; empty until then.
    column_widths: Vec<Pixels>,
    /// The order its rows show in, once the grid sorted them.
    order: Option<RowOrder>,
}

impl ShownResult {
    /// The result's row that shows in the grid's row `row`. A row past the
    /// result's own (a new row staged) is itself.
    fn source_row(&self, row: usize) -> usize {
        match &self.order {
            Some(order) => order.rows.get(row).map_or(row, |&source| source as usize),
            None => row,
        }
    }
}

impl ResultsTable {
    /// Forgets every result, ready for a new run.
    pub fn clear(&mut self) {
        self.results.clear();
        self.active = 0;
        self.context_menu_row = None;
        self.edits = None;
        self.editing = None;
    }

    /// Starts a new result set and shows it.
    pub fn start_result(&mut self, result: ResultSet) {
        self.results.push(ShownResult {
            result,
            column_widths: Vec::new(),
            order: None,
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

        // An order worked out for fewer rows no longer covers them: the
        // rows go back to arrival order, and the header's arrow with them.
        let lost_its_order = shown.order.take().is_some();
        let sized_now = shown.column_widths.is_empty() && shown.result.row_count() > 0;
        if sized_now {
            shown.column_widths = cells::measure_column_widths(&shown.result);
        }

        self.reordered |= lost_its_order;
        (sized_now || lost_its_order) && newest == self.active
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

    /// The cell showing at `row` and `column` of the grid, as the database has it.
    pub fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let shown = self.shown();
        shown.result.cell(shown.source_row(row), column)
    }

    /// The values row `row` holds in the columns named `names`, typed as
    /// the database gave them; `None` if a column isn't in the result.
    pub fn row_values(&self, row: usize, names: &[String]) -> Option<Vec<Value>> {
        let columns = &self.result().columns;
        names
            .iter()
            .map(|name| {
                let column = columns.iter().position(|column| &column.name == name)?;
                Some(value_of(self.cell(row, column)))
            })
            .collect()
    }

    /// Remembers the cell right-clicked, for the menu about to open on it.
    pub fn note_right_click(&mut self, row: usize, column: usize) {
        self.right_clicked_cell = Some((row, column));
    }

    /// The row the context menu was opened on, or else the selection's row.
    pub fn take_menu_row(&mut self, selection: TableSelection) -> Option<usize> {
        self.context_menu_row.take().or(match selection {
            TableSelection::Row(row) | TableSelection::Cell(row, _) => Some(row),
            _ => None,
        })
    }

    /// The row a menu command acts on (as `take_menu_row`), and the column
    /// too when that row's cell was the one right-clicked.
    pub fn take_menu_target(
        &mut self,
        selection: TableSelection,
    ) -> Option<(usize, Option<usize>)> {
        let clicked = self.right_clicked_cell.take();
        let row = self.take_menu_row(selection)?;
        let column = clicked
            .filter(|(clicked_row, _)| *clicked_row == row)
            .map(|(_, column)| column);
        Some((row, column))
    }

    /// The selection as text: a cell's value, a tab-separated row, or a
    /// column's values one per line.
    pub fn copy_selection(&self, selection: TableSelection) -> Option<String> {
        let result = self.result();
        match selection {
            TableSelection::None => None,
            TableSelection::Cell(row, column) => Some(copy_text(self.cell(row, column))),
            TableSelection::Row(row) => Some(self.row_text(row)),
            TableSelection::Column(column) => {
                let mut text = String::new();
                for row in 0..result.row_count() {
                    if row > 0 {
                        text.push('\n');
                    }
                    text.push_str(&copy_text(self.cell(row, column)));
                }
                Some(text)
            }
        }
    }

    /// The row the context menu was opened on, or else the selection's row,
    /// tab-separated. Using the context menu's row clears it.
    pub fn take_row_to_copy(&mut self, selection: TableSelection) -> Option<String> {
        let row = self.take_menu_row(selection)?;
        Some(self.row_text(row))
    }

    fn row_text(&self, row: usize) -> String {
        let result = self.result();
        let mut text = String::new();
        for column in 0..result.columns.len() {
            if column > 0 {
                text.push('\t');
            }
            text.push_str(&copy_text(self.cell(row, column)));
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::table::TableSelection;
    use sqlview_driver::{Column, RowBatch, TypeKind};

    use super::ResultsTable;
    use crate::results::result_set::ResultSet;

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
    use crate::results::result_set::ResultSet;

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
