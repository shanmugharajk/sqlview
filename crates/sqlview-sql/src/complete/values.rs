//! The values a column allows: `status = '|` offers `pending`, `paid`, …
//!
//! The schema knows them for enum columns and for columns a `CHECK (… IN …)`
//! restricts. They're offered wherever the column is compared with a value:
//! after `column =` (also `==`, `<>`, `!=`, `IS`, `IS NOT`), inside
//! `column [NOT] IN (…)` (leaving out the values already listed), after
//! `CASE column WHEN`, and at the column's place in an `INSERT`'s `VALUES`
//! row. As bare text inside a string the user has opened, and already
//! quoted where no string has been started yet.

use super::rank::rank;
use super::{Completer, Completions, Suggestion, SuggestionKind, statement_and_trigger};
use crate::schema::Schema;
use crate::scope::{analyze, is_closed};
use crate::{Dialect, Token, TokenKind, tokenize};

/// A column named in the query, as `qualifier.name` or `name`.
pub(super) struct ColumnRef {
    pub(super) qualifier: Option<String>,
    pub(super) name: String,
    /// Values already written in its `IN (…)` list, not worth offering again.
    pub(super) listed: Vec<String>,
}

/// Where a value is going: compared with a column, or into one by position.
enum Target {
    Compared(ColumnRef),
    /// The `position`th value of an `INSERT`'s `VALUES` row, into the column
    /// the column list names there, or else the table's column at that place.
    Inserted {
        position: usize,
        column: Option<String>,
    },
}

/// Completions when the cursor is inside a string going into a column that
/// lists its values. `None` anywhere else.
pub(super) fn inside_string(
    text: &str,
    tokens: &[Token],
    cursor: usize,
    schema: &Schema,
    dialect: Dialect,
) -> Option<Completions> {
    let string = tokens.iter().find(|token| {
        token.kind == TokenKind::String
            && text[token.range.clone()].starts_with('\'')
            && token.range.start < cursor
            && (cursor < token.range.end
                || (cursor == token.range.end && !is_closed(&text[token.range.clone()])))
    })?;
    // A string still being typed has no closing quote yet and swallows the
    // rest of the query: read it as if the quote closed where the word ends.
    if !is_closed(&text[string.range.clone()]) {
        let end = cursor + word_length(&text[cursor..]);
        let closed = format!("{}'{}", &text[..end], &text[end..]);
        let tokens = tokenize(&closed, dialect);
        let mut completions = inside_string(&closed, &tokens, cursor, schema, dialect)?;
        completions.replace.end = completions.replace.end.min(end);
        for suggestion in &mut completions.suggestions {
            suggestion.insert.push('\'');
        }
        return Some(completions);
    }
    let (statement, trigger) = statement_and_trigger(text, string.range.start, dialect);
    let statement_text = &text[statement.clone()];
    let string_start = string.range.start - statement.start;
    let scope = analyze(statement_text, string_start, dialect);
    let mut extra = super::catalog::created_by(&text[..statement.start], dialect);
    extra.extend(super::catalog::built_in(dialect).iter().cloned());
    let mut completer = Completer::new(schema, dialect, &scope, statement_text);
    completer.trigger = trigger;
    completer.extra = &extra;
    let target = target_at(statement_text, string_start, dialect)?;
    let (values, type_name) = completer.values_for(&target)?;

    let content_start = string.range.start + 1;
    let replace_end = string.range.end - 1;
    let mut suggestions: Vec<Suggestion> = values
        .iter()
        .map(|value| Suggestion {
            label: value.clone(),
            insert: value.replace('\'', "''"),
            kind: SuggestionKind::Value,
            detail: type_name.to_lowercase(),
        })
        .collect();
    rank(&mut suggestions, &text[content_start..cursor], |_| false);
    Some(Completions {
        replace: content_start..replace_end,
        suggestions,
    })
}

impl<'a> Completer<'a> {
    /// Where a value goes and no string has been started yet: the column's
    /// values, each quoted.
    pub(super) fn quoted_values(&self) -> Vec<Suggestion> {
        let Some(target) = target_at(self.statement, self.scope.prefix_start, self.dialect) else {
            return Vec::new();
        };
        let Some((values, type_name)) = self.values_for(&target) else {
            return Vec::new();
        };
        values
            .iter()
            .map(|value| Suggestion {
                label: value.clone(),
                insert: format!("'{}'", value.replace('\'', "''")),
                kind: SuggestionKind::Value,
                detail: type_name.to_lowercase(),
            })
            .collect()
    }

