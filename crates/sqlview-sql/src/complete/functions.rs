//! Functions and type names: the dialect's built-in ones, and the database's
//! own functions from the schema. Each shows its arguments beside it; one
//! that takes none is written whole (`now()`), the others up to their `(`.

use super::{Completer, Names, Score, Suggestion, SuggestionKind};
use crate::Dialect;
use crate::schema::Function;

impl Completer<'_> {
    pub(super) fn functions(&self) -> Vec<Suggestion> {
        let lowercase = !self.scope.prefix.chars().any(char::is_uppercase);
        let built_in = built_in_functions(self.dialect).map(|(name, arguments)| {
            let name = if lowercase {
                name.to_string()
            } else {
                name.to_uppercase()
            };
            let insert = if arguments.is_empty() {
                format!("{name}()")
            } else {
                format!("{name}(")
            };
            Suggestion {
                label: format!("{name}()"),
                insert,
                kind: SuggestionKind::Function,
                detail: format!("({arguments})"),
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

/// A function built into the database.
pub(super) struct BuiltIn {
    name: &'static str,
    /// Its arguments, as its documentation names them, optional ones in
    /// brackets. Empty when it takes none.
    arguments: &'static str,
}

/// The built-in function `name`, taking `arguments`.
const fn built_in(name: &'static str, arguments: &'static str) -> BuiltIn {
    BuiltIn { name, arguments }
}

/// Functions both databases have, with the same arguments.
pub(super) const COMMON_FUNCTIONS: &[BuiltIn] = &[
    built_in("count", "expression"),
    built_in("sum", "expression"),
    built_in("avg", "expression"),
    built_in("min", "expression"),
    built_in("max", "expression"),
    built_in("coalesce", "value, …"),
    built_in("nullif", "value, value"),
    built_in("lower", "string"),
    built_in("upper", "string"),
    built_in("length", "string"),
    built_in("trim", "string [, characters]"),
    built_in("replace", "string, from, to"),
    built_in("substr", "string, start [, length]"),
    built_in("round", "number [, digits]"),
    built_in("abs", "number"),
    built_in("cast", "expression AS type"),
    built_in("random", ""),
    built_in("row_number", ""),
    built_in("rank", ""),
    built_in("dense_rank", ""),
    built_in("ntile", "buckets"),
    built_in("first_value", "value"),
    built_in("last_value", "value"),
    built_in("nth_value", "value, n"),
    built_in("lag", "value [, offset [, default]]"),
    built_in("lead", "value [, offset [, default]]"),
    built_in("percent_rank", ""),
    built_in("cume_dist", ""),
];

pub(super) const SQLITE_FUNCTIONS: &[BuiltIn] = &[
    built_in("date", "[time_value, modifier, …]"),
    built_in("datetime", "[time_value, modifier, …]"),
    built_in("strftime", "format, time_value, modifier, …"),
    built_in("julianday", "[time_value, modifier, …]"),
    built_in("ifnull", "value, value"),
    built_in("group_concat", "expression [, separator]"),
    built_in("instr", "string, substring"),
    built_in("printf", "format, …"),
    built_in("json_extract", "json, path, …"),
    built_in("typeof", "value"),
    built_in("last_insert_rowid", ""),
    built_in("changes", ""),
    built_in("total_changes", ""),
    built_in("unixepoch", "[time_value, modifier, …]"),
    built_in("randomblob", "n"),
    built_in("hex", "value"),
    built_in("quote", "value"),
    built_in("iif", "condition, if_true, if_false"),
    built_in("json", "json"),
    built_in("json_object", "label, value, …"),
    built_in("json_array", "value, …"),
    built_in("json_group_array", "value"),
];

pub(super) const POSTGRES_FUNCTIONS: &[BuiltIn] = &[
    built_in("now", ""),
    built_in("date_trunc", "unit, timestamp [, time_zone]"),
    built_in("extract", "field FROM source"),
    built_in("to_char", "value, format"),
    built_in("string_agg", "value, delimiter"),
    built_in("array_agg", "value"),
    built_in("jsonb_build_object", "key, value, …"),
    built_in("json_agg", "value"),
    built_in("generate_series", "start, stop [, step]"),
    built_in("greatest", "value, …"),
    built_in("least", "value, …"),
    built_in("concat", "value, …"),
    built_in("split_part", "string, delimiter, n"),
    built_in("age", "timestamp [, timestamp]"),
];

/// The functions built into `dialect`'s database, as their names and
/// arguments, for checking them against a real one.
#[doc(hidden)]
pub fn built_in_functions(dialect: Dialect) -> impl Iterator<Item = (&'static str, &'static str)> {
    let dialect_only = match dialect {
        Dialect::Sqlite => SQLITE_FUNCTIONS,
        Dialect::Postgres => POSTGRES_FUNCTIONS,
    };
    COMMON_FUNCTIONS
        .iter()
        .chain(dialect_only)
        .map(|function| (function.name, function.arguments))
}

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
