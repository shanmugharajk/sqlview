//! Running one statement and streaming what happens.
//!
//! Each statement is sent twice in the same network round trip: once to
//! *prepare* it, which tells us its columns' exact types, and once through the
//! *simple query* protocol, which runs it and returns every value in Postgres's
//! own text form. The types decide how values are shown; the text guarantees
//! every type, including extension types, shows exactly as Postgres prints it.
//!
//! One subtlety: for a type Postgres doesn't build in (an enum, a domain),
//! preparing needs extra lookups, and those queue behind the running query.
//! So while we wait for the types we keep reading the query's messages, or
//! the connection would stall with both sides waiting. If the types take
//! longer than a batch of rows, the result is shown untyped instead.

use std::collections::VecDeque;
use std::pin::Pin;

use futures_util::future::Either;
use futures_util::{Stream, StreamExt, pin_mut};
use sqlview_driver::{
    Column, Dialect, ExecutionError, ExecutionEvent, Flow, RowBatch, StatementKind,
    StatementSummary, TypeKind,
};
use tokio_postgres::error::{ErrorPosition, SqlState};
use tokio_postgres::{Client, SimpleQueryMessage, SimpleQueryRow, Statement};

use crate::types::{CellKind, classify, push_cell};

/// Rows go to the caller in batches of at most this many, or about this many bytes.
const MAX_ROWS_PER_BATCH: usize = 1024;
const MAX_BATCH_BYTES: usize = 1024 * 1024;

/// Runs `statement`, which starts at byte `offset` of the submitted SQL.
///
/// `cancel` is called if the caller stops reading rows, so the server stops
/// sending them.
pub async fn run_statement(
    client: &Client,
    statement: &str,
    offset: usize,
    on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
    cancel: impl Fn(),
) -> Result<(), ExecutionError> {
    let range = offset..offset + statement.len();
    let kind = StatementKind::of(statement, Dialect::Postgres);
    // Poll the prepare once so its request goes out first, then send the query.
    let mut prepare = Box::pin(client.prepare(statement));
    let _ = futures_util::poll!(prepare.as_mut());
    let messages = client
        .simple_query_raw(statement)
        .await
        .map_err(|error| execution_error(&error, statement, offset))?;
    pin_mut!(messages);

    let mut prepare = Some(prepare);
    let mut prepared: Option<Statement> = None;
    let mut buffered = VecDeque::new();
    // A finished stream must not be polled again; tokio-postgres would report "connection closed".
    let mut stream_ended = false;
    let mut result: Option<ResultInProgress> = None;
    let mut stopped_early = false;
    let mut rows_affected = None;

    loop {
        let message = match buffered.pop_front() {
            Some(message) => message,
            None if stream_ended => break,
            None => match messages.next().await {
                Some(message) => message,
                None => break,
            },
        };
        let message = match message {
            Ok(message) => message,
            Err(error) if stopped_early && is_cancelled(&error) => break,
            Err(error) => return Err(execution_error(&error, statement, offset)),
        };
        match message {
            SimpleQueryMessage::RowDescription(names) => {
                if let Some(pending) = prepare.take() {
                    (prepared, stream_ended) =
                        wait_for_types(pending, messages.as_mut(), &mut buffered).await;
                }
                let columns = describe_columns(&names, prepared.as_ref());
                result = Some(ResultInProgress::new(&columns));
                on_event(ExecutionEvent::ResultStarted {
                    statement: range.clone(),
                    columns,
                });
            }
            SimpleQueryMessage::Row(row) if !stopped_early => {
                let Some(result) = result.as_mut() else {
                    continue;
                };
                result.push(&row);
                if result.is_full() && on_event(ExecutionEvent::Rows(result.take())) == Flow::Stop {
                    stopped_early = true;
                    cancel();
                }
            }
            SimpleQueryMessage::Row(_) => {} // Rows still in flight after we asked to stop.
            SimpleQueryMessage::CommandComplete(count) => {
                rows_affected = (kind == StatementKind::DataChange).then_some(count);
            }
            _ => {}
        }
    }

    if let Some(mut result) = result
        && !stopped_early
        && !result.batch.is_empty()
    {
        on_event(ExecutionEvent::Rows(result.take()));
    }
    let flow = on_event(ExecutionEvent::StatementDone {
        statement: range,
        summary: StatementSummary {
            kind,
            rows_affected,
            stopped_early,
        },
    });
    match flow {
        Flow::Continue => Ok(()),
        Flow::Stop => Err(ExecutionError::Cancelled),
    }
}