    /// The values the target column allows, less those already listed, and its type.
    fn values_for(&self, target: &Target) -> Option<(Vec<String>, &'a str)> {
        let (values, type_name, listed): (&'a [String], &'a str, &[String]) = match target {
            Target::Compared(column) => {
                let (values, type_name) = self.allowed_values(column)?;
                (values, type_name, &column.listed)
            }
            Target::Inserted { position, column } => {
                let target = self
                    .scope
                    .all_sources
                    .iter()
                    .min_by_key(|source| source.position)?;
                let columns = self.columns_of(target);
                let column = match column {
                    Some(name) => columns
                        .into_iter()
                        .find(|candidate| candidate.name.eq_ignore_ascii_case(name)),
                    None => columns.into_iter().nth(*position),
                }?;
                (column.values, column.type_name, &[])
            }
        };
        let remaining: Vec<String> = values
            .iter()
            .filter(|value| !listed.contains(value))
            .cloned()
            .collect();
        (!remaining.is_empty()).then_some((remaining, type_name))
    }

    /// The values `column` allows and its type, if the schema lists them.
    fn allowed_values(&self, column: &ColumnRef) -> Option<(&'a [String], &'a str)> {
        if let Some(columns) = column
            .qualifier
            .as_deref()
            .and_then(|name| self.trigger_row(name))
        {
            return columns
                .into_iter()
                .find(|candidate| {
                    candidate.name.eq_ignore_ascii_case(&column.name)
                        && !candidate.values.is_empty()
                })
                .map(|candidate| (candidate.values, candidate.type_name));
        }
        let named_by_qualifier = |reference: Option<&str>| match &column.qualifier {
            Some(qualifier) => reference.is_some_and(|name| name.eq_ignore_ascii_case(qualifier)),
            None => true,
        };
        self.scope
            .sources
            .iter()
            .filter(|source| named_by_qualifier(source.reference_name()))
            .flat_map(|source| self.columns_of(source))
            .find(|candidate| {
                candidate.name.eq_ignore_ascii_case(&column.name) && !candidate.values.is_empty()
            })
            .map(|candidate| (candidate.values, candidate.type_name))
    }
}

/// Where a value starting at byte `at` goes.
fn target_at(statement: &str, at: usize, dialect: Dialect) -> Option<Target> {
    compared_column(statement, at, dialect)
        .map(Target::Compared)
        .or_else(|| inserted_column(statement, at, dialect))
}

/// The statement's meaningful tokens: those before `at`, and all of them.
fn tokens_around(statement: &str, at: usize, dialect: Dialect) -> (Vec<Token>, usize) {
    let all: Vec<Token> = tokenize(statement, dialect)
        .into_iter()
        .filter(|token| !token.is_trivia())
        .collect();
    let before = all.partition_point(|token| token.range.end <= at);
    (all, before)
}

/// The column compared with whatever starts at byte `at`: the `status` of
/// `o.status = |`, `status IS |`, `status NOT IN ('paid', |` or
/// `CASE status WHEN |`.
pub(super) fn compared_column(statement: &str, at: usize, dialect: Dialect) -> Option<ColumnRef> {
    let (all, before) = tokens_around(statement, at, dialect);
    let tokens = &all[..before];
    let text = |token: &Token| &statement[token.range.clone()];
    let is_word = |index: usize, word: &str| {
        tokens.get(index).is_some_and(|token| {
            token.kind == TokenKind::Word && text(token).eq_ignore_ascii_case(word)
        })
    };
    let last_index = tokens.len().checked_sub(1)?;
    let last = &tokens[last_index];
    let mut listed = Vec::new();
    let column_end = match last.kind {
        TokenKind::Operator
            if matches!(
                text(last),
                "=" | "==" | "<>" | "!=" | "<" | ">" | "<=" | ">="
            ) =>
        {
            last_index
        }
        TokenKind::Word if is_word(last_index, "IS") => last_index,
        TokenKind::Word
            if is_word(last_index, "NOT") && last_index > 0 && is_word(last_index - 1, "IS") =>
        {
            last_index - 1
        }
        TokenKind::Word if is_word(last_index, "WHEN") => return case_subject(statement, tokens),
        TokenKind::OpenParen | TokenKind::Comma => {
            // Inside `IN (…)`: step back over the values already listed.
            let mut index = tokens.len();
            while index > 0
                && matches!(tokens[index - 1].kind, TokenKind::String | TokenKind::Comma)
            {
                index -= 1;
            }
            let opens_list = index >= 2
                && tokens[index - 1].kind == TokenKind::OpenParen
                && is_word(index - 2, "IN");
            if !opens_list {
                return None;
            }
            listed = listed_strings(statement, &all, index - 1, at);
            let in_at = index - 2;
            if in_at > 0 && is_word(in_at - 1, "NOT") {
                in_at - 1
            } else {
                in_at
            }
        }
        _ => return None,
    };
    let mut column = column_ref(statement, tokens, column_end)?;
    column.listed = listed;
    Some(column)
}

/// The column reference ending just before token `end`.
fn column_ref(statement: &str, tokens: &[Token], end: usize) -> Option<ColumnRef> {
    let text = |token: &Token| &statement[token.range.clone()];
    let name_token = tokens.get(end.checked_sub(1)?)?;
    let name = name_of(text(name_token), name_token.kind)?;
    let qualifier = match end.checked_sub(3) {
        Some(index) if tokens[index + 1].kind == TokenKind::Dot => {
            name_of(text(&tokens[index]), tokens[index].kind)
        }
        _ => None,
    };
    Some(ColumnRef {
        qualifier,
        name,
        listed: Vec::new(),
    })
}

