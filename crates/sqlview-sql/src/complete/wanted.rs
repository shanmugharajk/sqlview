//! What the menu at the cursor is made of, decided once, as data.
//!
//! [`Completer::wanted`] reads the grammar's expectation (`next::expected`)
//! and the scope's context, and says what goes in the menu, in gather
//! order: `[Values, Partners, Columns, Aliases, Functions, …]` after
//! `WHERE o.status = `, `[Members("o")]` after `o.`. Each generator is then
//! handed one [`Want`] by [`Completer::gather`] and knows nothing of where
//! the cursor is. One printout of the list explains any menu's contents;
//! the corpus checks it with `wants:` lines.

use std::fmt;

use super::keyword_suggestions::{AFTER_TABLE_KEYWORDS, STARTING_KEYWORDS};
use super::next::{self, Next};
use super::{Completer, Suggestion, SuggestionKind};
use crate::scope::Context;

/// One kind of thing the menu at the cursor holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Want {
    /// Keywords the grammar expects right here: `BY` after `GROUP`.
    Expected(&'static [&'static str]),
    /// Keywords that may also come here, behind names.
    Keywords(&'static [&'static str]),
    /// Words exactly as written: pragmas and their values.
    Literal(&'static [&'static str]),
    /// The statements that can start here.
    Statements,
    /// The statements a trigger's body can hold, or its `END`.
    TriggerStatements,
    /// The keywords that can follow a table once two letters show one is meant.
    NextClause,
    /// The keywords that can start an expression: `NOT`, `CASE`, `NULL`, …
    ExpressionStarts,
    /// Tables, views, CTEs and schemas.
    Tables,
    /// Tables, those a foreign key links to the query first.
    LinkedTables,
    /// Tables only (and views when `views`), in `namespace` when given.
    TablesWhere {
        views: bool,
        namespace: Option<String>,
    },
    Views,
    /// Whole `table alias ON …` clauses from foreign keys.
    JoinClauses,
    /// `ON` conditions from foreign keys.
    JoinConditions,
    /// The columns both sides of a `JOIN … USING (` have.
    SharedColumns,
    /// The values the compared or inserted column allows.
    Values,
    /// The other end of the compared column's foreign key.
    Partners,
    /// The columns in scope (but the key's partners, listed before them).
    Columns,
    /// The names of the query's tables, to qualify a column with.
    Aliases,
    /// Functions; without aggregates where they aren't allowed.
    Functions {
        aggregates: bool,
    },
    /// After `qualifier.`: its columns, or a schema's tables.
    Members(String),
    /// Right after a select list's `*` (or `qualifier.*`): the columns it
    /// stands for, written out in its place.
    StarColumns(Option<String>),
    /// The changed table's columns, but those `listed` already, in a list
    /// written in the table's order: `INSERT INTO t (|`.
    TargetColumns(Vec<String>),
    /// The changed table's columns, but those `listed` already, to assign: `SET |`.
    AssignedColumns(Vec<String>),
    /// The columns of the table a `REFERENCES` names.
    ReferencedColumns,
    Types,
    /// The windows the statement names.
    Windows,
    Databases,
    Schemas,
}

impl Want {
    /// Whether the names it offers are ranked by how often they were used.
    /// A list written in the table's order keeps it: `INSERT INTO t (|`
    /// lists the columns in the order its values are written in.
    pub(super) fn ranks_by_use(&self) -> bool {
        !matches!(self, Want::TargetColumns(_))
    }
}

