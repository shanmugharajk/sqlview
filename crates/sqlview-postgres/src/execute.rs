//! Running a script, one statement at a time, and streaming what happens.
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
use std::ops::Range;
use std::pin::Pin;

use futures_util::StreamExt;
use futures_util::future::Either;
use sqlview_driver::streaming::{BatchCollector, MAX_ROWS_PER_BATCH, finish_statement};
use sqlview_driver::{
    Column, Dialect, DriverError, ExecutionError, ExecutionEvent, Flow, StatementKind,
    StatementSummary, TypeKind,
};
use tokio_postgres::error::{ErrorPosition, SqlState};
use tokio_postgres::{Client, SimpleQueryMessage, SimpleQueryRow, SimpleQueryStream, Statement};

use crate::PostgresSession;
use crate::cancel::Stopper;
use crate::transaction::transaction_state_after;
use crate::types::{CellKind, classify, push_cell};

impl PostgresSession {
    /// Runs each statement of `sql` in turn, stopping at the first that fails.
    pub(crate) fn run_script(
        &mut self,
        sql: &str,
        on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
    ) -> Result<(), ExecutionError> {
        for statement in sqlview_sql::split_statements(sql, Dialect::Postgres) {
            self.wait_for_cancels_to_land();
            let text = &sql[statement.clone()];
            let outcome = self.runtime.block_on(run_statement(
                &self.client,
                text,
                statement.start,
                on_event,
                self.stopper(),
            ));
            self.report_notices(on_event);
            if outcome.is_err() && self.client.is_closed() {
                return Err(ExecutionError::Session(DriverError::new(
                    "The connection to the server was lost.",
                )));
            }
            outcome?;
            self.in_transaction = transaction_state_after(text, self.in_transaction);
        }
        Ok(())
    }

    fn report_notices(&self, on_event: &mut dyn FnMut(ExecutionEvent) -> Flow) {
        for notice in self.notices.try_iter() {
            on_event(ExecutionEvent::Notice(notice));
        }
    }
}

/// Runs `statement`, which starts at byte `offset` of the submitted SQL.
async fn run_statement(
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
    let read = read_messages(&mut incoming, kind, &range, on_event, &stopper).await;
    incoming.finish_prepare().await;
    let read = read.map_err(|error| execution_error(&error, statement, offset))?;

    if let Some(result) = read.result
        && !read.stopped_early
        && let Some(last) = result.batches.finish()
    {
        on_event(ExecutionEvent::Rows(last));
    }
    let summary = StatementSummary {
        kind,
        rows_affected: read.rows_affected,
        stopped_early: read.stopped_early,
    };
    finish_statement(range, summary, on_event)
}

/// What reading a statement's messages found.
#[derive(Default)]
struct Read {
    /// The result's rows not yet sent, if it returns rows.
    result: Option<ResultInProgress>,
    /// Whether the caller asked to stop before the last row.
    stopped_early: bool,
    rows_affected: Option<u64>,
}

/// Reads the statement's messages to the end, sending its columns and full
/// batches of rows as they come. The last, partial batch is left in the result.
async fn read_messages(
    incoming: &mut Incoming<'_>,
    kind: StatementKind,
    range: &Range<usize>,
    on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
    stopper: &Stopper<'_>,
) -> Result<Read, tokio_postgres::Error> {
    let mut read = Read::default();
    while let Some(message) = incoming.next().await {
        let message = match message {
            Ok(message) => message,
            // The cancel that stopped the rows ends the statement.
            Err(error) if read.stopped_early && is_cancelled(&error) => break,
            Err(error) => return Err(error),
        };
        match message {
            SimpleQueryMessage::RowDescription(names) => {
                let typed = incoming.types().await;
                let (columns, cell_kinds) = describe_columns(&names, typed.as_ref());
                read.result = Some(ResultInProgress::new(cell_kinds));
                on_event(ExecutionEvent::ResultStarted {
                    statement: range.clone(),
                    columns,
                });
            }
            SimpleQueryMessage::Row(row) if !read.stopped_early => {
                let Some(result) = read.result.as_mut() else {
                    continue;
                };
                result.push(&row);
                if result.batches.is_full()
                    && on_event(ExecutionEvent::Rows(result.batches.take())) == Flow::Stop
                {
                    read.stopped_early = true;
                    stopper.stop_sending_rows().await;
                }
            }
            SimpleQueryMessage::Row(_) => {} // Rows still in flight after we stopped.
            SimpleQueryMessage::CommandComplete(count) => {
                read.rows_affected = (kind == StatementKind::DataChange).then_some(count);
            }
            _ => {}
        }
    }
    Ok(read)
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
    batches: BatchCollector,
}

impl ResultInProgress {
    fn new(cell_kinds: Vec<CellKind>) -> Self {
        let batches = BatchCollector::new(cell_kinds.len());
        Self {
            cell_kinds,
            batches,
        }
    }

    fn push(&mut self, row: &SimpleQueryRow) {
        let mut cells = self.batches.push_row();
        for (index, kind) in self.cell_kinds.iter().enumerate() {
            push_cell(&mut cells, *kind, row.get(index));
        }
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
