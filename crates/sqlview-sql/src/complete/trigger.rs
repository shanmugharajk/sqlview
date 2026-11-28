//! Triggers: completing in `CREATE TRIGGER … ON table … BEGIN … END`.
//!
//! The header names the table whose rows `NEW` and `OLD` stand for. The body
//! holds statements of its own, separated by `;`: inside it, completion works
//! on the one statement around the cursor, as if it stood alone.

use std::ops::Range;

use crate::{Dialect, Token, TokenKind, tokenize};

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

/// For a `CREATE TRIGGER` statement: its header, and when `cursor` is in the
/// body, the byte range of the body statement around it.
pub(super) fn read(
    statement: &str,
    cursor: usize,
    dialect: Dialect,
) -> Option<(Trigger, Option<Range<usize>>)> {
    let tokens: Vec<Token> = tokenize(statement, dialect)
        .into_iter()
        .filter(|token| !token.is_trivia())
        .collect();
    let word = |index: usize| {
        tokens
            .get(index)
            .filter(|token| token.kind == TokenKind::Word)
            .map(|token| statement[token.range.clone()].to_ascii_uppercase())
    };
    let name = |index: usize| {
        let token = tokens.get(index)?;
        let text = &statement[token.range.clone()];
        match token.kind {
            TokenKind::Word => Some(text.to_string()),
            TokenKind::QuotedIdentifier if text.len() >= 2 => {
                Some(text[1..text.len() - 1].to_string())
            }
            _ => None,
        }
    };
    let mut index = 1;
    if word(0).as_deref() != Some("CREATE") {
        return None;
    }
    if matches!(word(index).as_deref(), Some("TEMP" | "TEMPORARY")) {
        index += 1;
    }
    if word(index).as_deref() != Some("TRIGGER") {
        return None;
    }
    let on = (index..tokens.len()).find(|&at| word(at).as_deref() == Some("ON"))?;
    let events: Vec<String> = (index..on).filter_map(word).collect();
    let has = |event: &str| events.iter().any(|word| word == event);
    let table = if tokens.get(on + 2).map(|token| token.kind) == Some(TokenKind::Dot) {
        (name(on + 1), name(on + 3)?)
    } else {
        (None, name(on + 1)?)
    };
    let trigger = Trigger {
        table,
        has_new: has("INSERT") || has("UPDATE"),
        has_old: has("UPDATE") || has("DELETE"),
    };

    let body_start = (on..tokens.len())
        .find(|&at| word(at).as_deref() == Some("BEGIN"))
        .map(|at| tokens[at].range.end);
    let body = body_start.filter(|&start| cursor >= start).map(|start| {
        let separators = tokens
            .iter()
            .filter(|token| token.kind == TokenKind::Semicolon);
        let from = separators
            .clone()
            .filter(|token| token.range.end <= cursor && token.range.start >= start)
            .map(|token| token.range.end)
            .next_back()
            .unwrap_or(start);
        let to = separators
            .map(|token| token.range.start)
            .find(|&at| at >= cursor)
            .or_else(|| {
                tokens
                    .iter()
                    .rev()
                    .find(|token| {
                        token.kind == TokenKind::Word
                            && statement[token.range.clone()].eq_ignore_ascii_case("END")
                            && token.range.start >= cursor
                    })
                    .map(|token| token.range.start)
            })
            .unwrap_or(statement.len());
        from..to
    });
    Some((trigger, body))
}

#[cfg(test)]
mod tests {
    use super::read;
    use crate::Dialect;

    #[test]
    fn reads_the_table_events_and_body_statement() {
        let sql = "CREATE TRIGGER t AFTER UPDATE ON main.Track BEGIN UPDATE a SET x = 1; DELETE FROM b WHERE y = 2; END";
        let cursor = sql.find("WHERE").unwrap();
        let (trigger, body) = read(sql, cursor, Dialect::Sqlite).unwrap();
        assert_eq!(trigger.table, (Some("main".into()), "Track".into()));
        assert!(trigger.has_new && trigger.has_old);
        assert_eq!(&sql[body.unwrap()], " DELETE FROM b WHERE y = 2");
    }

    #[test]
    fn the_header_has_no_body_yet() {
        let sql = "CREATE TRIGGER t BEFORE INSERT ON Listener WHEN NEW.";
        let (trigger, body) = read(sql, sql.len(), Dialect::Sqlite).unwrap();
        assert!(trigger.has_new && !trigger.has_old);
        assert_eq!(body, None);
    }
}
