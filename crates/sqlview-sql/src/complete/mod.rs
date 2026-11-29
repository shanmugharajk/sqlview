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
mod sources;
mod tables;
#[cfg(test)]
mod tests;
mod trigger;
mod values;
mod words;

use std::ops::Range;

use crate::schema::{Relation, Schema};
use crate::scope::{Context, Scope, analyze_lexed};
use crate::tokens::{TokenList, Tokens};
use crate::{Dialect, Token, TokenKind};
use next::{Clause, Next};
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
    /// What it names, for ordering suggestions without reading their labels.
    names: Names,
}

/// What a suggestion names, when ordering it needs to know. Where in the
/// suggestion to find the name is recorded as it's made, so nothing has to
/// be read back out of the text, and nothing more is allocated.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Names {
    /// A column, its own name the label's end from byte `name_at` on:
    /// `o.status` names `status`.
    Column {
        name_at: usize,
    },
    /// A table or view, in the namespace its detail shows.
    Table,
    /// A CTE of the statement.
    Cte,
    Nothing,
}

impl Suggestion {
    /// The column it names, if it names one.
    fn column(&self) -> Option<&str> {
        match self.names {
            Names::Column { name_at } => self.label.get(name_at..),
            _ => None,
        }
    }

    /// The namespace of the table or view it names, if it names one.
    fn namespace(&self) -> Option<&str> {
        (self.names == Names::Table).then_some(self.detail.as_str())
    }

    fn is_cte(&self) -> bool {
        self.names == Names::Cte
    }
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
    let lexed = crate::tokenize(text, dialect);
    if let Some(completions) = values::inside_string(text, &lexed, cursor, schema, dialect) {
        return completions;
    }
    if crate::scope::inside_text_or_comment(text, &lexed, cursor) {
        return Completions {
            replace: cursor..cursor,
            suggestions: Vec::new(),
        };
    }
    // A quoted name still being typed (`ua."dis|`) has no closing quote yet,
    // so it swallows the rest of the query. Read the query as if the quote
    // closed where the name ends.
    if let Some(name_end) = open_quote_ends(text, &lexed, cursor) {
        let closed = format!("{}\"{}", &text[..name_end], &text[name_end..]);
        let lexed = crate::tokenize(&closed, dialect);
        let mut completions = complete_in(&closed, &lexed, cursor, schema, dialect);
        completions.replace.end = completions.replace.end.min(name_end);
        return completions;
    }
    complete_in(text, &lexed, cursor, schema, dialect)
}

