//! Editing a table in its grid: cells typed in place, rows added and
//! deleted, the SQL reviewed, and everything committed together (⌘S) or
//! thrown away. The rules for a commit live in [`crate::commit`].

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::Column;
use sqlview_sql::row_edits::{self, Value};

use super::{QueryTab, TableView};
use crate::actions::{AddRow, CancelCellEdit, CommitEdits, DeleteRow, DiscardEdits, SetNull};
use crate::grid_edits::{EditTarget, GridEdits};
use crate::results_table::CellEditing;

/// Staged edits for a table shown whole, if every key column came back.
pub(super) fn edits_for(view: TableView, columns: &[Column]) -> Option<GridEdits> {
    let key = view
        .key
        .iter()
        .map(|name| columns.iter().position(|column| &column.name == name))
        .collect::<Option<Vec<usize>>>()?;
    Some(GridEdits::new(EditTarget {
        namespace: view.namespace,
        table: view.table,
        key,
    }))
}

impl QueryTab {
    /// Double-click: types into the cell, in place.
    pub fn begin_cell_edit(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_cell_edit(true, cx);
        let text = {
            let table = self.results.read(cx).delegate();
            if table.edits().is_none() {
                return;
            }
            table.editable_text(row, column)
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        self.cell_input = Some(cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.finish_cell_edit(true, cx);
            }
        }));
        input.update(cx, |input, cx| input.focus(window, cx));
        self.results.update(cx, |table, cx| {
            table
                .delegate_mut()
                .set_editing(Some(CellEditing { row, column, input }));
            // The cell's field only exists while its row is drawn.
            table.scroll_to_row(row, cx);
            cx.notify();
        });
    }

    /// Ends typing in a cell, keeping what was typed or not.
    pub(super) fn finish_cell_edit(&mut self, keep: bool, cx: &mut Context<Self>) {
        self.cell_input = None;
        self.results.update(cx, |table, cx| {
            let Some(editing) = table.delegate().editing() else {
                return;
            };
            let (row, column) = (editing.row, editing.column);
            let text = editing.input.read(cx).value().to_string();
            let delegate = table.delegate_mut();
            delegate.set_editing(None);
            if keep && let Some((edits, result)) = delegate.edits_mut() {
                edits.set(result, row, column, Value::Text(text));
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

    /// The row and column the context menu (or the selection) points at.
    fn menu_target(&mut self, cx: &mut Context<Self>) -> Option<(usize, Option<usize>)> {
        self.results.update(cx, |table, _| {
            let selection = table.selection();
            let column = match selection {
                gpui_kit::component::table::TableSelection::Cell(_, column) => Some(column),
                _ => None,
            };
            let row = table.delegate_mut().take_menu_row(selection)?;
            Some((row, column))
        })
    }

    pub(super) fn set_null(&mut self, _: &SetNull, _: &mut Window, cx: &mut Context<Self>) {
        let Some((row, Some(column))) = self.menu_target(cx) else {
            return;
        };
        self.change_edits(cx, |edits, result| {
            edits.set(result, row, column, Value::Null)
        });
    }

    pub(super) fn delete_row(&mut self, _: &DeleteRow, _: &mut Window, cx: &mut Context<Self>) {
        let Some((row, _)) = self.menu_target(cx) else {
            return;
        };
        self.change_edits(cx, |edits, result| edits.delete_row(result, row));
    }

    /// Adds a row and starts typing in its first column that isn't part of
    /// the key (a key is often filled in by the database).
    pub(super) fn add_row(&mut self, _: &AddRow, window: &mut Window, cx: &mut Context<Self>) {
        let mut added = None;
        self.change_edits(cx, |edits, result| {
            let row = edits.add_row(result);
            let column = (0..result.columns.len())
                .find(|column| !edits.target.key.contains(column))
                .unwrap_or(0);
            added = Some((row, column));
        });
        if let Some((row, column)) = added {
            self.begin_cell_edit(row, column, window, cx);
        }
    }

    pub(super) fn discard_edits(
        &mut self,
        _: &DiscardEdits,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_cell_edit(false, cx);
        self.reviewing = false;
        self.change_edits(cx, |edits, _| *edits = GridEdits::new(edits.target.clone()));
    }

    fn change_edits(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut GridEdits, &crate::result_set::ResultSet),
    ) {
        self.results.update(cx, |table, cx| {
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
        let table = self.results.read(cx).delegate();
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

    /// ⌘S in the grid: commits every staged edit, or none. Then the table is
    /// shown again, as the database now has it.
    pub(super) fn commit_edits(&mut self, _: &CommitEdits, _: &mut Window, cx: &mut Context<Self>) {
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
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.committing = false;
                this.in_transaction = done.in_transaction;
                match done.outcome {
                    Ok(()) => {
                        this.reviewing = false;
                        if let Some(view) = this.shown_table.clone() {
                            this.show_table(view.sql.clone(), Some(view), cx);
                        }
                        let count = statements.len();
                        let plural = if count == 1 { "" } else { "s" };
                        this.note = Some(format!("Committed {count} change{plural}."));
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
        let count = self.results.read(cx).delegate().edits()?.count();
        let theme = cx.theme();
        let summary = match count {
            0 => "Double-click a cell to edit it.".to_string(),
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
                .child(
                    Button::new("add-row")
                        .label("Add Row")
                        .ghost()
                        .xsmall()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.add_row(&AddRow, window, cx)),
                        ),
                )
                .when(count > 0, |bar| {
                    bar.child(
                        Button::new("review-edits")
                            .label(if self.reviewing {
                                "Back to Rows"
                            } else {
                                "Review SQL"
                            })
                            .ghost()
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
                            .ghost()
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
                                Some("QueryTab > DataTable"),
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
