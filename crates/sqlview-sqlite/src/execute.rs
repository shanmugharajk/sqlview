//! Running a SQL script and streaming what happens.

use std::ops::Range;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode, Row, Statement};
use sqlview_driver::{Column, ExecutionError, ExecutionEvent, Flow, RowBatch, StatementSummary};
use sqlview_sql::{Dialect, split_statements};

use crate::types::type_kind;

/// Rows go to the caller in batches of at most this many…
const MAX_ROWS_PER_BATCH: usize = 1024;
/// …or about this many bytes, whichever comes first, so a few huge values
/// don't pile up before the grid sees them.
const MAX_BATCH_BYTES: usize = 1024 * 1024;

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
    let stopped_early = stream_rows(&mut statement, on_event).map_err(to_error)?;

    let rows_affected = changes_data(&sql[range.clone()]).then(|| connection.changes());
    on_event(ExecutionEvent::StatementDone {
        statement: range,
        summary: StatementSummary {
            rows_affected,
            stopped_early,
        },
    });
    Ok(())
}

/// Steps through the statement, sending rows in batches. Returns whether the
/// caller asked to stop before the last row.
fn stream_rows(
    statement: &mut Statement<'_>,
    on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
) -> rusqlite::Result<bool> {
    let column_count = statement.column_count();
    let mut rows = statement.raw_query();
    let new_batch = || RowBatch::with_capacity(column_count, MAX_ROWS_PER_BATCH);
    let mut batch = new_batch();

    while let Some(row) = rows.next()? {
        append_row(&mut batch, row, column_count)?;
        let batch_is_full =
            batch.row_count() >= MAX_ROWS_PER_BATCH || batch.byte_size() >= MAX_BATCH_BYTES;
        if batch_is_full {
            let mut full_batch = std::mem::replace(&mut batch, new_batch());
            full_batch.shrink_to_fit();
            if on_event(ExecutionEvent::Rows(full_batch)) == Flow::Stop {
                return Ok(true);
            }
        }
    }
    if !batch.is_empty() {
        batch.shrink_to_fit();
        on_event(ExecutionEvent::Rows(batch));
    }
    Ok(false)
}

fn append_row(batch: &mut RowBatch, row: &Row<'_>, column_count: usize) -> rusqlite::Result<()> {
    let mut cells = batch.push_row();
    for index in 0..column_count {
        match row.get_ref(index)? {
            ValueRef::Null => cells.null(),
            ValueRef::Integer(value) => cells.int(value),
            ValueRef::Real(value) => cells.float(value),
            ValueRef::Text(bytes) => cells.text(&String::from_utf8_lossy(bytes)),
            ValueRef::Blob(bytes) => cells.bytes(bytes),
        };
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

/// Whether the statement inserts, updates or deletes rows, so its row count
/// means something. SQLite's change counter isn't reset by other statements.
fn changes_data(statement: &str) -> bool {
    let first_word = statement
        .split(|c: char| !c.is_ascii_alphabetic())
        .find(|word| !word.is_empty())
        .unwrap_or_default();
    ["INSERT", "UPDATE", "DELETE", "REPLACE"]
        .iter()
        .any(|keyword| keyword.eq_ignore_ascii_case(first_word))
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