impl fmt::Display for Want {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let words = |words: &[&str]| words.join(" | ");
        match self {
            Want::Expected(keywords) => write!(f, "expected({})", words(keywords)),
            Want::Keywords(keywords) => write!(f, "keywords({})", words(keywords)),
            Want::Literal(literal) => write!(f, "literal({})", words(literal)),
            Want::Statements => f.write_str("statements"),
            Want::TriggerStatements => f.write_str("trigger_statements"),
            Want::NextClause => f.write_str("next_clause"),
            Want::ExpressionStarts => f.write_str("expression_starts"),
            Want::Tables => f.write_str("tables"),
            Want::LinkedTables => f.write_str("linked_tables"),
            Want::TablesWhere { views, namespace } => {
                f.write_str(if *views {
                    "tables_and_views"
                } else {
                    "tables_only"
                })?;
                match namespace {
                    Some(namespace) => write!(f, "({namespace})"),
                    None => Ok(()),
                }
            }
            Want::Views => f.write_str("views"),
            Want::JoinClauses => f.write_str("join_clauses"),
            Want::JoinConditions => f.write_str("join_conditions"),
            Want::SharedColumns => f.write_str("shared_columns"),
            Want::Values => f.write_str("values"),
            Want::Partners => f.write_str("partners"),
            Want::Columns => f.write_str("columns"),
            Want::Aliases => f.write_str("aliases"),
            Want::Functions { aggregates: true } => f.write_str("functions"),
            Want::Functions { aggregates: false } => f.write_str("functions(no aggregates)"),
            Want::Members(qualifier) => write!(f, "members({qualifier})"),
            Want::StarColumns(None) => f.write_str("star_columns"),
            Want::StarColumns(Some(qualifier)) => write!(f, "star_columns({qualifier})"),
            Want::TargetColumns(listed) if listed.is_empty() => f.write_str("target_columns"),
            Want::TargetColumns(listed) => {
                write!(f, "target_columns(besides {})", listed.join(" | "))
            }
            Want::AssignedColumns(listed) if listed.is_empty() => f.write_str("assigned_columns"),
            Want::AssignedColumns(listed) => {
                write!(f, "assigned_columns(besides {})", listed.join(" | "))
            }
            Want::ReferencedColumns => f.write_str("referenced_columns"),
            Want::Types => f.write_str("types"),
            Want::Windows => f.write_str("windows"),
            Want::Databases => f.write_str("databases"),
            Want::Schemas => f.write_str("schemas"),
        }
    }
}

