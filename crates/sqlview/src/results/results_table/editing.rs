//! Staging edits in the grid, by the grid's row: the staged edits name the
//! result's own rows (and new rows after them), and `edit_row` turns one
//! into the other. Also the cell being typed in.

use gpui_kit::component::input::InputState;
use gpui_kit::*;
use sqlview_sql::row_edits::Value;

use crate::results::grid_edits::{GridEdits, Shown, typed_value, value_of, value_text};
use crate::results::result_set::{ResultSet, copy_text};

use super::ResultsTable;

/// A cell being typed in, in place.
pub struct CellEditing {
    pub row: usize,
    pub column: usize,
    pub input: Entity<InputState>,
    /// What the field started with, to tell whether anything was typed.
    pub opened_with: String,
    /// Ends the edit when the field is left; dropped with it.
    pub typing: Subscription,
}

impl ResultsTable {
    /// Makes the grid editable with `edits`, or read-only with `None`.
    pub fn set_edits(&mut self, edits: Option<GridEdits>) {
        self.edits = edits;
        self.editing = None;
    }

    pub fn edits(&self) -> Option<&GridEdits> {
        self.edits.as_ref()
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

    /// The staged edits, to change, with the result they're staged over.
    fn edits_and_result(&mut self) -> Option<(&mut GridEdits, &ResultSet)> {
        let result = &self.results.get(self.active)?.result;
        Some((self.edits.as_mut()?, result))
    }

    /// The staged edits' row for the grid's row `row`.
    fn edit_row(&self, row: usize) -> usize {
        self.shown().source_row(row)
    }

    /// How the cell at `row` and `column` shows with the edits applied.
    pub fn staged(&self, row: usize, column: usize) -> Shown {
        match &self.edits {
            Some(edits) => edits.shown(self.result(), self.edit_row(row), column),
            None => Shown::Original,
        }
    }

    /// The text a cell shows with the edits applied, for editing it.
    pub fn editable_text(&self, row: usize, column: usize) -> String {
        match self.staged(row, column) {
            Shown::Original => copy_text(self.cell(row, column)),
            Shown::Changed(value) | Shown::New(Some(value)) => {
                value_text(&value).unwrap_or_default()
            }
            Shown::New(None) => String::new(),
        }
    }

    pub fn is_new_row(&self, row: usize) -> bool {
        self.edits
            .as_ref()
            .is_some_and(|edits| edits.is_new(self.result(), self.edit_row(row)))
    }

    pub fn is_deleted_row(&self, row: usize) -> bool {
        self.edits
            .as_ref()
            .is_some_and(|edits| edits.is_deleted(self.edit_row(row)))
    }

    /// Stages `value` for a cell. Setting an existing cell back to what the
    /// database has unstages it.
    pub fn stage(&mut self, row: usize, column: usize, value: Value) {
        let row = self.edit_row(row);
        if let Some((edits, result)) = self.edits_and_result() {
            edits.set(result, row, column, value);
        }
    }

    /// Stages text typed into a cell: in a new row as text, over a value
    /// already there typed like it where it fits.
    pub fn stage_typed(&mut self, row: usize, column: usize, text: String) {
        let value = if self.is_new_row(row) {
            Value::Text(text)
        } else {
            typed_value(&text, &self.original_value(row, column))
        };
        self.stage(row, column, value);
    }

    /// The value a cell holds in the database, as an edit would hold it.
    pub fn original_value(&self, row: usize, column: usize) -> Value {
        value_of(self.cell(row, column))
    }

    /// Leaves a new row's cell to its column's default again.
    pub fn leave_to_default(&mut self, row: usize, column: usize) {
        let row = self.edit_row(row);
        if let Some((edits, result)) = self.edits_and_result() {
            edits.leave_to_default(result, row, column);
        }
    }

    /// Marks a row to be deleted, or drops a new one; again, undoes it.
    pub fn delete_row(&mut self, row: usize) {
        let row = self.edit_row(row);
        if let Some((edits, result)) = self.edits_and_result() {
            edits.delete_row(result, row);
        }
    }

    /// Adds an empty new row, and returns its row: new rows follow the
    /// result's, in the grid as in the edits.
    pub fn add_row(&mut self) -> Option<usize> {
        let (edits, result) = self.edits_and_result()?;
        Some(edits.add_row(result))
    }

    /// Unstages every edit.
    pub fn discard_edits(&mut self) {
        if let Some(edits) = &mut self.edits {
            *edits = GridEdits::new(edits.target.clone());
        }
    }
}
