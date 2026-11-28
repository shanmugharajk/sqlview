//! The values a column allows: `status = '|` offers `pending`, `paid`, …
//!
//! The schema knows them for enum columns and for columns a `CHECK (… IN …)`
//! restricts. They're offered after `column =` (also `<>`, `!=`) and inside
//! `column IN (…)`: as bare text inside a string the user has opened, and
//! already quoted where no string has been started yet.

use super::rank::rank;
use super::{Completer, Completions, Suggestion, SuggestionKind, statement_and_trigger};
use crate::schema::Schema;
use crate::scope::{analyze, is_closed};
use crate::{Dialect, Token, TokenKind, tokenize};

/// A column named in the query, as `qualifier.name` or `name`.
pub(super) struct ColumnRef {
    pub(super) qualifier: Option<String>,
    pub(super) name: String,
}

/// Completions when the cursor is inside a string being compared with a
/// column that lists its values. `None` anywhere else.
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
    let (statement, trigger) = statement_and_trigger(text, string.range.start, dialect);
    let statement_text = &text[statement.clone()];
    let string_start = string.range.start - statement.start;
    let scope = analyze(statement_text, string_start, dialect);
    let mut completer = Completer::new(schema, dialect, &scope, statement_text);
    completer.trigger = trigger;
    let column = compared_column(statement_text, string_start, dialect)?;
    let (values, type_name) = completer.allowed_values(&column)?;

    let closed = is_closed(&text[string.range.clone()]);
    let content_start = string.range.start + 1;
    let replace_end = if closed {
        string.range.end - 1
    } else {
        cursor + word_length(&text[cursor..])
    };
    // An open string gets its closing quote along with the value.
    let closing = if closed { "" } else { "'" };
    let mut suggestions: Vec<Suggestion> = values
        .iter()
        .map(|value| Suggestion {
            label: value.clone(),
            insert: format!("{}{closing}", value.replace('\'', "''")),
            kind: SuggestionKind::Value,
            detail: type_name.to_lowercase(),
        })
        .collect();
    rank(&mut suggestions, &text[content_start..cursor]);
    Some(Completions {
        replace: content_start..replace_end,
        suggestions,
    })
}

impl<'a> Completer<'a> {
    /// Right after `column =` or inside `column IN (`, with no string opened
    /// yet: the column's values, each quoted.
    pub(super) fn quoted_values(&self) -> Vec<Suggestion> {
        let Some(column) = compared_column(self.statement, self.scope.prefix_start, self.dialect)
        else {
            return Vec::new();
        };
        let Some((values, type_name)) = self.allowed_values(&column) else {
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

/// The column compared with whatever starts at byte `at`: the `status` of
/// `o.status = |`, `status <> |` or `status IN ('paid', |`.
pub(super) fn compared_column(statement: &str, at: usize, dialect: Dialect) -> Option<ColumnRef> {
    let tokens: Vec<Token> = tokenize(statement, dialect)
        .into_iter()
        .filter(|token| {
            token.range.end <= at
                && !matches!(
                    token.kind,
                    TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
                )
        })
        .collect();
    let text = |token: &Token| &statement[token.range.clone()];
    let last = tokens.last()?;
    let column_end = match last.kind {
        TokenKind::Operator if matches!(text(last), "=" | "<>" | "!=") => tokens.len() - 1,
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
                && text(&tokens[index - 2]).eq_ignore_ascii_case("IN");
            if !opens_list {
                return None;
            }
            index - 2
        }
        _ => return None,
    };
    let name_token = tokens.get(column_end.checked_sub(1)?)?;
    let name = name_of(text(name_token), name_token.kind)?;
    let qualifier = match column_end.checked_sub(3) {
        Some(index) if tokens[index + 1].kind == TokenKind::Dot => {
            name_of(text(&tokens[index]), tokens[index].kind)
        }
        _ => None,
    };
    Some(ColumnRef { qualifier, name })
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
