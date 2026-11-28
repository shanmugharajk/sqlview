//! Completion: what to suggest at the cursor, from the scope and the schema.
//!
//! The suggestions that make this worth having:
//! - after `alias.`, exactly that table's columns;
//! - in a select list, every visible column, qualified where a name is ambiguous;
//! - after `JOIN`, whole `table alias ON …` clauses built from foreign keys;
//! - after `ON`, the foreign-key conditions between the newest table and the others.

mod catalog;
mod columns;
mod joins;
mod next;
mod rank;
mod ranking;
mod tables;
#[cfg(test)]
mod tests;
mod trigger;
mod values;
mod words;

use std::ops::Range;

use crate::schema::{Relation, Schema};
use crate::scope::{Context, Scope, analyze};
use crate::tokens::TokenList;
use crate::{Dialect, statement_at};
use next::Next;
use rank::rank;
use words::{AFTER_TABLE_KEYWORDS, STARTING_KEYWORDS};

/// One suggestion in the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// What the menu shows.
    pub label: String,
    /// What replaces the word being typed.
    pub insert: String,
    pub kind: SuggestionKind,
    /// A short note shown beside the label: a column's type, a table's schema.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SuggestionKind {
    /// One of the values a column allows (an enum's, or a `CHECK`'s). Listed first.
    Value,
    /// A keyword the grammar expects right here: `BY` after `GROUP`.
    Expected,
    /// A whole join clause or condition from a foreign key.
    Join,
    Column,
    /// A table alias, or a table's name used as its own qualifier.
    Alias,
    Table,
    View,
    Schema,
    Function,
    Keyword,
}

/// The suggestions for a cursor position, and the text they replace.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Completions {
    /// The byte range in the full text that a chosen suggestion replaces.
    pub replace: Range<usize>,
    /// Best first.
    pub suggestions: Vec<Suggestion>,
}

const MAX_SUGGESTIONS: usize = 200;

/// Suggestions for the cursor at byte `cursor` of `text`.
pub fn complete(text: &str, cursor: usize, schema: &Schema, dialect: Dialect) -> Completions {
    // A cursor from a UTF-16 slip could land inside a character: step back to its start.
    let cursor = text.floor_char_boundary(cursor);
    let tokens = crate::tokenize(text, dialect);
    if let Some(completions) = values::inside_string(text, &tokens, cursor, schema, dialect) {
        return completions;
    }
    if crate::scope::inside_text_or_comment(text, &tokens, cursor) {
        return Completions {
            replace: cursor..cursor,
            suggestions: Vec::new(),
        };
    }
    // A quoted name still being typed (`ua."dis|`) has no closing quote yet,
    // so it swallows the rest of the query. Read the query as if the quote
    // closed where the name ends.
    if let Some(name_end) = open_quote_ends(text, &tokens, cursor) {
        let closed = format!("{}\"{}", &text[..name_end], &text[name_end..]);
        let mut completions = complete_in(&closed, cursor, schema, dialect);
        completions.replace.end = completions.replace.end.min(name_end);
        return completions;
    }
    complete_in(text, cursor, schema, dialect)
}

