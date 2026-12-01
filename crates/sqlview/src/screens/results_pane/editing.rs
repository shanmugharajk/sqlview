//! Editing a table in its grid: cells typed in place, rows added and
//! deleted, the SQL reviewed, and everything committed together (⌘S) or
//! thrown away. The rules for a commit live in [`crate::results::commit`].

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{Column, TypeKind};
use sqlview_sql::row_edits::{self, Value};

use super::{PaneEvent, ResultsPane, RunState};
use crate::results::grid_edits::{EditTarget, GridEdits, typed_value, value_of};
use crate::results::results_table::CellEditing;
use crate::results::table_query::ShownTable;
use crate::shell::actions::{
    AddRow, CancelCellEdit, CommitEdits, DeleteRow, DiscardEdits, SetNull,
};

/// Staged edits for a table's grid, if the table has a key and every key
/// column came back.
pub(super) fn edits_for(table: &ShownTable, columns: &[Column]) -> Option<GridEdits> {
    if !table.is_editable() {
        return None;
    }
    let key = table
        .key
        .iter()
        .map(|name| columns.iter().position(|column| &column.name == name))
        .collect::<Option<Vec<usize>>>()?;
    Some(GridEdits::new(EditTarget {
        namespace: table.namespace.clone(),
        table: table.name.clone(),
        key,
    }))
}