/// Waits for the prepared statement's column types while still reading the
/// query's messages into `buffered`, so the connection never stalls. Gives up
/// on the types after a batch's worth of messages; some statements can't be
/// prepared at all, and either way their columns are shown untyped.
///
/// Returns the prepared statement, if any, and whether the query's stream ended.
async fn wait_for_types<F>(
    mut prepare: Pin<Box<F>>,
    mut messages: Pin<&mut impl Stream<Item = Result<SimpleQueryMessage, tokio_postgres::Error>>>,
    buffered: &mut VecDeque<Result<SimpleQueryMessage, tokio_postgres::Error>>,
) -> (Option<Statement>, bool)
where
    F: Future<Output = Result<Statement, tokio_postgres::Error>>,
{
    while buffered.len() < MAX_ROWS_PER_BATCH {
        match futures_util::future::select(prepare.as_mut(), messages.next()).await {
            Either::Left((prepared, _)) => return (prepared.ok(), false),
            Either::Right((Some(message), _)) => buffered.push_back(message),
            Either::Right((None, _)) => return (prepare.await.ok(), true),
        }
    }
    (None, false)
}

/// A result's rows being collected into batches.
struct ResultInProgress {
    cell_kinds: Vec<CellKind>,
    batch: RowBatch,
}

impl ResultInProgress {
    fn new(columns: &[Column]) -> Self {
        let cell_kinds = columns.iter().map(cell_kind_for).collect::<Vec<_>>();
        let batch = RowBatch::with_capacity(cell_kinds.len(), MAX_ROWS_PER_BATCH);
        Self { cell_kinds, batch }
    }

    fn push(&mut self, row: &SimpleQueryRow) {
        let mut cells = self.batch.push_row();
        for (index, kind) in self.cell_kinds.iter().enumerate() {
            push_cell(&mut cells, *kind, row.get(index));
        }
    }

    fn is_full(&self) -> bool {
        self.batch.row_count() >= MAX_ROWS_PER_BATCH || self.batch.byte_size() >= MAX_BATCH_BYTES
    }

    fn take(&mut self) -> RowBatch {
        let fresh = RowBatch::with_capacity(self.cell_kinds.len(), MAX_ROWS_PER_BATCH);
        let mut full = std::mem::replace(&mut self.batch, fresh);
        full.shrink_to_fit();
        full
    }
}

/// Column names from the result, with types from the prepared statement when
/// it matches the result's shape.
fn describe_columns(
    names: &[tokio_postgres::SimpleColumn],
    prepared: Option<&Statement>,
) -> Vec<Column> {
    let types = prepared
        .map(Statement::columns)
        .filter(|typed| typed.len() == names.len());
    names
        .iter()
        .enumerate()
        .map(
            |(index, name)| match types.map(|typed| typed[index].type_()) {
                Some(ty) => Column {
                    name: name.name().to_string(),
                    type_name: ty.name().to_string(),
                    kind: classify(ty).0,
                },
                None => Column {
                    name: name.name().to_string(),
                    type_name: String::new(),
                    kind: TypeKind::Other,
                },
            },
        )
        .collect()
}

fn cell_kind_for(column: &Column) -> CellKind {
    match column.kind {
        // Recover the exact cell kind from the type name we kept.
        TypeKind::Numeric => match column.type_name.as_str() {
            "int2" | "int4" | "int8" | "oid" => CellKind::Int,
            "float4" | "float8" => CellKind::Float,
            _ => CellKind::Decimal,
        },
        TypeKind::Boolean => CellKind::Bool,
        TypeKind::Binary => CellKind::Bytes,
        TypeKind::Text => CellKind::Text,
        _ => CellKind::Other,
    }
}

fn is_cancelled(error: &tokio_postgres::Error) -> bool {
    error.code() == Some(&SqlState::QUERY_CANCELED)
}

/// The error in words, with its position in the submitted SQL when Postgres gave one.
fn execution_error(
    error: &tokio_postgres::Error,
    statement: &str,
    offset: usize,
) -> ExecutionError {
    if is_cancelled(error) {
        return ExecutionError::Cancelled;
    }
    let Some(db_error) = error.as_db_error() else {
        return ExecutionError::Statement {
            message: error.to_string(),
            position: None,
        };
    };
    let mut message = db_error.message().to_string();
    if let Some(detail) = db_error.detail() {
        message.push_str(&format!("\n{detail}"));
    }
    if let Some(hint) = db_error.hint() {
        message.push_str(&format!("\nHint: {hint}"));
    }
    let position = match db_error.position() {
        // Postgres counts characters from 1.
        Some(ErrorPosition::Original(character)) => {
            byte_offset_of_character(statement, *character as usize).map(|at| offset + at)
        }
        _ => None,
    };
    ExecutionError::Statement { message, position }
}

/// The byte offset of the `n`th character (counting from 1) in `text`.
fn byte_offset_of_character(text: &str, n: usize) -> Option<usize> {
    let index = n.checked_sub(1)?;
    text.char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .nth(index)
}

#[cfg(test)]
mod tests {
    use super::byte_offset_of_character;

    #[test]
    fn character_positions_become_byte_offsets() {
        assert_eq!(byte_offset_of_character("SELECT nme", 8), Some(7));
        assert_eq!(byte_offset_of_character("SELECT 'é', nme", 14), Some(14));
        assert_eq!(
            byte_offset_of_character("abc", 4),
            Some(3),
            "just past the end"
        );
        assert_eq!(byte_offset_of_character("abc", 0), None);
    }
}
