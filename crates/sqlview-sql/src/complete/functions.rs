//! Functions and type names: the dialect's built-in ones, and the database's
//! own functions from the schema.

use super::{Completer, Names, Score, Suggestion, SuggestionKind};
use crate::Dialect;
use crate::schema::Function;

impl Completer<'_> {
    pub(super) fn functions(&self) -> Vec<Suggestion> {
        let dialect_only = match self.dialect {
            Dialect::Sqlite => SQLITE_FUNCTIONS,
            Dialect::Postgres => POSTGRES_FUNCTIONS,
        };
        let lowercase = !self.scope.prefix.chars().any(char::is_uppercase);
        let built_in = COMMON_FUNCTIONS.iter().chain(dialect_only).map(|function| {
            let name = if lowercase {
                function.to_string()
            } else {
                function.to_uppercase()
            };
            Suggestion {
                label: format!("{name}()"),
                insert: format!("{name}("),
                kind: SuggestionKind::Function,
                detail: String::new(),
                names: Names::Nothing,
                score: Score::default(),
            }
        });
        let default = self.dialect.default_namespace();
        let own = self.schema.namespaces.iter().flat_map(|namespace| {
            namespace.functions.iter().map(move |function| {
                let qualified = if namespace.name == default {
                    self.identifier(&function.name)
                } else {
                    format!(
                        "{}.{}",
                        self.identifier(&namespace.name),
                        self.identifier(&function.name)
                    )
                };
                self.function_suggestion(function, &qualified)
            })
        });
        own.chain(built_in).collect()
    }

    /// Functions, but no aggregates: for `WHERE`, `ON` and `GROUP BY`.
    pub(super) fn functions_but_aggregates(&self) -> Vec<Suggestion> {
        self.functions()
            .into_iter()
            .filter(|function| !Self::is_aggregate(&function.label))
            .collect()
    }

    /// The database's own functions in `namespace`, for after `namespace.`.
    /// Where a table goes, only those that return rows.
    pub(super) fn functions_in(&self, namespace: &str, table_position: bool) -> Vec<Suggestion> {
        self.schema
            .namespaces
            .iter()
            .filter(|candidate| candidate.name.eq_ignore_ascii_case(namespace))
            .flat_map(|namespace| &namespace.functions)
            .filter(|function| !table_position || returns_rows(function))
            .map(|function| self.function_suggestion(function, &self.identifier(&function.name)))
            .collect()
    }

    /// Whether the word before `qualifier.` puts a table here: `FROM`, `JOIN`, …
    pub(super) fn typing_a_table(&self) -> bool {
        self.word_before_qualifier_is(&["FROM", "JOIN", "INTO", "UPDATE", "TABLE", "USING"])
            || self
                .token_before_qualifier()
                .is_some_and(|index| self.tokens.kind(index) == Some(crate::TokenKind::Comma))
    }

    /// A function of the database, written `written`, showing its signature.
    fn function_suggestion(&self, function: &Function, written: &str) -> Suggestion {
        Suggestion {
            label: format!("{}()", function.name),
            // Overloads differ only in their detail; the menu keeps the first.
            insert: format!("{written}("),
            kind: SuggestionKind::Function,
            detail: format!("({}) → {}", function.arguments, function.result),
            names: Names::Nothing,
            score: Score::default(),
        }
    }

    /// Type names, for `CAST(x AS |` and `x::|`.
    pub(super) fn types(&self) -> Vec<Suggestion> {
        let types = match self.dialect {
            Dialect::Postgres => POSTGRES_TYPES,
            Dialect::Sqlite => SQLITE_TYPES,
        };
        types
            .iter()
            .map(|name| Suggestion {
                label: name.to_string(),
                insert: name.to_string(),
                kind: SuggestionKind::Keyword,
                detail: "type".into(),
                names: Names::Nothing,
                score: Score::default(),
            })
            .collect()
    }
}

pub(super) const COMMON_FUNCTIONS: &[&str] = &[
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "coalesce",
    "nullif",
    "lower",
    "upper",
    "length",
    "trim",
    "replace",
    "substr",
    "round",
    "abs",
    "cast",
    "random",
    "row_number",
    "rank",
    "dense_rank",
    "ntile",
    "first_value",
    "last_value",
    "nth_value",
    "lag",
    "lead",
    "percent_rank",
    "cume_dist",
];

pub(super) const SQLITE_FUNCTIONS: &[&str] = &[
    "date",
    "datetime",
    "strftime",
    "julianday",
    "ifnull",
    "group_concat",
    "instr",
    "printf",
    "json_extract",
    "typeof",
    "last_insert_rowid",
    "changes",
    "total_changes",
    "unixepoch",
    "randomblob",
    "hex",
    "quote",
    "iif",
    "json",
    "json_object",
    "json_array",
    "json_group_array",
];

pub(super) const POSTGRES_FUNCTIONS: &[&str] = &[
    "now",
    "date_trunc",
    "extract",
    "to_char",
    "string_agg",
    "array_agg",
    "jsonb_build_object",
    "json_agg",
    "generate_series",
    "greatest",
    "least",
    "concat",
    "split_part",
    "age",
];

/// Whether a function returns rows, so it can stand where a table does.
fn returns_rows(function: &Function) -> bool {
    let result = function.result.trim_start().to_ascii_uppercase();
    result.starts_with("SETOF") || result.starts_with("TABLE")
}

const POSTGRES_TYPES: &[&str] = &[
    "integer",
    "bigint",
    "smallint",
    "numeric",
    "real",
    "double precision",
    "text",
    "varchar",
    "char",
    "boolean",
    "date",
    "time",
    "timestamp",
    "timestamptz",
    "interval",
    "uuid",
    "json",
    "jsonb",
    "bytea",
    "inet",
];

const SQLITE_TYPES: &[&str] = &["INTEGER", "REAL", "TEXT", "BLOB", "NUMERIC"];