impl ResultsPane {
    /// Double-click: types into the cell, in place. Only once the table has
    /// loaded, and never while a commit is under way: the rows mustn't shift
    /// under an edit.
    pub fn begin_cell_edit(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_cell_edit(true, cx);
        if self.committing || !matches!(self.run, RunState::Finished(..)) {
            return;
        }
        let text = {
            let table = self.grid.read(cx).delegate();
            if table.edits().is_none() {
                return;
            }
            let is_binary = table
                .result()
                .columns
                .get(column)
                .is_some_and(|info| info.kind == TypeKind::Binary);
            if is_binary {
                self.note = Some("Binary values can't be edited in the grid.".into());
                cx.notify();
                return;
            }
            table.editable_text(row, column)
        };
        // The grid's field holds one line, which would flatten the value:
        // the row panel's fields hold as many as it has.
        if text.contains(['\n', '\r', '\t']) {
            self.show_row(row, window, cx);
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text.clone()));
        self.cell_input =
            Some(
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        // ↩ keeps the value and goes back to the grid, where ⌘S commits.
                        InputEvent::PressEnter { .. } => {
                            this.finish_cell_edit(true, cx);
                            this.refresh_row_panel(window, cx);
                            this.focus_grid(window, cx);
                        }
                        InputEvent::Blur => {
                            this.finish_cell_edit(true, cx);
                            this.refresh_row_panel(window, cx);
                        }
                        _ => {}
                    }
                }),
            );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.grid.update(cx, |table, cx| {
            table.delegate_mut().set_editing(Some(CellEditing {
                row,
                column,
                input,
                opened_with: text,
            }));
            // The cell's field only exists while its row is drawn.
            table.scroll_to_row(row, cx);
            cx.notify();
        });
    }

    /// Ends typing in a cell. What was typed is staged only if it differs
    /// from what the cell showed: opening a cell and leaving it changes
    /// nothing (a NULL stays NULL, a DEFAULT stays DEFAULT).
    pub(super) fn finish_cell_edit(&mut self, keep: bool, cx: &mut Context<Self>) {
        self.cell_input = None;
        self.grid.update(cx, |table, cx| {
            let Some(editing) = table.delegate().editing() else {
                return;
            };
            let (row, column) = (editing.row, editing.column);
            let text = editing.input.read(cx).value().to_string();
            let changed = text != editing.opened_with;
            let delegate = table.delegate_mut();
            delegate.set_editing(None);
            if keep
                && changed
                && let Some((edits, result)) = delegate.edits_mut()
            {
                let value = if edits.is_new(result, row) {
                    Value::Text(text)
                } else {
                    typed_value(&text, &value_of(result.cell(row, column)))
                };
                edits.set(result, row, column, value);
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn cancel_cell_edit(
        &mut self,
        _: &CancelCellEdit,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_cell_edit(false, cx);
    }

    /// Changes the staged edits from a menu or a button, then shows the row
    /// panel's row as it now is.
    fn edit_from_a_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut GridEdits, &crate::results::result_set::ResultSet),
    ) {
        self.change_edits(cx, change);
        self.refresh_row_panel(window, cx);
    }

    /// The row and column the context menu (or the selection) points at.
    fn menu_target(&mut self, cx: &mut Context<Self>) -> Option<(usize, Option<usize>)> {
        // The cell right-clicked, not whatever happens to be selected.
        let clicked = self.menu_cell.take();
        self.grid.update(cx, |table, _| {
            let selection = table.selection();
            let row = table.delegate_mut().take_menu_row(selection)?;
            Some((
                row,
                clicked
                    .filter(|(clicked_row, _)| *clicked_row == row)
                    .map(|(_, column)| column),
            ))
        })
    }

    pub(super) fn set_null(&mut self, _: &SetNull, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, Some(column))) = self.menu_target(cx) else {
            return;
        };
        self.edit_from_a_command(window, cx, |edits, result| {
            edits.set(result, row, column, Value::Null)
        });
    }

    pub(super) fn delete_row(
        &mut self,
        _: &DeleteRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((row, _)) = self.menu_target(cx) else {
            return;
        };
        self.edit_from_a_command(window, cx, |edits, result| edits.delete_row(result, row));
    }

    /// Adds a row and starts typing in its first column that isn't part of
    /// the key (a key is often filled in by the database).
    pub(super) fn add_row(&mut self, _: &AddRow, window: &mut Window, cx: &mut Context<Self>) {
        // Not behind the SQL review: the new row would be out of sight.
        if self.reviewing {
            return;
        }
        let mut added = None;
        self.change_edits(cx, |edits, result| {
            let row = edits.add_row(result);
            let column = (0..result.columns.len())
                .find(|column| !edits.target.key.contains(column))
                .unwrap_or(0);
            added = Some((row, column));
        });
        if let Some((row, column)) = added {
            // An open row panel moves to the new row, where every field is at hand.
            if self.panel_row().is_some() {
                self.show_row(row, window, cx);
            }
            self.begin_cell_edit(row, column, window, cx);
        }
    }

    pub(super) fn discard_edits(
        &mut self,
        _: &DiscardEdits,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_cell_edit(false, cx);
        self.reviewing = false;
        self.edit_from_a_command(window, cx, |edits, _| {
            *edits = GridEdits::new(edits.target.clone())
        });
    }

    fn change_edits(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut GridEdits, &crate::results::result_set::ResultSet),
    ) {
        self.grid.update(cx, |table, cx| {
            if let Some((edits, result)) = table.delegate_mut().edits_mut() {
                change(edits, result);
            }
            table.refresh(cx);
            cx.notify();
        });
        cx.notify();
    }

    /// The SQL the staged edits commit with, one statement per change.
    fn edit_statements(&self, cx: &App) -> Vec<String> {
        let table = self.grid.read(cx).delegate();
        let Some(edits) = table.edits() else {
            return Vec::new();
        };
        let target = row_edits::Table {
            namespace: &edits.target.namespace,
            name: &edits.target.table,
        };
        edits
            .changes(table.result())
            .iter()
            .map(|change| row_edits::statement(&target, change, self.dialect))
            .collect()
    }

    /// Whether edits are staged and not yet committed.
    pub fn has_staged_edits(&self, cx: &App) -> bool {
        self.grid
            .read(cx)
            .delegate()
            .edits()
            .is_some_and(|edits| !edits.is_empty())
    }

    /// ⌘S in the grid: commits every staged edit, or none. The tab then
    /// reads the table again, to show it as the database now has it.
    pub fn commit_edits(&mut self, _: &CommitEdits, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_cell_edit(true, cx);
        let statements = self.edit_statements(cx);
        if statements.is_empty() || self.committing {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let reply = session.commit(statements.clone());
        self.committing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let Ok(done) = reply.recv_async().await else {
                let _ = this.update(cx, |this, cx| {
                    this.committing = false;
                    this.note = Some("The session stopped before the commit finished.".into());
                    cx.notify();
                });
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.committing = false;
                this.in_transaction = done.in_transaction;
                match done.outcome {
                    Ok(()) => {
                        this.reviewing = false;
                        // They're in the database now; the reload shows them.
                        this.grid
                            .update(cx, |table, _| table.delegate_mut().set_edits(None));
                        cx.emit(PaneEvent::Committed {
                            changes: statements.len(),
                        });
                    }
                    Err(message) => this.note = Some(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Above an editable grid: how many changes are staged, and what to do
    /// with them.
    pub(super) fn render_edits_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let count = self.grid.read(cx).delegate().edits()?.count();
        let theme = cx.theme();
        let summary = match count {
            0 => "Double-click a cell to edit it, or press Space for the whole row.".to_string(),
            1 => "1 change".to_string(),
            count => format!("{count} changes"),
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .py(px(5.))
                .border_b_1()
                .border_color(theme.border)
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .text_color(if count > 0 {
                            theme.warning
                        } else {
                            theme.muted_foreground
                        })
                        .child(summary),
                )
                .when(!self.reviewing, |bar| {
                    bar.child(
                        Button::new("add-row")
                            .label("Add row")
                            .outline()
                            .xsmall()
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.add_row(&AddRow, window, cx)
                                }),
                            ),
                    )
                })
                .when(count > 0, |bar| {
                    bar.child(
                        Button::new("review-edits")
                            .label(if self.reviewing {
                                "Back to rows"
                            } else {
                                "Review SQL"
                            })
                            .outline()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                // A cell still being typed in is part of what's reviewed.
                                this.finish_cell_edit(true, cx);
                                this.reviewing = !this.reviewing;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("discard-edits")
                            .label("Discard")
                            .outline()
                            .xsmall()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.discard_edits(&DiscardEdits, window, cx)
                            })),
                    )
                    .child(
                        Button::new("commit-edits")
                            .label(if self.committing {
                                "Committing…"
                            } else {
                                "Commit"
                            })
                            .primary()
                            .xsmall()
                            .tooltip_with_action(
                                "Commit",
                                &CommitEdits,
                                Some("ResultsPane > DataTable"),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit_edits(&CommitEdits, window, cx)
                            })),
                    )
                }),
        )
    }

    /// The SQL a commit would run, to read before committing.
    pub(super) fn render_review(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let statements = self.edit_statements(cx);
        let theme = cx.theme();
        div()
            .id("edit-review")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .font_family(theme.mono_font_family.clone())
            .text_sm()
            .children(
                statements
                    .into_iter()
                    .map(|statement| div().child(format!("{statement};"))),
            )
    }
}