/// Deciding what goes in the menu.
impl Completer<'_> {
    /// What the menu at the cursor is made of, in gather order. The grammar
    /// speaks first; where it has no opinion, the scope's context decides.
    pub(super) fn wanted(&self) -> Vec<Want> {
        // `PRAGMA schema.|`: a pragma's name, not one of the schema's tables.
        let naming_a_pragma =
            self.tokens.is(0, "PRAGMA") && matches!(self.scope.context, Context::Member { .. });
        if naming_a_pragma {
            return vec![Want::Literal(next::PRAGMAS)];
        }
        if let Some(star) = self.star_at_cursor() {
            return vec![Want::StarColumns(star.qualifier)];
        }
        // Inside a string or comment, or after `alias.`, the scope knows best.
        if matches!(
            self.scope.context,
            Context::Nothing | Context::Member { .. }
        ) {
            return self.wanted_by_context();
        }
        let expected = next::expected(
            self.tokens,
            self.scope.place,
            self.scope.prefix_start,
            &self.scope.prefix,
            self.dialect,
        );
        match expected {
            Some(next) => self.wanted_by_grammar(next),
            None => self.wanted_by_context(),
        }
    }

    /// What the grammar's expectation wants.
    fn wanted_by_grammar(&self, next: Next) -> Vec<Want> {
        match next {
            Next::Nothing => Vec::new(),
            Next::Only(keywords) => vec![Want::Expected(keywords)],
            Next::First(keywords) => {
                [vec![Want::Expected(keywords)], self.wanted_by_context()].concat()
            }
            Next::Also(keywords) => {
                [self.wanted_by_context(), vec![Want::Keywords(keywords)]].concat()
            }
            Next::Sources => vec![Want::Aliases],
            Next::TargetColumns { listed } => vec![Want::TargetColumns(listed)],
            Next::AssignedColumns { listed } => vec![Want::AssignedColumns(listed)],
            Next::Types => vec![Want::Types],
            Next::Windows => vec![Want::Windows],
            Next::Literal(words) => vec![Want::Literal(words)],
            Next::Tables { views, namespace } => vec![Want::TablesWhere { views, namespace }],
            Next::Views => vec![Want::Views],
            Next::Databases => vec![Want::Databases],
            Next::Schemas => vec![Want::Schemas],
            Next::ReferencedColumns => vec![Want::ReferencedColumns],
            Next::Expression => vec![
                Want::Keywords(&["NULL", "TRUE", "FALSE", "CURRENT_TIMESTAMP", "CURRENT_DATE"]),
                Want::Functions { aggregates: true },
            ],
            Next::Values => vec![
                Want::Values,
                Want::Expected(&["DEFAULT", "NULL"]),
                Want::Functions { aggregates: true },
            ],
        }
    }

    /// What the scope's context wants, in the order its kinds lead when
    /// ranking leaves them tied.
    fn wanted_by_context(&self) -> Vec<Want> {
        match &self.scope.context {
            Context::Nothing | Context::Keyword => Vec::new(),
            Context::Statement if self.trigger.is_some() => vec![Want::TriggerStatements],
            Context::Statement => vec![Want::Statements],
            Context::Table => vec![Want::Tables],
            // Retyping the table of a join that already has its alias or `ON`:
            // just the table.
            Context::JoinedTable
                if self.join_already_written() || self.joins_without_condition() =>
            {
                vec![Want::LinkedTables]
            }
            Context::JoinedTable => vec![Want::JoinClauses, Want::LinkedTables],
            // Right after a table people often type an alias; offer the next
            // clause only once two letters make the intent clear.
            Context::AfterTable if self.scope.prefix.chars().count() < 2 => Vec::new(),
            Context::AfterTable => vec![Want::NextClause],
            Context::JoinCondition => vec![Want::JoinConditions, Want::Columns],
            Context::SharedColumns => vec![Want::SharedColumns],
            Context::Column => vec![
                Want::Values,
                Want::Partners,
                Want::Columns,
                Want::Aliases,
                Want::Functions {
                    aggregates: self.aggregates_allowed(),
                },
                Want::ExpressionStarts,
            ],
            Context::Member { qualifier } => vec![Want::Members(qualifier.clone())],
        }
    }

    /// The suggestions `want` asks for.
    pub(super) fn gather(&self, want: &Want) -> Vec<Suggestion> {
        match want {
            Want::Expected(keywords) => self.expected_keywords(keywords),
            Want::Keywords(keywords) => self.keywords(keywords),
            Want::Literal(words) => self.literal_words(words),
            Want::Statements => self.keywords(self.statement_keywords()),
            Want::TriggerStatements => self.keywords(&[
                "END",
                "INSERT INTO",
                "UPDATE",
                "DELETE FROM",
                "SELECT",
                "REPLACE INTO",
            ]),
            Want::NextClause => self.keywords(AFTER_TABLE_KEYWORDS),
            Want::ExpressionStarts => self.keywords(STARTING_KEYWORDS),
            Want::Tables => self.tables(),
            Want::LinkedTables => self.tables_linked_first(),
            Want::TablesWhere { views, namespace } => {
                self.tables_where(*views, namespace.as_deref())
            }
            Want::Views => self
                .tables()
                .into_iter()
                .filter(|suggestion| suggestion.kind == SuggestionKind::View)
                .collect(),
            Want::JoinClauses => self.join_clauses(),
            Want::JoinConditions => self.join_conditions(),
            Want::SharedColumns => self.shared_columns(),
            Want::Values => self.quoted_values(),
            Want::Partners => self.key_partners(),
            // A key's partner leads the menu and isn't listed again among the columns.
            Want::Columns => self.columns_besides(&self.key_partners()),
            Want::Aliases => self.source_names(),
            Want::Functions { aggregates: true } => self.functions(),
            Want::Functions { aggregates: false } => self.functions_but_aggregates(),
            Want::Members(qualifier) => self.members(qualifier),
            Want::StarColumns(qualifier) => self.star_columns(qualifier.as_deref()),
            Want::TargetColumns(listed) | Want::AssignedColumns(listed) => {
                self.target_columns(listed)
            }
            Want::ReferencedColumns => self.referenced_table_columns(),
            Want::Types => self.types(),
            Want::Windows => self.windows(),
            Want::Databases => self.databases(),
            Want::Schemas => self.schemas(),
        }
    }
}
