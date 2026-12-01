//! The results grid: a virtualized table over a [`ResultSet`].

use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{
    Column as TableColumn, ColumnSort, TableDelegate, TableSelection, TableState,
};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::*;
use sqlview_driver::{Cell, TypeKind};

use crate::results::grid_edits::{GridEdits, Shown, value_of, value_text};
use crate::results::result_set::{ResultSet, copy_text, display_text};
use crate::results::row_order::RowOrder;
use crate::results::table_query::Sort;
use crate::shell::actions::{CopyRow, DeleteRow, SetNull, ShowRow};
use sqlview_sql::row_edits::Value;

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

/// Who sorts the rows when a column's header is clicked.
#[derive(Default)]
enum Sorting {
    /// The grid: it orders the rows it holds, which are all there are.
    #[default]
    ByTheGrid,
    /// The grid's owner, which holds only a page of them and so asks the
    /// database: a click leaves a request for the owner to take.
    ByTheOwner {
        /// The order the rows came in, shown on its column's header.
        current: Option<Sort>,
        /// The order a click asked for (`None` for the table's own).
        requested: Option<Option<Sort>>,
    },
}

/// A cell being edited in place.
pub struct CellEditing {
    pub row: usize,
    pub column: usize,
    pub input: Entity<InputState>,
    /// What the field started with, to tell whether anything was typed.
    pub opened_with: String,
}

#[derive(Default)]
struct ShownResult {
    result: ResultSet,
    /// Sized once the first rows arrive; empty until then.
    column_widths: Vec<Pixels>,
    /// The order its rows show in, once a header was clicked. Only ever set
    /// while the grid sorts for itself, so staged edits, which a table's
    /// tab has and name rows by position, never meet a reordered grid.
    order: Option<RowOrder>,
}

impl ShownResult {
    /// The result's row that shows in the grid's row `row`.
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

    /// Leaves sorting to the grid's owner, and shows `current` as the order
    /// in force. It outlives `clear`: every page of a table sorts the same way.
    pub fn sort_by_owner(&mut self, current: Option<Sort>) {
        self.sorting = Sorting::ByTheOwner {
            current,
            requested: None,
        };
    }

    /// The order a header click asked the owner for since the last call.
    pub fn take_sort_request(&mut self) -> Option<Option<Sort>> {
        match &mut self.sorting {
            Sorting::ByTheOwner { requested, .. } => requested.take(),
            Sorting::ByTheGrid => None,
        }
    }

    /// Whether the rows changed places since the last call.
    pub fn take_reordered(&mut self) -> bool {
        std::mem::take(&mut self.reordered)
    }

    /// Shows result `index`'s rows in `order`, unless rows arrived (or the
    /// result went) while it was being worked out.
    fn show_in_order(&mut self, index: usize, order: RowOrder) {
        let grid_sorts = matches!(self.sorting, Sorting::ByTheGrid);
        let Some(shown) = self.results.get_mut(index) else {
            return;
        };
        if grid_sorts && order.rows.len() == shown.result.row_count() {
            shown.order = Some(order);
            self.reordered = true;
        }
    }

    /// The cell showing at `row` and `column` of the grid.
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

    /// Makes the grid editable with `edits`, or read-only with `None`.
    pub fn set_edits(&mut self, edits: Option<GridEdits>) {
        self.edits = edits;
        self.editing = None;
    }

    pub fn edits(&self) -> Option<&GridEdits> {
        self.edits.as_ref()
    }

    /// The staged edits and the result they apply to.
    pub fn edits_mut(&mut self) -> Option<(&mut GridEdits, &ResultSet)> {
        let result = &self.results.get(self.active)?.result;
        Some((self.edits.as_mut()?, result))
    }

    pub fn editing(&self) -> Option<&CellEditing> {
        self.editing.as_ref()
    }

    pub fn set_editing(&mut self, editing: Option<CellEditing>) {
        self.editing = editing;
    }

    /// How many rows the grid shows: the result's, and any new ones staged.
    pub fn row_count_with_edits(&self) -> usize {
        match &self.edits {
            Some(edits) => edits.rows(self.result()),
            None => self.result().row_count(),
        }
    }

    /// The row the context menu was opened on, or else the selection's row.
    pub fn take_menu_row(&mut self, selection: TableSelection) -> Option<usize> {
        self.context_menu_row.take().or(match selection {
            TableSelection::Row(row) | TableSelection::Cell(row, _) => Some(row),
            _ => None,
        })
    }