/// `CASE column WHEN |`: the column after the innermost open `CASE`.
fn case_subject(statement: &str, tokens: &[Token]) -> Option<ColumnRef> {
    let is_word = |token: &Token, word: &str| {
        token.kind == TokenKind::Word && statement[token.range.clone()].eq_ignore_ascii_case(word)
    };
    let mut ends = 0usize;
    for (index, token) in tokens.iter().enumerate().rev() {
        if is_word(token, "END") {
            ends += 1;
        } else if is_word(token, "CASE") {
            if ends > 0 {
                ends -= 1;
                continue;
            }
            // The subject runs from after `CASE` to its first `WHEN`.
            let when = (index + 1..tokens.len()).find(|&at| is_word(&tokens[at], "WHEN"))?;
            return column_ref(statement, tokens, when);
        }
    }
    None
}

/// The strings written in the list whose `(` is token `open`, but for the
/// one starting at `at` (the one being typed).
fn listed_strings(statement: &str, all: &[Token], open: usize, at: usize) -> Vec<String> {
    let mut depth = 0usize;
    let mut strings = Vec::new();
    for token in &all[open..] {
        match token.kind {
            TokenKind::OpenParen => depth += 1,
            TokenKind::CloseParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            TokenKind::String if token.range.start != at => {
                let text = &statement[token.range.clone()];
                if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
                    strings.push(text[1..text.len() - 1].replace("''", "'"));
                }
            }
            _ => {}
        }
    }
    strings
}

/// At a value's place in an `INSERT`'s `VALUES` row: which one it is, and the
/// column the column list names there.
/// At a value's place in an `INSERT`'s `VALUES` row: its position, and the
/// column the column list names there.
pub(super) fn inserted_position(
    statement: &str,
    at: usize,
    dialect: Dialect,
) -> Option<(usize, Option<String>)> {
    match inserted_column(statement, at, dialect)? {
        Target::Inserted { position, column } => Some((position, column)),
        Target::Compared(_) => None,
    }
}

fn inserted_column(statement: &str, at: usize, dialect: Dialect) -> Option<Target> {
    let (all, before) = tokens_around(statement, at, dialect);
    let tokens = &all[..before];
    let text = |token: &Token| statement[token.range.clone()].to_ascii_uppercase();
    if tokens.first().map(text).as_deref() != Some("INSERT")
        && tokens.first().map(text).as_deref() != Some("REPLACE")
    {
        return None;
    }
    // The row's `(`, and how many values precede this one in it.
    let mut depth = 0usize;
    let mut position = 0;
    let mut open = None;
    for index in (0..tokens.len()).rev() {
        match tokens[index].kind {
            TokenKind::CloseParen => depth += 1,
            TokenKind::OpenParen if depth == 0 => {
                open = Some(index);
                break;
            }
            TokenKind::OpenParen => depth = depth.saturating_sub(1),
            TokenKind::Comma if depth == 0 => position += 1,
            _ => {}
        }
    }
    let open = open?;
    let mut row = open;
    while row >= 2
        && tokens[row - 1].kind == TokenKind::Comma
        && tokens[row - 2].kind == TokenKind::CloseParen
    {
        let mut depth = 0usize;
        row = (0..row - 1).rev().find(|&index| match tokens[index].kind {
            TokenKind::CloseParen => {
                depth += 1;
                false
            }
            TokenKind::OpenParen => {
                depth = depth.saturating_sub(1);
                depth == 0
            }
            _ => false,
        })?;
    }
    if row == 0 || text(&tokens[row - 1]) != "VALUES" {
        return None;
    }
    // The column list: `INTO table (a, b, c)`.
    let into = tokens.iter().position(|token| text(token) == "INTO")?;
    let list_open = (into + 1..row).find(|&index| tokens[index].kind == TokenKind::OpenParen);
    let column = list_open.and_then(|list_open| {
        tokens[list_open + 1..row]
            .iter()
            .filter(|token| matches!(token.kind, TokenKind::Word | TokenKind::QuotedIdentifier))
            .nth(position)
            .and_then(|token| name_of(&statement[token.range.clone()], token.kind))
    });
    Some(Target::Inserted { position, column })
}

/// A name as written, without its quotes: `status`, `"Status"`.
fn name_of(text: &str, kind: TokenKind) -> Option<String> {
    match kind {
        TokenKind::Word => Some(text.to_string()),
        TokenKind::QuotedIdentifier if text.len() >= 2 => {
            Some(text[1..text.len() - 1].replace("\"\"", "\""))
        }
        _ => None,
    }
}

/// The length in bytes of the word `text` starts with.
fn word_length(text: &str) -> usize {
    text.chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum()
}
