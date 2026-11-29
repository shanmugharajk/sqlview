//! Running a SQL script and streaming what happens.

use std::ops::Range;

use rusqlite::{Connection, ErrorCode, Row, Statement};
use sqlview_driver::streaming::{BatchCollector, finish_statement};
use sqlview_driver::{Column, ExecutionError, ExecutionEvent, Flow, StatementSummary};
use sqlview_sql::{Dialect, StatementKind, split_statements};

use crate::types::{push_cell, type_kind};

/// Runs each statement of `sql` in turn, stopping at the first that fails.
pub fn run_script(
    connection: &Connection,
    sql: &str,
    on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
) -> Result<(), ExecutionError> {
    for statement in split_statements(sql, Dialect::Sqlite) {
        run_statement(connection, sql, statement, on_event)?;
    }
    Ok(())
}

fn run_statement(
    connection: &Connection,
    sql: &str,
    range: Range<usize>,
    on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
) -> Result<(), ExecutionError> {
    let to_error = |error| execution_error(error, range.start);
    let mut statement = connection.prepare(&sql[range.clone()]).map_err(to_error)?;

    let columns = columns_of(&statement);
    let returns_rows = !columns.is_empty();
    if returns_rows {
        on_event(ExecutionEvent::ResultStarted {
            statement: range.clone(),
            columns,
        });
    }
    let stopped_early = if returns_rows {
        stream_rows(&mut statement, on_event).map_err(to_error)?
    } else {
        statement.raw_execute().map_err(to_error)?;
        false
    };

    // SQLite's change counter isn't reset by other statements, so only read it after a data change.
    let kind = StatementKind::of(&sql[range.clone()], Dialect::Sqlite);
    let rows_affected = (kind == StatementKind::DataChange).then(|| connection.changes());
    let summary = StatementSummary {
        kind,
        rows_affected,
        stopped_early,
    };
    finish_statement(range, summary, on_event)
}

/// Steps through the statement, sending rows in batches. Returns whether the
/// caller asked to stop before the last row.
fn stream_rows(
    statement: &mut Statement<'_>,
    on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
) -> rusqlite::Result<bool> {
    let column_count = statement.column_count();
    let mut rows = statement.raw_query();
    let mut batches = BatchCollector::new(column_count);

    while let Some(row) = rows.next()? {
        append_row(&mut batches, row, column_count)?;
        if batches.is_full() && on_event(ExecutionEvent::Rows(batches.take())) == Flow::Stop {
            return Ok(true);
        }
    }
    if let Some(last) = batches.finish() {
        on_event(ExecutionEvent::Rows(last));
    }
    Ok(false)
}

fn append_row(
    batches: &mut BatchCollector,
    row: &Row<'_>,
    column_count: usize,
) -> rusqlite::Result<()> {
    let mut cells = batches.push_row();
    for index in 0..column_count {
        push_cell(&mut cells, row.get_ref(index)?);
    }
    Ok(())
}

fn columns_of(statement: &Statement<'_>) -> Vec<Column> {
    statement
        .columns()
        .map(|column| {
            let type_name = column.decl_type().unwrap_or_default().to_string();
            Column {
                name: column.name().to_string(),
                kind: type_kind(&type_name),
                type_name,
            }
        })
        .collect()
}

/// Turns a rusqlite error into one the UI can show, with the error's position
/// in the whole script when SQLite reported one.
fn execution_error(error: rusqlite::Error, statement_start: usize) -> ExecutionError {
    match error {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == ErrorCode::OperationInterrupted =>
        {
            ExecutionError::Cancelled
        }
        rusqlite::Error::SqlInputError { msg, offset, .. } => ExecutionError::Statement {
            message: msg,
            position: usize::try_from(offset)
                .ok()
                .map(|offset| statement_start + offset),
        },
        other => ExecutionError::Statement {
            message: other.to_string(),
            position: None,
        },
    }
}