    /// The text a cell shows with the edits applied, for editing it.
    pub fn editable_text(&self, row: usize, column: usize) -> String {
        let result = self.result();
        let shown = self
            .edits
            .as_ref()
            .map_or(Shown::Original, |edits| edits.shown(result, row, column));
        match shown {
            Shown::Original => copy_text(self.cell(row, column)),
            Shown::Changed(value) | Shown::New(Some(value)) => {
                value_text(&value).unwrap_or_default()
            }
            Shown::New(None) => String::new(),
        }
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
            shown.column_widths = measure_column_widths(&shown.result);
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
            text.push_str(&copy_text(self.cell(row, column)));
        }
        text
    }
}

/// The arrow a header shows: up or down on the sorted column, and the
/// offer to sort on the others.
fn arrow(sorted: bool, descending: bool) -> ColumnSort {
    match (sorted, descending) {
        (true, true) => ColumnSort::Descending,
        (true, false) => ColumnSort::Ascending,
        (false, _) => ColumnSort::Default,
    }
}

impl ResultsTable {
    /// Sorts the result showing by `column`, off the UI thread: a million
    /// rows take a moment, and the grid stays live meanwhile.
    fn sort_shown_rows(
        &mut self,
        column: usize,
        descending: bool,
        cx: &mut Context<TableState<Self>>,
    ) {
        let index = self.active;
        let snapshot = self.result().snapshot();
        cx.spawn(async move |grid, cx| {
            let order = cx
                .background_spawn(async move { RowOrder::sorting(&snapshot, column, descending) })
                .await;
            let _ = grid.update(cx, |grid, cx| {
                grid.delegate_mut().show_in_order(index, order);
                cx.notify();
            });
        })
        .detach();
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
fn muted_cell(label: &'static str, theme: &gpui_kit::component::theme::Theme) -> AnyElement {
    div()
        .text_size(px(NULL_TEXT_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground.opacity(0.7))
        .child(label)
        .into_any_element()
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
        let column =
            TableColumn::new(SharedString::from(index.to_string()), info.name.clone()).width(width);
        let column = column.sort(match (&self.sorting, &shown.order) {
            (Sorting::ByTheOwner { current, .. }, _) => {
                let sort = current.as_ref().filter(|sort| sort.column == info.name);
                arrow(sort.is_some(), sort.is_some_and(|sort| sort.descending))
            }
            (Sorting::ByTheGrid, Some(order)) => arrow(order.column == index, order.descending),
            (Sorting::ByTheGrid, None) => ColumnSort::Default,
        });
        if info.kind == TypeKind::Numeric {
            column.text_right()
        } else {
            column
        }
    }

    fn perform_sort(
        &mut self,
        column: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(name) = self
            .result()
            .columns
            .get(column)
            .map(|info| info.name.clone())
        else {
            return;
        };
        let descending = sort == ColumnSort::Descending;
        match &mut self.sorting {
            Sorting::ByTheOwner { requested, .. } => {
                *requested = Some((sort != ColumnSort::Default).then_some(Sort {
                    column: name,
                    descending,
                }));
            }
            Sorting::ByTheGrid if sort == ColumnSort::Default => {
                if let Some(shown) = self.results.get_mut(self.active) {
                    shown.order = None;
                    self.reordered = true;
                }
            }
            Sorting::ByTheGrid => self.sort_shown_rows(column, descending, cx),
        }
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if let Some(editing) = &self.editing
            && (editing.row, editing.column) == (row, column)
        {
            return div()
                .key_context("CellEditor")
                .child(Input::new(&editing.input).xsmall().appearance(false))
                .into_any_element();
        }
        let theme = cx.theme();
        let result = self.result();
        // With edits: changed cells in amber, new rows in green, deleted
        // rows struck through.
        if let Some(edits) = &self.edits {
            let color = if edits.is_new(result, row) {
                Some(theme.success)
            } else if edits.is_deleted(row) {
                Some(theme.danger)
            } else {
                None
            };
            match edits.shown(result, row, column) {
                Shown::Changed(value) => return edited_cell(value, theme.warning),
                Shown::New(value) => {
                    return match value {
                        Some(value) => edited_cell(value, theme.success),
                        None => muted_cell("DEFAULT", theme),
                    };
                }
                Shown::Original => {
                    if let Some(color) = color {
                        return div()
                            .text_size(px(CELL_TEXT_SIZE))
                            .truncate()
                            .line_through()
                            .text_color(color.opacity(0.8))
                            .child(display_text(result.cell(row, column)))
                            .into_any_element();
                    }
                }
            }
        }
        let cell = self.cell(row, column);
        if cell == Cell::Null {
            return div()
                .text_size(px(NULL_TEXT_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground.opacity(0.7))
                .child("NULL")
                .into_any_element();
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
                .into_any_element()
        } else {
            text.font_features(TABULAR_DIGITS.clone())
                .into_any_element()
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