/// Where a quoted name that the cursor is in, and that was never closed, ends.
fn open_quote_ends(text: &str, tokens: &[crate::Token], cursor: usize) -> Option<usize> {
    let token = tokens.iter().find(|token| {
        token.kind == crate::TokenKind::QuotedIdentifier
            && token.range.start < cursor
            && cursor <= token.range.end
    })?;
    if crate::scope::is_closed(&text[token.range.clone()]) {
        return None;
    }
    let name_end = cursor
        + text[cursor..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .map(char::len_utf8)
            .sum::<usize>();
    Some(name_end)
}

fn complete_in(text: &str, cursor: usize, schema: &Schema, dialect: Dialect) -> Completions {
    let (statement, trigger) = statement_and_trigger(text, cursor, dialect);
    let mut extra = catalog::created_by(&text[..statement.start], dialect);
    extra.extend(catalog::built_in(dialect).iter().cloned());
    let scope = analyze(&text[statement.clone()], cursor - statement.start, dialect);
    let mut completer = Completer::new(schema, dialect, &scope, &text[statement.clone()]);
    completer.trigger = trigger;
    completer.extra = &extra;
    let mut suggestions = completer.candidates();
    // Typing a quoted name (`"or|`): a name, never a keyword or function.
    if text[statement.start + scope.prefix_start..].starts_with('"') {
        suggestions.retain(|suggestion| {
            !matches!(
                suggestion.kind,
                SuggestionKind::Keyword | SuggestionKind::Expected | SuggestionKind::Function
            )
        });
    }
    let preferences = completer.preferences();
    rank(&mut suggestions, &scope.prefix, |suggestion| {
        preferences.prefer(suggestion)
    });
    suggestions.truncate(MAX_SUGGESTIONS);
    Completions {
        // Accepting mid-word replaces the whole word, not just the part before the cursor.
        replace: statement.start + scope.prefix_start
            ..statement.start + scope.word_end.max(cursor - statement.start),
        suggestions,
    }
}

/// The statement to complete in: the one around the cursor, or inside a
/// trigger's body, the body statement around it. With the trigger, if any.
fn statement_and_trigger(
    text: &str,
    cursor: usize,
    dialect: Dialect,
) -> (Range<usize>, Option<trigger::Trigger>) {
    let statement = statement_around(text, cursor, dialect);
    let tokens = TokenList::new(&text[statement.clone()], dialect);
    match trigger::read(tokens.all(), cursor - statement.start) {
        Some((trigger, Some(body))) => (
            statement.start + body.start..statement.start + body.end,
            Some(trigger),
        ),
        Some((trigger, None)) => (statement, Some(trigger)),
        None => (statement, None),
    }
}

/// The statement the cursor is in, extended to the cursor if it's typing past
/// the statement's last token. Empty, at the cursor, when a `;` lies between.
fn statement_around(text: &str, cursor: usize, dialect: Dialect) -> Range<usize> {
    let tokens = crate::tokenize(text, dialect);
    // A real `;`, not one inside a comment or a string.
    let semicolon_between = |range: Range<usize>| {
        tokens.iter().any(|token| {
            token.kind == crate::TokenKind::Semicolon
                && range.start <= token.range.start
                && token.range.end <= range.end
        })
    };
    let statement = match statement_at(text, cursor, dialect) {
        // The cursor is above the first statement (in a leading comment, say).
        Some(statement) if statement.start > cursor => cursor..cursor,
        Some(statement) if statement.end >= cursor => statement,
        Some(statement) if !semicolon_between(statement.end..cursor) => statement.start..cursor,
        _ => cursor..cursor,
    };
    within_paragraph(text, &tokens, statement, cursor)
}

/// Statements that can't continue an earlier one, so starting a paragraph
/// with one begins a new statement even without a `;` before it.
const STARTS_ON_ITS_OWN: &[&str] = &[
    "ALTER", "CREATE", "DELETE", "DROP", "INSERT", "TRUNCATE", "UPDATE",
];

/// Scripts often leave out the `;` between statements and separate them by
/// a blank line instead. For completion, a blank line followed by a
/// statement that can't continue the one before (`UPDATE`, `DELETE`, …) ends it.
/// Only real blank lines count, not one inside a string or a comment.
fn within_paragraph(
    text: &str,
    tokens: &[crate::Token],
    statement: Range<usize>,
    cursor: usize,
) -> Range<usize> {
    let mut start = statement.start;
    let mut end = statement.end;
    let in_statement = tokens
        .iter()
        .filter(|token| statement.start <= token.range.start && token.range.end <= statement.end);
    let mut previous: Option<&crate::Token> = None;
    for token in in_statement {
        let after_blank_line = previous.is_some_and(|previous| {
            previous.kind == crate::TokenKind::Whitespace
                && text[previous.range.clone()].matches('\n').count() >= 2
        });
        let starts_statement = token.kind == crate::TokenKind::Word
            && STARTS_ON_ITS_OWN
                .iter()
                .any(|keyword| keyword.eq_ignore_ascii_case(&text[token.range.clone()]));
        previous = Some(token);
        if !after_blank_line || !starts_statement {
            continue;
        }
        let boundary = token.range.start;
        if boundary <= cursor {
            start = boundary;
        } else {
            end = boundary;
            break;
        }
    }
    start..end
}

struct Completer<'a> {
    schema: &'a Schema,
    dialect: Dialect,
    scope: &'a Scope,
    /// The statement's text, to see what's already written.
    statement: &'a str,
    /// The subqueries and CTEs in `FROM`, seen as tables: their columns, and
    /// the foreign keys those columns carry from the tables they come from.
    /// Keyed by where the source is named.
    derived: Vec<(usize, String, Relation)>,
    /// Tables the schema doesn't have: created earlier in the script, or
    /// built into the database. By namespace.
    extra: &'a [(String, Relation)],
    /// The trigger being written, when the statement is a `CREATE TRIGGER`.
    trigger: Option<trigger::Trigger>,
    /// The statement without spaces or double quotes, in lowercase, to check
    /// what's already written; made once per keystroke.
    written: String,
}

