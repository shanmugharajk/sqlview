//! Completion: what to suggest at the cursor, from the scope and the schema.
//!
//! The suggestions that make this worth having:
//! - after `alias.`, exactly that table's columns;
//! - in a select list, every visible column, qualified where a name is ambiguous;
//! - after `JOIN`, whole `table alias ON …` clauses built from foreign keys,
//!   declared or, where none are, guessed from column names;
//! - after `ON`, the foreign-key conditions between the newest table and the others.
//!
//! # How a keystroke flows
//!
//! Take `SELECT * FROM sales.orders o JOIN |`. Each step names the function
//! to open.
//!
//! 1. [`complete`] handles the places that aren't plain SQL first: inside a
//!    string (`values::inside_string`), inside a function's SQL body
//!    (`routine::sql_body_around`, which completes the body as a script of
//!    its own), inside a comment, and a quoted name not yet closed.
//! 2. `complete_in` finds the statement around the cursor
//!    (`Statement::around`, which also steps into a trigger's body) and its
//!    scope (`Statement::analyze`, see [`crate::scope`]): here the source
//!    `sales.orders o`, the place `Tables` (from `clause::Place`,
//!    the one answer to "which clause is the cursor in") and the context
//!    `JoinedTable`.
//! 3. `Completer::new` reads what the whole menu depends on once: the
//!    column a value is compared with (`values::compared_column`), and the
//!    subqueries, CTEs and views seen as tables (`derived_relations`).
//! 4. `Completer::wanted` decides what the menu is made of, as data: the
//!    grammar (`next::expected`) says which words may come next; where it
//!    has no opinion, as after `JOIN`, the scope's context decides. Here:
//!    `[JoinClauses, LinkedTables]`.
//! 5. `Completer::candidates` hands each `wanted::Want` to `gather`,
//!    which calls its generator (`join_clauses`, `tables_linked_first`),
//!    and records how often the person typing used each name it offers
//!    (`tag_use`, from the [`Knowledge`] it was handed with the schema).
//! 6. `Completer::tag_with_context` tags what the context prefers
//!    (`preferences.rs`); the generators tagged the rest as they gathered
//!    (a join along a key the query already uses is a `SecondaryJoin`).
//! 7. `matching::rank` drops what doesn't match the word typed and sorts
//!    the rest by one key per suggestion, built from those tags.
//!
//! # Gathering, reading, ordering
//!
//! `Completer` is one type whose methods do one of three things. Where the
//! cursor is decides only *what* is wanted (`wanted.rs`); generators are
//! handed a `wanted::Want` and don't ask where they are.
//!
//! - *gather* suggestions: `tables`, `columns`, `members`, `join_clauses`,
//!   `quoted_values`, `functions`, `keywords`, … each returning a list;
//! - *read what's written*: `qualifier_token`, `compared_with_member`,
//!   `enclosing_function`, `joined_sources`, `target_source`, and in
//!   `sources.rs` what a name in `FROM` stands for. Everything reads the
//!   statement through its tokens (`crate::tokens::Tokens`), never its raw
//!   text, so a keyword inside a string, a comment or a quoted name is never
//!   taken for the statement's own;
//! - *tag* what decides order: the `tag_*` functions give a generator's
//!   suggestions their `matching::Reason`s, `preferences.rs` tags what the
//!   context prefers, and `matching.rs` sorts by them alone, explaining how.
//!
//! # Changing a ranking rule
//!
//! Find the rule from a corpus case that shows it (`tests/completion/`),
//! run the case you have in mind through the probe with `PROBE_WHY=1`
//! (`tests/corpus.rs` says how) to see each suggestion's reasons, change
//! the rule or its `matching::Reason`, and run the corpus: the pass count
//! must not drop.
//! A rule that is a judgement call gets a line in
//! `docs/discussions/completion-rulings.md`, and its comment says why in
//! the terms of the person typing.
//!
//! # Positions
//!
//! Only [`complete`] and `complete_in` hold byte offsets in the whole text
//! (`cursor`, [`Completions::replace`]). Everything past them works in one
//! statement: a byte offset there (`scope.prefix_start`, `Source::position`,
//! a group's range) counts from the statement's start, and
//! `Statement::offset_of` and `Statement::in_text` cross between the two.
//! A token index (`index`, `last`, `open`) counts the statement's meaningful
//! tokens; `Tokens::last_before` finds the token before an offset.
//!
//! # Where things live
//!
//! `Completer`'s methods live with what they suggest:
//!
//! - `statement.rs`: the statement around the cursor, lexed on its own.
//! - `wanted.rs`: what the menu is made of at the cursor, and which
//!   generator gathers each part.
//! - `next/`: the grammar: which keywords can come next (`mod.rs` for
//!   queries, `ddl.rs` for `CREATE`, `ALTER` and `DROP`, `other_statements.rs`
//!   for `PRAGMA`, transactions and the like).
//! - `tables.rs`: tables, views, CTEs and schemas.
//! - `columns.rs`: columns, of everything in scope or of one alias (`members`).
//! - `star.rs`: a select list's `*`, written out as the columns it stands for.
//! - `sources.rs`: what a name in `FROM` stands for and which columns it
//!   provides; subqueries, CTEs and views seen as tables, with their keys.
//! - `joins.rs`: join clauses, `ON` conditions, and the other end of a
//!   foreign key while typing a column (`key_partners`).
//! - `keys.rs`: the foreign keys joins follow: declared, or guessed from a
//!   column's name where none is declared; and the reference columns two
//!   tables share.
//! - `values.rs`: the values an enum or `CHECK` allows, and which column a
//!   value is compared with.
//! - `functions.rs`: functions and type names.
//! - `keyword_suggestions.rs`: keywords, in the case being typed.
//! - `identifiers.rs`: writing a name bare or quoted; schema and window names.
//! - `catalog.rs`: tables beyond the schema: created by the script, or built in.
//! - `trigger.rs`: `NEW` and `OLD` inside a trigger.
//! - `matching.rs`: matching what's typed, the reasons a suggestion ranks
//!   where it does, and the one sort key the menu is ordered by.
//! - `preferences.rs`: what the context prefers among equal matches, and
//!   whether aggregates are allowed here.
//! - `routine.rs`: the SQL inside a function's dollar-quoted body.