/// Where a quoted name that the cursor is in, and that was never closed, ends.
fn open_quote_ends(text: &str, lexed: &[Token], cursor: usize) -> Option<usize> {
    let token = lexed.iter().find(|token| {
        token.kind == TokenKind::QuotedIdentifier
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

/// Completions in `text`, which `lexed` holds the tokens of.
fn complete_in(
    text: &str,
    lexed: &[Token],
    cursor: usize,
    schema: &Schema,
    dialect: Dialect,
) -> Completions {
    let statement = Statement::around(text, lexed, cursor, dialect);
    let extra = extra_relations(text, lexed, statement.range.start, dialect);
    let scope = statement.analyze(cursor, dialect);
    let completer = Completer::new(
        schema,
        dialect,
        &scope,
        statement.tokens.all(),
        &extra,
        statement.trigger.clone(),
    );
    let mut suggestions = completer.candidates();
    // Typing a quoted name (`"or|`): a name, never a keyword or function.
    if text[statement.range.start + scope.prefix_start..].starts_with('"') {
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
    let start = statement.range.start;
    Completions {
        // Accepting mid-word replaces the whole word, not just the part before the cursor.
        replace: start + scope.prefix_start..start + scope.word_end.max(cursor - start),
        suggestions,
    }
}

/// Tables the schema doesn't have but the statement at byte `statement_start`
/// can use: those the script creates before it, and the database's built-in ones.
fn extra_relations(
    text: &str,
    lexed: &[Token],
    statement_start: usize,
    dialect: Dialect,
) -> Vec<(String, Relation)> {
    let before = lexed.partition_point(|token| token.range.end <= statement_start);
    let mut extra = catalog::created_by(&text[..statement_start], &lexed[..before], dialect);
    extra.extend(catalog::built_in(dialect).iter().cloned());
    extra
}

/// The statement to complete in, lexed once: the one around the cursor, or
/// inside a trigger's body, the body statement around it.
struct Statement<'a> {
    /// Its byte range in the whole text.
    range: Range<usize>,
    /// Its tokens, as [`crate::tokenize`] made them.
    lexed: Vec<Token>,
    /// Its meaningful tokens.
    tokens: TokenList<'a>,
    /// The trigger it's in, header or body.
    trigger: Option<trigger::Trigger>,
}

impl<'a> Statement<'a> {
    /// The statement around `cursor` in `text`, which `lexed` holds the tokens of.
    fn around(text: &'a str, lexed: &[Token], cursor: usize, dialect: Dialect) -> Self {
        let statement = Self::lex(text, statement_around(text, lexed, cursor), dialect);
        let start = statement.range.start;
        match trigger::read(statement.tokens.all(), cursor - start) {
            Some((trigger, Some(body))) => Statement {
                trigger: Some(trigger),
                ..Self::lex(text, start + body.start..start + body.end, dialect)
            },
            Some((trigger, None)) => Statement {
                trigger: Some(trigger),
                ..statement
            },
            None => statement,
        }
    }

    fn lex(text: &'a str, range: Range<usize>, dialect: Dialect) -> Self {
        let statement = &text[range.clone()];
        let lexed = crate::tokenize(statement, dialect);
        let tokens = TokenList::from_lexed(statement, &lexed);
        Statement {
            range,
            lexed,
            tokens,
            trigger: None,
        }
    }

    /// The scope at byte `cursor` of the whole text.
    fn analyze(&self, cursor: usize, dialect: Dialect) -> Scope {
        let tokens = self.tokens.all();
        let at = cursor - self.range.start;
        analyze_lexed(tokens.text(), &self.lexed, tokens, at, dialect)
    }
}

/// The statement the cursor is in, extended to the cursor if it's typing past
/// the statement's last token. Empty, at the cursor, when a `;` lies between.
fn statement_around(text: &str, lexed: &[Token], cursor: usize) -> Range<usize> {
    // A real `;`, not one inside a comment or a string.
    let semicolon_between = |range: Range<usize>| {
        lexed.iter().any(|token| {
            token.kind == TokenKind::Semicolon
                && range.start <= token.range.start
                && token.range.end <= range.end
        })
    };
    let statement = match crate::statements::statement_at_lexed(text, lexed, cursor) {
        // The cursor is above the first statement (in a leading comment, say).
        Some(statement) if statement.start > cursor => cursor..cursor,
        Some(statement) if statement.end >= cursor => statement,
        Some(statement) if !semicolon_between(statement.end..cursor) => statement.start..cursor,
        _ => cursor..cursor,
    };
    within_paragraph(text, lexed, statement, cursor)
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
    lexed: &[Token],
    statement: Range<usize>,
    cursor: usize,
) -> Range<usize> {
    let mut start = statement.start;
    let mut end = statement.end;
    let in_statement = lexed
        .iter()
        .filter(|token| statement.start <= token.range.start && token.range.end <= statement.end);
    let mut previous: Option<&Token> = None;
    for token in in_statement {
        let after_blank_line = previous.is_some_and(|previous| {
            previous.kind == TokenKind::Whitespace
                && text[previous.range.clone()].matches('\n').count() >= 2
        });
        let starts_statement = token.kind == TokenKind::Word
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
    /// The statement's meaningful tokens.
    tokens: Tokens<'a>,
    /// The clause the word being typed is in.
    clause: Clause,
    /// The column the word being typed is compared with, if any.
    compared: Option<values::ColumnRef>,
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
    /// A completer for the statement `tokens` are of, at the cursor `scope` is for.
    fn new(
        schema: &'a Schema,
        dialect: Dialect,
        scope: &'a Scope,
        tokens: Tokens<'a>,
        extra: &'a [(String, Relation)],
        trigger: Option<trigger::Trigger>,
    ) -> Self {
        let statement = tokens.text();
        let mut completer = Completer {
            schema,
            dialect,
            scope,
            statement,
            tokens,
            clause: next::clause(tokens, scope.prefix_start, dialect),
            compared: values::compared_column(tokens, scope.prefix_start),
            derived: Vec::new(),
            extra,
            trigger,
            written: joins::plain(statement),
        };
        completer.derived = completer.derived_relations();
        completer
    }
}

/// Reading what's written before the cursor.
impl Completer<'_> {
    /// In `qualifier.|`, the qualifier's token.
    fn qualifier(&self) -> Option<usize> {
        let dot = self
            .tokens
            .ending_by(self.scope.prefix_start)
            .checked_sub(1)?;
        (self.tokens.kind(dot) == Some(TokenKind::Dot))
            .then(|| dot.checked_sub(1))
            .flatten()
    }

    /// Where `qualifier.` starts, in bytes, so what's before it can be read:
    /// `WHERE x.id = y.|` compares with `x.id`.
    fn qualifier_start(&self) -> usize {
        self.qualifier()
            .map_or(self.scope.prefix_start, |qualifier| {
                self.tokens[qualifier].range.start
            })
    }

    /// The token just before `qualifier.`.
    fn before_qualifier(&self) -> Option<usize> {
        self.qualifier()?.checked_sub(1)
    }

    /// Whether the word just before `qualifier.` is one of `keywords`: the
    /// `JOIN` of `JOIN billing.|`.
    fn word_before_qualifier_is(&self, keywords: &[&str]) -> bool {
        self.before_qualifier()
            .is_some_and(|index| self.tokens.is_any(index, keywords))
    }

    /// The column compared with `qualifier.|`: the `TrackId` of `TrackId = NEW.|`.
    fn compared_with_member(&self) -> Option<values::ColumnRef> {
        values::compared_column(self.tokens, self.qualifier_start())
    }
}

/// A column a source provides: its name and type.
struct ColumnOf<'a> {
    name: &'a str,
    type_name: &'a str,
    /// The only values it can hold, when the schema lists them.
    values: &'a [String],
}

impl<'a> ColumnOf<'a> {
    /// The `rowid` every SQLite table has without declaring it.
    const ROWID: ColumnOf<'static> = ColumnOf {
        name: "rowid",
        type_name: "integer",
        values: &[],
    };

    /// A schema relation's columns.
    fn all_of(relation: &'a Relation) -> Vec<ColumnOf<'a>> {
        relation
            .columns
            .iter()
            .map(|column| ColumnOf {
                name: &column.name,
                type_name: &column.type_name,
                values: &column.values,
            })
            .collect()
    }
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
            self.tokens,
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
