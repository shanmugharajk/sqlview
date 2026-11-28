//! Running one statement and streaming what happens.
//!
//! Each statement is sent twice in the same network round trip: once to
//! *prepare* it, which tells us its columns' exact types, and once through the
//! *simple query* protocol, which runs it and returns every value in Postgres's
//! own text form. The types decide how values are shown; the text guarantees
//! every type, including extension types, shows exactly as Postgres prints it.
//!
//! Two rules keep the connection healthy:
//! - The prepare is always driven alongside reading the query's messages.
//!   tokio-postgres buffers only a little per request, so if either one were
//!   left unread the connection would stall with both sides waiting. (For a
//!   type Postgres doesn't build in, like an enum, preparing needs extra
//!   lookups that queue behind the running query.)
//! - Every prepare that starts also finishes, so its statement is closed on
//!   the server and its types are cached. Statements that can never return
//!   rows (DDL, transaction control) skip the prepare altogether.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;

use futures_util::StreamExt;
use futures_util::future::Either;
use postgres_native_tls::MakeTlsConnector;
use sqlview_driver::{
    Column, Dialect, ExecutionError, ExecutionEvent, Flow, RowBatch, StatementKind,
    StatementSummary, TypeKind,
};
use tokio_postgres::error::{ErrorPosition, SqlState};
use tokio_postgres::{
    CancelToken, Client, SimpleQueryMessage, SimpleQueryRow, SimpleQueryStream, Statement,
};

use crate::types::{CellKind, classify, push_cell};

/// Rows go to the caller in batches of at most this many, or about this many bytes.
const MAX_ROWS_PER_BATCH: usize = 1024;
const MAX_BATCH_BYTES: usize = 1024 * 1024;

/// How to stop the server sending rows when the caller has seen enough.
pub struct Stopper<'a> {
    pub token: CancelToken,
    pub tls: &'a MakeTlsConnector,
    /// Inside a transaction a cancel would abort it, so the rest of the rows
    /// are read and dropped instead.
    pub in_transaction: bool,
}

/// Runs `statement`, which starts at byte `offset` of the submitted SQL.
pub async fn run_statement(
    client: &Client,
    statement: &str,
    offset: usize,
    on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
    stopper: Stopper<'_>,
) -> Result<(), ExecutionError> {
    let range = offset..offset + statement.len();
    let kind = StatementKind::of(statement, Dialect::Postgres);
    let mut incoming = Incoming::start(client, statement, kind)
        .await
        .map_err(|error| execution_error(&error, statement, offset))?;
    let mut result: Option<ResultInProgress> = None;
    let mut stopped_early = false;
    let mut rows_affected = None;

    loop {
        let message = match incoming.next().await {
            None => break,
            Some(Ok(message)) => message,
            Some(Err(error)) if stopped_early && is_cancelled(&error) => break,
            Some(Err(error)) => {
                incoming.finish_prepare().await;
                return Err(execution_error(&error, statement, offset));
            }
        };
        match message {
            SimpleQueryMessage::RowDescription(names) => {
                let typed = incoming.types().await;
                let (columns, cell_kinds) = describe_columns(&names, typed.as_ref());
                result = Some(ResultInProgress::new(cell_kinds));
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
                    if !stopper.in_transaction {
                        // Waiting for the cancel to be delivered keeps it from
                        // landing on whatever runs next.
                        let _ = stopper.token.cancel_query(stopper.tls.clone()).await;
                    }
                }
            }
            SimpleQueryMessage::Row(_) => {} // Rows still in flight after we stopped.
            SimpleQueryMessage::CommandComplete(count) => {
                rows_affected = (kind == StatementKind::DataChange).then_some(count);
            }
            _ => {}
        }
    }
    incoming.finish_prepare().await;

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

type Prepare<'a> = Pin<Box<dyn Future<Output = Result<Statement, tokio_postgres::Error>> + 'a>>;
type Message = Result<SimpleQueryMessage, tokio_postgres::Error>;

/// A running statement's messages, read while its prepare (if any) is driven
/// to completion in step.
struct Incoming<'a> {
    messages: Pin<Box<SimpleQueryStream>>,
    /// The prepare still in flight.
    prepare: Option<Prepare<'a>>,
    /// What the prepare produced, once it has.
    prepared: Option<Statement>,
    /// Messages read while waiting for the types, not yet handed out.
    buffered: VecDeque<Message>,
    /// A finished stream must not be polled again; tokio-postgres would say "connection closed".
    ended: bool,
}

