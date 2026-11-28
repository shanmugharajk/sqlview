//! Triggers: completing in `CREATE TRIGGER … ON table … BEGIN … END`.
//!
//! The header names the table whose rows `NEW` and `OLD` stand for. The body
//! holds statements of its own, separated by `;`: inside it, completion works
//! on the one statement around the cursor, as if it stood alone.

use std::ops::Range;

use crate::TokenKind;
use crate::tokens::Tokens;

/// What a trigger's header says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Trigger {
    /// The table (or view) it fires on, as written: `(schema, name)`.
    pub(super) table: (Option<String>, String),
    /// Whether rows arrive (`NEW` exists): on `INSERT` or `UPDATE`.
    pub(super) has_new: bool,
    /// Whether rows leave (`OLD` exists): on `UPDATE` or `DELETE`.
    pub(super) has_old: bool,
}

/// For a `CREATE TRIGGER` statement, given its `tokens`: its header, and when
/// `cursor` is in the body, the byte range of the body statement around it.
pub(super) fn read(tokens: Tokens, cursor: usize) -> Option<(Trigger, Option<Range<usize>>)> {
    let trigger_at = trigger_keyword(tokens)?;
    let on = (trigger_at..tokens.len()).find(|&at| tokens.is(at, "ON"))?;
    let events: Vec<String> = (trigger_at..on)
        .filter_map(|at| tokens.word(at))
        .map(str::to_ascii_uppercase)
        .collect();
    let has = |event: &str| events.iter().any(|word| word == event);
    let trigger = Trigger {
        table: table_after(tokens, on)?,
        has_new: has("INSERT") || has("UPDATE"),
        has_old: has("UPDATE") || has("DELETE"),
    };
    let body = (on..tokens.len())
        .find(|&at| tokens.is(at, "BEGIN"))
        .map(|at| tokens[at].range.end)
        .filter(|&start| cursor >= start)
        .map(|start| body_statement_around(tokens, start, cursor));
    Some((trigger, body))
}

/// Where `CREATE [TEMP] TRIGGER` has its `TRIGGER`, if the statement is one.
fn trigger_keyword(tokens: Tokens) -> Option<usize> {
    if !tokens.is(0, "CREATE") {
        return None;
    }
    let at = if tokens.is_any(1, &["TEMP", "TEMPORARY"]) {
        2
    } else {
        1
    };
    tokens.is(at, "TRIGGER").then_some(at)
}

/// The `[schema.]table` after the header's `ON` at `on`.
fn table_after(tokens: Tokens, on: usize) -> Option<(Option<String>, String)> {
    if tokens.kind(on + 2) == Some(TokenKind::Dot) {
        Some((tokens.name(on + 1), tokens.name(on + 3)?))
    } else {
        Some((None, tokens.name(on + 1)?))
    }
}

/// The body statement around `cursor`, in a body starting at byte `start`:
/// from the `;` before it to the `;` after it, or to the body's `END`.
fn body_statement_around(tokens: Tokens, start: usize, cursor: usize) -> Range<usize> {
    let separators = (0..tokens.len())
        .filter(|&at| tokens.kind(at) == Some(TokenKind::Semicolon))
        .map(|at| &tokens[at].range);
    let from = separators
        .clone()
        .filter(|range| range.end <= cursor && range.start >= start)
        .map(|range| range.end)
        .next_back()
        .unwrap_or(start);
    let to = separators
        .map(|range| range.start)
        .find(|&at| at >= cursor)
        .or_else(|| {
            (0..tokens.len())
                .rev()
                .find(|&at| tokens.is(at, "END") && tokens[at].range.start >= cursor)
                .map(|at| tokens[at].range.start)
        })
        .unwrap_or(tokens.text().len());
    from..to
}

#[cfg(test)]
mod tests {
    use super::read;
    use crate::Dialect;
    use crate::tokens::TokenList;

    #[test]
    fn reads_the_table_events_and_body_statement() {
        let sql = "CREATE TRIGGER t AFTER UPDATE ON main.Track BEGIN UPDATE a SET x = 1; DELETE FROM b WHERE y = 2; END";
        let cursor = sql.find("WHERE").unwrap();
        let tokens = TokenList::new(sql, Dialect::Sqlite);
        let (trigger, body) = read(tokens.all(), cursor).unwrap();
        assert_eq!(trigger.table, (Some("main".into()), "Track".into()));
        assert!(trigger.has_new && trigger.has_old);
        assert_eq!(&sql[body.unwrap()], " DELETE FROM b WHERE y = 2");
    }

    #[test]
    fn the_header_has_no_body_yet() {
        let sql = "CREATE TRIGGER t BEFORE INSERT ON Listener WHEN NEW.";
        let tokens = TokenList::new(sql, Dialect::Sqlite);
        let (trigger, body) = read(tokens.all(), sql.len()).unwrap();
        assert!(trigger.has_new && !trigger.has_old);
        assert_eq!(body, None);
    }
}
