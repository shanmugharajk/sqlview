//! The values a column allows: `status = '|` offers `pending`, `paid`, …
//!
//! The schema knows them for enum columns and for columns a `CHECK (… IN …)`
//! restricts. They're offered wherever the column is compared with a value:
//! after `column =` (also `==`, `<>`, `!=`, `IS`, `IS NOT`), inside
//! `column [NOT] IN (…)` (leaving out the values already listed), after
//! `CASE column WHEN`, and at the column's place in an `INSERT`'s `VALUES`
//! row. As bare text inside a string the user has opened, and already
//! quoted where no string has been started yet.

use super::matching::rank;
use super::{
    ColumnOf, Completer, Completions, Knowledge, Names, Score, Statement, Suggestion,
    SuggestionKind,
};
use crate::quoting::is_closed;
use crate::tokens::Tokens;
use crate::{Dialect, Token, TokenKind, tokenize};

/// A column named in the query, as `qualifier.name` or `name`.
pub(super) struct ColumnRef {
    pub(super) qualifier: Option<String>,
    pub(super) name: String,
    /// Values already written in its `IN (…)` list, not worth offering again.
    listed: Vec<String>,
}

impl ColumnRef {
    /// Whether it's written qualified by `qualifier`: a column of that row.
    pub(super) fn is_of(&self, qualifier: &str) -> bool {
        self.qualifier
            .as_deref()
            .is_some_and(|own| own.eq_ignore_ascii_case(qualifier))
    }
}

/// Completions when the cursor is inside a string going into a column that
/// lists its values. `None` anywhere else.
pub(super) fn inside_string(
    text: &str,
    lexed: &[Token],
    cursor: usize,
    known: &Knowledge,
    dialect: Dialect,
) -> Option<Completions> {
    let string = lexed.iter().find(|token| {
        token.kind == TokenKind::String
            && text[token.range.clone()].starts_with('\'')
            && token.range.start < cursor
            && (cursor < token.range.end
                || (cursor == token.range.end && !is_closed(&text[token.range.clone()])))
    })?;
    // A string still being typed has no closing quote yet and swallows the
    // rest of the query: read it as if the quote closed where the word ends.
    if !is_closed(&text[string.range.clone()]) {
        let end = crate::scope::word_end(text, cursor);
        let closed = format!("{}'{}", &text[..end], &text[end..]);
        let lexed = tokenize(&closed, dialect);
        let mut completions = inside_string(&closed, &lexed, cursor, known, dialect)?;
        completions.replace.end = completions.replace.end.min(end);
        for suggestion in &mut completions.suggestions {
            suggestion.insert.push('\'');
        }
        return Some(completions);
    }
    let statement = Statement::around(text, lexed, string.range.start, dialect);
    let completer = Completer::new(known, &statement);
    let at = statement.offset_of(string.range.start);
    let compared = compared_column(completer.tokens, at);
    let mut suggestions = completer.values_at(at, compared.as_ref(), "")?;

    let content_start = string.range.start + 1;
    let replace_end = string.range.end - 1;
    rank(&mut suggestions, &text[content_start..cursor]);
    Some(Completions {
        replace: content_start..replace_end,
        suggestions,
    })
}

impl<'a> Completer<'a> {
    /// Where a value goes and no string has been started yet: the column's
    /// values, each quoted.
    pub(super) fn quoted_values(&self) -> Vec<Suggestion> {
        self.values_at(self.scope.prefix_start, self.compared.as_ref(), "'")
            .unwrap_or_default()
    }