impl<'a> Incoming<'a> {
    /// Sends the prepare (if the statement can return rows) and then the query.
    async fn start(
        client: &'a Client,
        statement: &'a str,
        kind: StatementKind,
    ) -> Result<Incoming<'a>, tokio_postgres::Error> {
        let can_return_rows = !matches!(
            kind,
            StatementKind::SchemaChange | StatementKind::Transaction
        );
        let mut prepare: Option<Prepare<'a>> =
            can_return_rows.then(|| Box::pin(client.prepare(statement)) as Prepare<'a>);
        let mut prepared = None;
        // Poll the prepare once so its request goes out ahead of the query.
        if let Some(pending) = prepare.as_mut()
            && let std::task::Poll::Ready(done) = futures_util::poll!(pending.as_mut())
        {
            prepared = done.ok();
            prepare = None;
        }
        let messages = match client.simple_query_raw(statement).await {
            Ok(messages) => messages,
            Err(error) => {
                if let Some(prepare) = prepare {
                    let _ = prepare.await;
                }
                return Err(error);
            }
        };
        Ok(Incoming {
            messages: Box::pin(messages),
            prepare,
            prepared,
            buffered: VecDeque::new(),
            ended: false,
        })
    }

    /// The next message, driving the prepare along the way.
    async fn next(&mut self) -> Option<Message> {
        if let Some(message) = self.buffered.pop_front() {
            return Some(message);
        }
        if self.ended {
            return None;
        }
        loop {
            let Some(prepare) = self.prepare.as_mut() else {
                let message = self.messages.next().await;
                self.ended = message.is_none();
                return message;
            };
            match futures_util::future::select(prepare.as_mut(), self.messages.next()).await {
                Either::Left((done, _)) => {
                    self.prepared = done.ok();
                    self.prepare = None;
                }
                Either::Right((message, _)) => {
                    self.ended = message.is_none();
                    return message;
                }
            }
        }
    }

    /// The column types, waiting for the prepare while buffering up to a
    /// batch of messages. `None` if it can't be prepared, or takes too long.
    async fn types(&mut self) -> Option<Statement> {
        while self.prepare.is_some() && self.buffered.len() < MAX_ROWS_PER_BATCH && !self.ended {
            let prepare = self.prepare.as_mut().expect("checked above");
            match futures_util::future::select(prepare.as_mut(), self.messages.next()).await {
                Either::Left((done, _)) => {
                    self.prepared = done.ok();
                    self.prepare = None;
                }
                Either::Right((Some(message), _)) => self.buffered.push_back(message),
                Either::Right((None, _)) => self.ended = true,
            }
        }
        if self.ended {
            self.finish_prepare().await;
        }
        self.prepared.clone()
    }

    /// Lets the prepare run to the end, so its statement is closed on the
    /// server and any type it looked up is cached for next time.
    async fn finish_prepare(&mut self) {
        if let Some(prepare) = self.prepare.take() {
            self.prepared = prepare.await.ok();
        }
    }
}

/// A result's rows being collected into batches.
struct ResultInProgress {
    cell_kinds: Vec<CellKind>,
    batch: RowBatch,
}

impl ResultInProgress {
    fn new(cell_kinds: Vec<CellKind>) -> Self {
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

/// The result's columns, and how to store each one's values. Names come from
/// the result; types from the prepared statement, when it matches the shape.
fn describe_columns(
    names: &[tokio_postgres::SimpleColumn],
    prepared: Option<&Statement>,
) -> (Vec<Column>, Vec<CellKind>) {
    let types = prepared
        .map(Statement::columns)
        .filter(|typed| typed.len() == names.len());
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let name = name.name().to_string();
            match types.map(|typed| typed[index].type_()) {
                Some(ty) => {
                    let (kind, cell_kind) = classify(ty);
                    let column = Column {
                        name,
                        type_name: ty.name().to_string(),
                        kind,
                    };
                    (column, cell_kind)
                }
                None => {
                    let column = Column {
                        name,
                        type_name: String::new(),
                        kind: TypeKind::Other,
                    };
                    (column, CellKind::Other)
                }
            }
        })
        .unzip()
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
