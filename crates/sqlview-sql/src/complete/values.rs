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
    ColumnOf, Completer, Completions, Names, Score, Statement, Suggestion, SuggestionKind,
    extra_relations,
};
use crate::quoting::is_closed;
use crate::schema::Schema;
use crate::tokens::Tokens;
use crate::{Dialect, Token, TokenKind, tokenize};

/// A column named in the query, as `qualifier.name` or `name`.
pub(super) struct ColumnRef {
    pub(super) qualifier: Option<String>,
    pub(super) name: String,
    /// Values already written in its `IN (…)` list, not worth offering again.
    pub(super) listed: Vec<String>,
}

impl ColumnRef {
    /// Whether it's written qualified by `qualifier`: a column of that row.
    pub(super) fn is_of(&self, qualifier: &str) -> bool {
        self.qualifier
            .as_deref()
            .is_some_and(|own| own.eq_ignore_ascii_case(qualifier))
    }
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
    lexed: &[Token],
    cursor: usize,
    schema: &Schema,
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
        let end = cursor + word_length(&text[cursor..]);
        let closed = format!("{}'{}", &text[..end], &text[end..]);
        let lexed = tokenize(&closed, dialect);
        let mut completions = inside_string(&closed, &lexed, cursor, schema, dialect)?;
        completions.replace.end = completions.replace.end.min(end);
        for suggestion in &mut completions.suggestions {
            suggestion.insert.push('\'');
        }
        return Some(completions);
    }
    let statement = Statement::around(text, lexed, string.range.start, dialect);
    let scope = statement.analyze(string.range.start, dialect);
    let extra = extra_relations(text, lexed, statement.range.start, dialect);
    let tokens = statement.tokens.all();
    let completer = Completer::new(
        schema,
        dialect,
        &scope,
        tokens,
        &extra,
        statement.trigger.clone(),
    );
    let target = target_at(tokens, statement.offset_of(string.range.start))?;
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
            names: Names::Nothing,
            score: Score::default(),
        })
        .collect();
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
        let Some(target) = target_at(self.tokens, self.scope.prefix_start) else {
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
                names: Names::Nothing,
                score: Score::default(),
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
                let column = self.inserted_into(*position, column.as_deref())?;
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

    /// The column a `VALUES` slot fills: the one the column list names there,
    /// or else the target table's column at that `position`.
    pub(super) fn inserted_into(
        &self,
        position: usize,
        column: Option<&str>,
    ) -> Option<ColumnOf<'a>> {
        let columns = self.columns_of(self.target_source()?);
        match column {
            Some(name) => columns
                .into_iter()
                .find(|candidate| candidate.name.eq_ignore_ascii_case(name)),
            None => columns.into_iter().nth(position),
        }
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

/// Where a value starting at byte `at` of the statement goes.
fn target_at(statement: Tokens, at: usize) -> Option<Target> {
    compared_column(statement, at)
        .map(Target::Compared)
        .or_else(|| inserted_column(statement, at))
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
    match inserted_column(statement, at)? {
        Target::Inserted { position, column } => Some((position, column)),
        Target::Compared(_) => None,
    }
}

/// The `INSERT` column a value starting at byte `at` goes into.
fn inserted_column(statement: Tokens, at: usize) -> Option<Target> {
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
    Some(Target::Inserted { position, column })
}

/// The length in bytes of the word `text` starts with.
fn word_length(text: &str) -> usize {
    text.chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum()
}