    /// Quotes belong to the suggestion only when the cursor is outside a string.
    fn values_at(
        &self,
        at: usize,
        compared: Option<&ColumnRef>,
        quote: &str,
    ) -> Option<Vec<Suggestion>> {
        let (column, listed): (_, &[String]) = match compared {
            Some(reference) => (self.column_with_values(reference)?, &reference.listed),
            None => {
                let slot = inserted_position(self.tokens, at)?;
                (self.inserted_into(slot)?, &[])
            }
        };

        let suggestions: Vec<_> = column
            .values
            .iter()
            .filter(|value| !listed.contains(value))
            .map(|value| Suggestion {
                label: value.clone(),
                insert: format!("{quote}{}{quote}", value.replace('\'', "''")),
                kind: SuggestionKind::Value,
                detail: column.type_name.to_lowercase(),
                names: Names::Nothing,
                score: Score::default(),
            })
            .collect();
        (!suggestions.is_empty()).then_some(suggestions)
    }

    /// An `IN` list may already contain every allowed value.
    pub(super) fn has_remaining_values(&self, reference: &ColumnRef) -> bool {
        self.column_with_values(reference).is_some_and(|column| {
            column
                .values
                .iter()
                .any(|value| !reference.listed.contains(value))
        })
    }

    fn column_with_values(&self, reference: &ColumnRef) -> Option<ColumnOf<'a>> {
        self.resolve_column(reference, |column| !column.values.is_empty())
    }

    /// The column a `VALUES` slot fills: the one the column list names there,
    /// or else the target table's column at that `position`.
    pub(super) fn inserted_into(
        &self,
        (position, column): (usize, Option<String>),
    ) -> Option<ColumnOf<'a>> {
        let columns = self.columns_of(self.target_source()?);
        match column.as_deref() {
            Some(name) => columns
                .into_iter()
                .find(|candidate| candidate.name.eq_ignore_ascii_case(name)),
            None => columns.into_iter().nth(position),
        }
    }

    /// Type hints use the first match. Value completion needs one with listed values.
    pub(super) fn resolve_column(
        &self,
        reference: &ColumnRef,
        accept: impl Fn(&ColumnOf) -> bool,
    ) -> Option<ColumnOf<'a>> {
        let matches =
            |column: &ColumnOf| column.name.eq_ignore_ascii_case(&reference.name) && accept(column);
        let qualifier = reference.qualifier.as_deref();
        if let Some(row) = qualifier.and_then(|name| self.trigger_row(name)) {
            return row.into_iter().find(matches);
        }

        self.scope
            .sources
            .iter()
            .filter(|source| {
                qualifier.is_none()
                    || source
                        .reference_name()
                        .is_some_and(|name| reference.is_of(name))
            })
            .flat_map(|source| self.columns_of(source))
            .find(matches)
    }
}

/// The column compared with whatever starts at byte `at`: the `status` of
/// `o.status = |`, `status IS |`, `status NOT IN ('paid', |` or
/// `CASE status WHEN |`.
pub(super) fn compared_column(statement: Tokens, at: usize) -> Option<ColumnRef> {
    let tokens = statement.before(at);
    let last = tokens.len().checked_sub(1)?;
    let mut listed = Vec::new();
    let column_end = match tokens.kind(last)? {
        TokenKind::Operator if is_comparison(tokens.text_of(last)) => last,
        TokenKind::Word if tokens.is(last, "IS") => last,
        TokenKind::Word if tokens.is(last, "NOT") && tokens.preceded_by(last, "IS") => last - 1,
        TokenKind::Word if tokens.is(last, "WHEN") => return case_subject(tokens),
        TokenKind::OpenParen | TokenKind::Comma => {
            let open = in_list_open(tokens)?;
            listed = listed_strings(statement, open, at);
            let in_at = open - 1;
            if tokens.preceded_by(in_at, "NOT") {
                in_at - 1
            } else {
                in_at
            }
        }
        _ => return None,
    };
    let mut column = column_ref(tokens, column_end)?;
    column.listed = listed;
    Some(column)
}

fn is_comparison(operator: &str) -> bool {
    matches!(operator, "=" | "==" | "<>" | "!=" | "<" | ">" | "<=" | ">=")
}