mod catalog;
mod columns;
mod functions;
mod identifiers;
mod joins;
mod keys;
mod keyword_suggestions;
mod matching;
mod next;
mod preferences;
mod routine;
mod sources;
mod star;
mod statement;
mod tables;
#[cfg(test)]
mod tests;
mod trigger;
mod values;
mod wanted;

use std::ops::Range;
use std::sync::Arc;

use crate::clause::Clause;
use crate::schema::{Relation, Schema};
use crate::scope::Scope;
use crate::tokens::Tokens;
use crate::usage::Usage;
use crate::{Dialect, Token, TokenKind};
use matching::{Reason, Score, rank};
use statement::Statement;

#[doc(hidden)]
pub use functions::built_in_functions;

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
    /// Why it ranks where it does, tagged where it's gathered.
    score: Score,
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
    /// Why it ranks where it does, in words: `match 1 · Column ·
    /// AlreadySelected`. For the probe.
    #[doc(hidden)]
    pub fn why(&self) -> String {
        matching::explain(self)
    }

    /// Adds a reason to rank it by.
    fn tag(&mut self, reason: Reason) {
        self.score.add(reason);
    }

    /// The column it names, if it names one.
    fn column(&self) -> Option<&str> {
        match self.names {
            Names::Column { name_at } => self.label.get(name_at..),
            _ => None,
        }
    }

    /// The name it's counted under in [`Usage`]: a column's, a table's or a
    /// view's, a function's. Keywords, values and joins have none.
    fn used_name(&self) -> Option<&str> {
        match self.kind {
            SuggestionKind::Column => self.column(),
            SuggestionKind::Table | SuggestionKind::View => Some(&self.label),
            SuggestionKind::Function => Some(self.label.trim_end_matches("()")),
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

/// What a suggestion is. Which kind leads among equal matches is
/// `matching::kind_order`'s to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SuggestionKind {
    /// One of the values a column allows (an enum's, or a `CHECK`'s): only
    /// those can go there, so they lead.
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

impl Completions {
    /// The same completions, for a text that starts `offset` bytes into a larger one.
    fn moved_by(mut self, offset: usize) -> Completions {
        self.replace = self.replace.start + offset..self.replace.end + offset;
        self
    }
}

const MAX_SUGGESTIONS: usize = 200;

/// What completion knows of a database: its structure, and which names the
/// person using it runs queries with.
#[derive(Debug, Clone, Default)]
pub struct Knowledge {
    pub schema: Arc<Schema>,
    pub usage: Arc<Usage>,
}

impl From<Schema> for Knowledge {
    /// A database known by its schema alone.
    fn from(schema: Schema) -> Self {
        Knowledge {
            schema: Arc::new(schema),
            usage: Arc::default(),
        }
    }
}

/// Suggestions for the cursor at byte `cursor` of `text`.
pub fn complete(text: &str, cursor: usize, known: &Knowledge, dialect: Dialect) -> Completions {
    // A cursor from a UTF-16 slip could land inside a character: step back to its start.
    let cursor = text.floor_char_boundary(cursor);
    let lexed = crate::tokenize(text, dialect);
    if let Some(completions) = values::inside_string(text, &lexed, cursor, known, dialect) {
        return completions;
    }
    // A function's body written in SQL is a script of its own.
    if let Some(body) = routine::sql_body_around(text, &lexed, cursor) {
        let completions = complete(&text[body.clone()], cursor - body.start, known, dialect);
        return completions.moved_by(body.start);
    }
    if crate::quoting::inside_text_or_comment(text, &lexed, cursor) {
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
        let mut completions = complete_in(&closed, &lexed, cursor, known, dialect);
        completions.replace.end = completions.replace.end.min(name_end);
        return completions;
    }
    complete_in(text, &lexed, cursor, known, dialect)
}

/// What the menu at byte `cursor` of `text` is made of, in gather order,
/// before any ranking: `columns`, `members(o)`, `expected(BY)`. For tests
/// and probes, to tell a misread position from a misordered menu. Inside a
/// string, where only a column's allowed values go, it's empty.
#[doc(hidden)]
pub fn wanted(text: &str, cursor: usize, known: &Knowledge, dialect: Dialect) -> Vec<String> {
    let cursor = text.floor_char_boundary(cursor);
    let lexed = crate::tokenize(text, dialect);
    if let Some(body) = routine::sql_body_around(text, &lexed, cursor) {
        return wanted(&text[body.clone()], cursor - body.start, known, dialect);
    }
    if crate::quoting::inside_text_or_comment(text, &lexed, cursor) {
        return Vec::new();
    }
    let wanted_in = |text: &str, lexed: &[Token]| {
        let statement = Statement::around(text, lexed, cursor, dialect);
        let extra = extra_relations(text, lexed, statement.range.start, dialect);
        let scope = statement.analyze(cursor, dialect);
        let completer = Completer::new(
            known,
            dialect,
            &scope,
            statement.tokens.all(),
            &extra,
            statement.trigger.clone(),
        );
        completer.wanted().iter().map(ToString::to_string).collect()
    };
    match open_quote_ends(text, &lexed, cursor) {
        Some(name_end) => {
            let closed = format!("{}\"{}", &text[..name_end], &text[name_end..]);
            wanted_in(&closed, &crate::tokenize(&closed, dialect))
        }
        None => wanted_in(text, &lexed),
    }
}

/// The token the cursor is in or right after, by its index. Tokens cover the
/// text end to end, so it's found by bisection, not by reading a long script.
fn token_around(lexed: &[Token], cursor: usize) -> Option<usize> {
    let index = lexed.partition_point(|token| token.range.end < cursor);
    lexed
        .get(index)
        .is_some_and(|token| token.range.start < cursor)
        .then_some(index)
}

/// Where a quoted name that the cursor is in, and that was never closed, ends.
fn open_quote_ends(text: &str, lexed: &[Token], cursor: usize) -> Option<usize> {
    let at = token_around(lexed, cursor)
        .filter(|&index| lexed[index].kind == TokenKind::QuotedIdentifier)?;
    let name_end = cursor
        + text[cursor..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .map(char::len_utf8)
            .sum::<usize>();
    let token = &lexed[at];
    let never_closed = !crate::quoting::is_closed(&text[token.range.clone()]);
    (never_closed || closed_by_a_later_name(text, &lexed[at..], name_end)).then_some(name_end)
}

/// Whether the quoted name `quoted` starts with only looks closed: typed
/// before other quoted names (`ua."dis| FROM "UserAccounts" ua`), it ends at
/// the next one's opening quote, and the statement's last quote is left open.
/// `name_end` is where the word at the cursor ends.
fn closed_by_a_later_name(text: &str, quoted: &[Token], name_end: usize) -> bool {
    let (Some(first), Some(last)) = (quoted.first(), quoted.last()) else {
        return false;
    };
    let runs_past_the_word = name_end + 1 < first.range.end;
    let last_quote_is_open = quoted.len() > 1
        && last.kind == TokenKind::QuotedIdentifier
        && !crate::quoting::is_closed(&text[last.range.clone()]);
    runs_past_the_word && last_quote_is_open
}

/// Completions in `text`, which `lexed` holds the tokens of.
fn complete_in(
    text: &str,
    lexed: &[Token],
    cursor: usize,
    known: &Knowledge,
    dialect: Dialect,
) -> Completions {
    let statement = Statement::around(text, lexed, cursor, dialect);
    let extra = extra_relations(text, lexed, statement.range.start, dialect);
    let scope = statement.analyze(cursor, dialect);
    let completer = Completer::new(
        known,
        dialect,
        &scope,
        statement.tokens.all(),
        &extra,
        statement.trigger.clone(),
    );

    let mut suggestions = completer.candidates();
    if completer.typing_quoted_name() {
        suggestions.retain(|suggestion| {
            !matches!(
                suggestion.kind,
                SuggestionKind::Keyword | SuggestionKind::Expected | SuggestionKind::Function
            )
        });
    }

    rank(&mut suggestions, &scope.prefix);
    suggestions.truncate(MAX_SUGGESTIONS);

    let replaced = completer.replaced(statement.offset_of(cursor));
    Completions {
        replace: statement.in_text(replaced),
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

struct Completer<'a> {
    schema: &'a Schema,
    /// Which names the person typing uses, to rank familiar ones first.
    usage: &'a Usage,
    dialect: Dialect,
    scope: &'a Scope,
    /// The statement's meaningful tokens: everything reads what's written through them.
    tokens: Tokens<'a>,
    /// The column the word being typed is compared with or assigned to, if
    /// any: `status` in `WHERE o.status = |` and in `SET status = |`.
    compared: Option<values::ColumnRef>,
    /// The subqueries, CTEs and views in `FROM`, seen as tables: their
    /// columns, and the foreign keys those columns carry from the tables
    /// they come from.
    derived: Vec<sources::DerivedTable>,
    /// Tables the schema doesn't have: created earlier in the script, or
    /// built into the database. By namespace.
    extra: &'a [(String, Relation)],
    /// The trigger being written, when the statement is a `CREATE TRIGGER`.
    trigger: Option<trigger::Trigger>,
}

impl<'a> Completer<'a> {
    /// A completer for the statement `tokens` are of, at the cursor `scope` is for.
    fn new(
        known: &'a Knowledge,
        dialect: Dialect,
        scope: &'a Scope,
        tokens: Tokens<'a>,
        extra: &'a [(String, Relation)],
        trigger: Option<trigger::Trigger>,
    ) -> Self {
        let mut completer = Completer {
            schema: &known.schema,
            usage: &known.usage,
            dialect,
            scope,
            tokens,
            compared: values::compared_column(tokens, scope.prefix_start),
            derived: Vec::new(),
            extra,
            trigger,
        };
        // Derived tables are read through the completer itself, so they come last.
        completer.derived = completer.derived_relations();
        completer
    }
}

/// Gathering what the menu wants.
impl Completer<'_> {
    /// Everything that may go at the cursor, unranked: what [`Completer::wanted`] asks for.
    fn candidates(&self) -> Vec<Suggestion> {
        let mut suggestions = Vec::new();
        for want in self.wanted() {
            let mut gathered = self.gather(&want);
            if want.ranks_by_use() {
                self.tag_use(&mut gathered);
            }
            suggestions.extend(gathered);
        }
        self.tag_with_context(&mut suggestions);
        suggestions
    }

    /// Records how often the person typing has used each name offered.
    fn tag_use(&self, suggestions: &mut [Suggestion]) {
        if self.usage.is_empty() {
            return;
        }
        for suggestion in suggestions {
            if let Some(name) = suggestion.used_name() {
                let used = self.usage.of(name);
                suggestion.score.set_used(used);
            }
        }
    }

    /// Tags what the context prefers, and while a table's name is typed,
    /// how many words each table's has: `issues` before `issue_events`.
    fn tag_with_context(&self, suggestions: &mut [Suggestion]) {
        let preferences = self.preferences();
        let typing = !self.scope.prefix.is_empty();
        for suggestion in suggestions {
            if let Some(reason) = preferences.reason_for(suggestion) {
                suggestion.tag(reason);
            }
            let is_table = matches!(
                suggestion.kind,
                SuggestionKind::Table | SuggestionKind::View
            );
            if typing && is_table {
                let words = suggestion.label.split('_').count();
                suggestion.score.set_words(words);
            }
        }
    }
}

/// Reading what's written before the cursor.
impl<'a> Completer<'a> {
    /// The clause the word being typed is in.
    fn clause(&self) -> Option<Clause> {
        self.scope.place.clause()
    }

    /// The statement's tokens before the word being typed.
    fn before(&self) -> Tokens<'a> {
        self.tokens.before(self.scope.prefix_start)
    }

    /// What a chosen suggestion replaces, in bytes from the statement's start,
    /// for the cursor at `cursor`: a select list's `*` with its qualifier, or
    /// else the word being typed, all of it when the cursor is mid-word.
    fn replaced(&self, cursor: usize) -> Range<usize> {
        match self.star_at_cursor() {
            Some(star) => star.range,
            None => self.scope.prefix_start..self.scope.word_end.max(cursor),
        }
    }

    /// Whether the word being typed is a quoted name (`"or|`): a name, never
    /// a keyword or a function.
    fn typing_quoted_name(&self) -> bool {
        self.tokens
            .starting_at(self.scope.prefix_start)
            .is_some_and(|index| self.tokens.kind(index) == Some(TokenKind::QuotedIdentifier))
    }

    /// The function whose parentheses the cursor is directly in: `lower(|`.
    fn enclosing_function(&self) -> Option<&'a str> {
        let before = self.before();
        let open = before.open_at_end()?;
        before.word(open.checked_sub(1)?)
    }

    /// Whether a word starting at byte `start` is a query's first sort key:
    /// right after its `ORDER BY`, not a window's or a call's.
    fn starts_sort_keys(&self, start: usize) -> bool {
        let place = self.scope.place;
        let follows_order_by =
            place.is(Clause::OrderBy) && place.keyword() == self.tokens.last_before(start);
        follows_order_by && self.enclosing_function().is_none()
    }

    /// Whether a value at the cursor is assigned to a column, not compared
    /// with one: `SET a = |`, not `SET a = CASE WHEN b = |`.
    fn in_assignment(&self) -> bool {
        let place = self.scope.place;
        let Some(set) = place.keyword().filter(|_| place.is(Clause::Set)) else {
            return false;
        };
        let before = self.before();
        !before
            .same_level_before(before.len())
            .take_while(|&index| index > set)
            .any(|index| before.is_any(index, &["WHEN", "AND", "OR"]))
    }

    /// In `qualifier.|`, the qualifier's token index.
    fn qualifier_token(&self) -> Option<usize> {
        let dot = self.tokens.last_before(self.scope.prefix_start)?;
        (self.tokens.kind(dot) == Some(TokenKind::Dot))
            .then(|| dot.checked_sub(1))
            .flatten()
    }

    /// Where `qualifier.` starts, in bytes from the statement's start, so
    /// what's before it can be read: `WHERE x.id = y.|` compares with `x.id`.
    /// Where the word starts when there's no qualifier.
    fn qualifier_start(&self) -> usize {
        self.qualifier_token()
            .map_or(self.scope.prefix_start, |qualifier| {
                self.tokens[qualifier].range.start
            })
    }

    /// The index of the token just before `qualifier.`.
    fn token_before_qualifier(&self) -> Option<usize> {
        self.qualifier_token()?.checked_sub(1)
    }

    /// Whether the word just before `qualifier.` is one of `keywords`: the
    /// `JOIN` of `JOIN billing.|`.
    fn word_before_qualifier_is(&self, keywords: &[&str]) -> bool {
        self.token_before_qualifier()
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
