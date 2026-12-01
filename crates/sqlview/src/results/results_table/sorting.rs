//! Sorting by a click on a column's header. A query's rows are all in the
//! grid, so it orders them itself; a table's tab holds one page, so its
//! owner asks the database for the order instead.
//!
//! Only the owner sorts a grid with staged edits (a table's tab), so an
//! edited grid's rows are never reordered under it.

use gpui_kit::component::table::{ColumnSort, TableState};
use gpui_kit::*;

use crate::results::row_order::RowOrder;
use crate::results::table_query::Sort;

use super::ResultsTable;

/// Who sorts the rows when a column's header is clicked.
#[derive(Default)]
pub(super) enum Sorting {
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

impl ResultsTable {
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

    /// The arrow column `index`'s header shows.
    pub(super) fn header_arrow(&self, index: usize) -> ColumnSort {
        let shown = self.shown();
        match (&self.sorting, &shown.order) {
            (Sorting::ByTheOwner { current, .. }, _) => {
                let name = shown.result.columns.get(index).map(|info| &info.name);
                let sort = current.as_ref().filter(|sort| Some(&sort.column) == name);
                arrow(sort.is_some(), sort.is_some_and(|sort| sort.descending))
            }
            (Sorting::ByTheGrid, Some(order)) => arrow(order.column == index, order.descending),
            (Sorting::ByTheGrid, None) => ColumnSort::Default,
        }
    }

    /// A header was clicked for `sort` on `column`: the owner is asked, or
    /// the grid orders its rows.
    pub(super) fn header_clicked(
        &mut self,
        column: usize,
        sort: ColumnSort,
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