/// Inside `IN (…)`, after the values already listed: the list's `(`.
fn in_list_open(tokens: Tokens) -> Option<usize> {
    let mut index = tokens.len();
    while index > 0
        && matches!(
            tokens.kind(index - 1),
            Some(TokenKind::String | TokenKind::Comma)
        )
    {
        index -= 1;
    }
    let open = index.checked_sub(1)?;
    let opens_list =
        tokens.kind(open) == Some(TokenKind::OpenParen) && tokens.preceded_by(open, "IN");
    opens_list.then_some(open)
}

/// The column reference ending just before token `end`, under any cast:
/// the `status` of `o.status::text =`.
fn column_ref(tokens: Tokens, mut end: usize) -> Option<ColumnRef> {
    while end >= 2 && tokens.text_of(end - 2) == "::" {
        end -= 2;
    }
    let name = tokens.name(end.checked_sub(1)?)?;
    let qualifier = match end.checked_sub(3) {
        Some(index) if tokens.kind(index + 1) == Some(TokenKind::Dot) => tokens.name(index),
        _ => None,
    };
    Some(ColumnRef {
        qualifier,
        name,
        listed: Vec::new(),
    })
}

/// `CASE column WHEN |`: the column after the innermost open `CASE`.
fn case_subject(tokens: Tokens) -> Option<ColumnRef> {
    let mut ends = 0usize;
    for index in (0..tokens.len()).rev() {
        if tokens.is(index, "END") {
            ends += 1;
        } else if tokens.is(index, "CASE") {
            if ends > 0 {
                ends -= 1;
                continue;
            }
            // The subject runs from after `CASE` to its first `WHEN`.
            let when = (index + 1..tokens.len()).find(|&at| tokens.is(at, "WHEN"))?;
            return column_ref(tokens, when);
        }
    }
    None
}

/// The strings written in the list whose `(` is token `open` of the
/// statement's `tokens`, but for the one starting at `at` (the one being typed).
fn listed_strings(tokens: Tokens, open: usize, at: usize) -> Vec<String> {
    let close = tokens.matching(open).unwrap_or(tokens.len());
    (open + 1..close)
        .filter(|&index| {
            tokens.kind(index) == Some(TokenKind::String) && tokens[index].range.start != at
        })
        .filter_map(|index| crate::quoting::string_value(tokens.text_of(index)))
        .collect()
}

/// At a value's place in an `INSERT`'s `VALUES` row: its position, and the
/// column the column list names there.
pub(super) fn inserted_position(statement: Tokens, at: usize) -> Option<(usize, Option<String>)> {
    let tokens = statement.before(at);
    if !tokens.statement_is_any(&["INSERT", "REPLACE"]) {
        return None;
    }
    // The row's `(`, and how many values precede this one in it.
    let open = tokens.open_at_end()?;
    let position = (open + 1..tokens.len())
        .filter(|&index| {
            tokens.kind(index) == Some(TokenKind::Comma)
                && tokens.depth(index) == tokens.depth(open) + 1
        })
        .count();
    // Back over the rows before it: `VALUES (…), (…), (|`.
    let mut row = open;
    while row >= 2
        && tokens.kind(row - 1) == Some(TokenKind::Comma)
        && tokens.kind(row - 2) == Some(TokenKind::CloseParen)
    {
        row = tokens.matching(row - 2)?;
    }
    if !tokens.preceded_by(row, "VALUES") {
        return None;
    }
    // The column list: `INTO table (a, b, c)`.
    let into = (0..tokens.len()).find(|&index| tokens.is(index, "INTO"))?;
    let list_open = (into + 1..row).find(|&index| tokens.kind(index) == Some(TokenKind::OpenParen));
    let column = list_open.and_then(|list_open| {
        (list_open + 1..row)
            .filter(|&index| tokens.is_name(index))
            .nth(position)
            .and_then(|index| tokens.name(index))
    });
    Some((position, column))
}