impl<'a> Completer<'a> {
    fn new(schema: &'a Schema, dialect: Dialect, scope: &'a Scope, statement: &'a str) -> Self {
        let mut completer = Completer {
            schema,
            dialect,
            scope,
            statement,
            derived: Vec::new(),
            trigger: None,
            written: joins::plain(statement),
            extra: &[],
        };
        completer.derived = completer.derived_relations();
        completer
    }
}

/// A column a source provides: its name and type.
struct ColumnOf<'a> {
    name: &'a str,
    type_name: &'a str,
    /// The only values it can hold, when the schema lists them.
    values: &'a [String],
}

impl<'a> Completer<'a> {
    fn candidates(&self) -> Vec<Suggestion> {
        // `PRAGMA schema.|`: the pragmas, not the schema's tables.
        let in_pragma = self
            .statement
            .trim_start()
            .get(..6)
            .is_some_and(|word| word.eq_ignore_ascii_case("PRAGMA"));
        if in_pragma && matches!(self.scope.context, Context::Member { .. }) {
            return self.literal_words(next::PRAGMAS);
        }
        // Inside a string or comment, or after `alias.`, the scope knows best.
        if matches!(
            self.scope.context,
            Context::Nothing | Context::Member { .. }
        ) {
            return self.by_context();
        }
        let expected = next::expected(
            self.statement,
            self.scope.prefix_start,
            &self.scope.prefix,
            self.dialect,
        );
        match expected {
            None => self.by_context(),
            Some(Next::Nothing) => Vec::new(),
            Some(Next::Only(keywords)) => self.expected_keywords(keywords),
            Some(Next::First(keywords)) => {
                [self.expected_keywords(keywords), self.by_context()].concat()
            }
            Some(Next::TargetColumns { listed }) => self.target_columns(&listed),
            Some(Next::Types) => self.types(),
            Some(Next::Windows) => self.windows(),
            Some(Next::Literal(words)) => self.literal_words(words),
            Some(Next::Tables { views, namespace }) => {
                self.tables_where(views, namespace.as_deref())
            }
            Some(Next::Views) => self
                .tables()
                .into_iter()
                .filter(|suggestion| suggestion.kind == SuggestionKind::View)
                .collect(),
            Some(Next::Databases) => self.databases(),
            Some(Next::Values) => [
                self.quoted_values(),
                self.expected_keywords(&["DEFAULT", "NULL"]),
                self.functions(),
            ]
            .concat(),
        }
    }

    /// What the scope's context offers.
    fn by_context(&self) -> Vec<Suggestion> {
        match &self.scope.context {
            Context::Nothing => Vec::new(),
            // A statement in a trigger's body: the changes a trigger can make, or its end.
            Context::Statement if self.trigger.is_some() => self.keywords(&[
                "END",
                "INSERT INTO",
                "UPDATE",
                "DELETE FROM",
                "SELECT",
                "REPLACE INTO",
            ]),
            Context::Statement => self.keywords(self.statement_keywords()),
            Context::Table => self.tables(),
            // Retyping the table of a join that already has its alias or `ON`:
            // just the table.
            Context::JoinedTable
                if self.join_already_written() || self.joins_without_condition() =>
            {
                self.tables_linked_first()
            }
            Context::JoinedTable => [self.join_clauses(), self.tables_linked_first()].concat(),
            // Right after a table people often type an alias; offer the next
            // clause only once two letters make the intent clear.
            Context::AfterTable if self.scope.prefix.chars().count() < 2 => Vec::new(),
            Context::AfterTable => self.keywords(AFTER_TABLE_KEYWORDS),
            Context::JoinCondition => [self.join_conditions(), self.columns()].concat(),
            Context::SharedColumns => self.shared_columns(),
            Context::Column => [
                self.quoted_values(),
                self.key_partners(),
                self.columns(),
                self.source_names(),
                self.functions_allowed_here(),
                self.keywords(STARTING_KEYWORDS),
            ]
            .concat(),
            Context::Member { qualifier } => self.members(qualifier),
        }
    }
}
