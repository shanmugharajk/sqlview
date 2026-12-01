//! What the context prefers when several suggestions match equally well.
//!
//! The matcher ([`super::matching`]) ranks by how well a suggestion fits
//! what's typed. This tags, as reasons that outrank a suggestion's kind,
//! what an expert would reach for at this spot:
//!
//! - a value of the type expected: after `expires_at < `, other timestamps
//!   and `now()`; after `is_active = `, `true`; inside `lower(`, text columns;
//!   inside `sum(`, numbers that aren't keys;
//! - in `HAVING`, aggregates; in `WHERE`, `ON` and `GROUP BY`, no aggregates
//!   at all, since they aren't allowed there;
//! - after `timestamp - `, `INTERVAL`.

use super::matching::Reason;
use super::{Completer, Suggestion, SuggestionKind};
use crate::clause::Clause;

/// The broad kind of value a column holds, read from its type's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    Temporal,
    Boolean,
    Number,
    Text,
}

impl Family {
    pub(super) fn of(type_name: &str) -> Option<Family> {
        let name = type_name.to_ascii_lowercase();
        let has = |part: &str| name.contains(part);
        if has("timestamp") || has("date") || has("time") {
            Some(Family::Temporal)
        } else if has("bool") {
            Some(Family::Boolean)
        } else if has("int")
            || has("numeric")
            || has("decimal")
            || has("real")
            || has("double")
            || has("float")
            || has("money")
            || has("serial")
        {
            Some(Family::Number)
        } else if has("char") || has("text") || has("citext") {
            Some(Family::Text)
        } else {
            None
        }
    }
}

/// Aggregate and window functions: wanted in `HAVING`, not allowed in `WHERE`.
const AGGREGATES: &[&str] = &[
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "string_agg",
    "array_agg",
    "json_agg",
    "group_concat",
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

/// Whether a column's name says it's a key: `id`, or `…_id`, in any case.
fn is_key_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    name.eq_ignore_ascii_case("id")
        || (bytes.len() >= 3 && bytes[bytes.len() - 3..].eq_ignore_ascii_case(b"_id"))
}

/// Functions whose arguments are of one family.
const TAKES_TEMPORAL: &[&str] = &[
    "date_trunc",
    "extract",
    "age",
    "to_char",
    "strftime",
    "date",
    "datetime",
];
const TAKES_TEXT: &[&str] = &[
    "lower",
    "upper",
    "trim",
    "length",
    "string_agg",
    "initcap",
    "replace",
    "substr",
    "group_concat",
];
const TAKES_NUMBER: &[&str] = &["sum", "avg"];

/// What the context prefers here.
#[derive(Debug, Default)]
pub(super) struct Preferences {
    /// Values of this family: columns, and fitting literals or functions.
    family: Option<Family>,
    /// Whether the value is being assigned (`SET x = |`, a `VALUES` slot),
    /// where `now()` is likelier than another column.
    assigning: bool,
    /// The column compared with, which isn't worth offering against itself.
    compared: Option<String>,
    /// In `HAVING`: aggregates first.
    aggregates: bool,
    /// After `timestamp - `: `INTERVAL`.
    interval: bool,
    /// Where a table goes: those with the most of the columns the statement
    /// already names (`SELECT email, last_login_at FROM |` → `users`).
    tables: Vec<String>,
    /// Where a table goes (not after `JOIN`, where join clauses lead): CTEs first.
    ctes_first: bool,
}

impl Preferences {
    /// The reason the context prefers `suggestion`, if it does.
    pub(super) fn reason_for(&self, suggestion: &Suggestion) -> Option<Reason> {
        let name = suggestion.label.trim_end_matches("()");
        let is = |words: &[&str]| words.iter().any(|word| word.eq_ignore_ascii_case(name));
        match suggestion.kind {
            SuggestionKind::Table | SuggestionKind::View => {
                if self.ctes_first && suggestion.is_cte() {
                    Some(Reason::CteHere)
                } else {
                    let has_written_columns = self
                        .tables
                        .iter()
                        .any(|table| table.eq_ignore_ascii_case(&suggestion.label));
                    has_written_columns.then_some(Reason::HasWrittenColumns)
                }
            }
            SuggestionKind::Function if self.aggregates => {
                is(AGGREGATES).then_some(Reason::Aggregate)
            }
            SuggestionKind::Function => {
                let fits = self.family == Some(Family::Temporal)
                    && is(&["now", "current_timestamp", "current_date"]);
                fits.then_some(Reason::FitsType)
            }
            SuggestionKind::Keyword | SuggestionKind::Expected => {
                if self.family == Some(Family::Boolean) && is(&["true", "false"]) {
                    Some(Reason::FitsType)
                } else {
                    (self.interval && is(&["interval"])).then_some(Reason::Interval)
                }
            }
            SuggestionKind::Column => {
                let column = suggestion.column().unwrap_or_default();
                let fits = self.family.is_some()
                    && !self.assigning
                    && Family::of(&suggestion.detail) == self.family
                    && !self
                        .compared
                        .as_deref()
                        .is_some_and(|compared| compared.eq_ignore_ascii_case(column))
                    // A key is a number, not a quantity: `sum(id)` means nothing.
                    && !(self.family == Some(Family::Number) && is_key_name(column));
                fits.then_some(Reason::FitsType)
            }
            _ => None,
        }
    }
}

impl Completer<'_> {
    /// What the context prefers at the cursor.
    pub(super) fn preferences(&self) -> Preferences {
        let at = self.scope.prefix_start;
        let before = self.before();
        let clause = self.clause();
        let mut preferences = Preferences {
            aggregates: clause == Some(Clause::Having),
            tables: self.tables_with_written_columns(),
            ctes_first: self.scope.context == crate::scope::Context::Table,
            ..Preferences::default()
        };
        let after_plus_or_minus = before
            .len()
            .checked_sub(1)
            .is_some_and(|last| matches!(before.text_of(last), "-" | "+"));
        if after_plus_or_minus {
            preferences.interval = true;
            return preferences;
        }
        // A value compared with, or assigned to, a column.
        if let Some(compared) = &self.compared {
            preferences.assigning = self.in_assignment();
            // Against a key, the key's partner leads (offered as a join), not
            // any number of the same type.
            // A column with allowed values gets those first, not other columns.
            let has_partner = is_key_name(&compared.name) || !self.key_partners().is_empty();
            if !has_partner && self.quoted_values().is_empty() {
                preferences.family = self.type_of(compared.qualifier.as_deref(), &compared.name);
            }
            preferences.compared = Some(compared.name.clone());
            return preferences;
        }
        if let Some((position, column)) = super::values::inserted_position(self.tokens, at) {
            preferences.assigning = true;
            preferences.family = self.inserted_type(position, column.as_deref());
            return preferences;
        }
        // An argument of a function that takes one family (not its `ORDER BY`).
        if let Some(function) = self
            .enclosing_function()
            .filter(|_| clause != Some(Clause::OrderBy))
        {
            let takes = |list: &[&str]| list.iter().any(|name| name.eq_ignore_ascii_case(function));
            preferences.family = if takes(TAKES_TEMPORAL) {
                Some(Family::Temporal)
            } else if takes(TAKES_TEXT) {
                Some(Family::Text)
            } else if takes(TAKES_NUMBER) {
                Some(Family::Number)
            } else {
                None
            };
        }
        preferences
    }

    /// The tables having the most of the columns the statement names
    /// outside of its tables, where a table is being typed.
    fn tables_with_written_columns(&self) -> Vec<String> {
        // Only for a query's first table, with no CTE that could be meant.
        let first_table = self.scope.context == crate::scope::Context::Table
            && self.settled_sources().next().is_none()
            && self.scope.ctes.is_empty();
        if !first_table {
            return Vec::new();
        }
        let tokens = self.tokens;
        let words: Vec<&str> = (0..tokens.len())
            .filter_map(|index| tokens.word(index))
            .filter(|word| word.len() > 2 && !crate::is_keyword(word, self.dialect))
            .collect();
        let mut best = 0;
        let mut tables = Vec::new();
        for (_, relation) in self.schema.relations() {
            let named = relation
                .columns
                .iter()
                .filter(|column| {
                    column.name != "id"
                        && words
                            .iter()
                            .any(|word| word.eq_ignore_ascii_case(&column.name))
                })
                .count();
            if named > best {
                best = named;
                tables.clear();
            }
            if named == best && named > 0 {
                tables.push(relation.name.clone());
            }
        }
        tables
    }

    /// Whether aggregates are allowed at the cursor: not in `WHERE`, `ON`
    /// or `GROUP BY`.
    pub(super) fn aggregates_allowed(&self) -> bool {
        !matches!(
            self.clause(),
            Some(Clause::Where | Clause::On | Clause::GroupBy)
        )
    }

    /// Whether `name` is an aggregate or window function.
    pub(super) fn is_aggregate(name: &str) -> bool {
        AGGREGATES.contains(&name.trim_end_matches("()").to_ascii_lowercase().as_str())
    }

    /// The family of `qualifier.name`'s type, among the query's sources.
    fn type_of(&self, qualifier: Option<&str>, name: &str) -> Option<Family> {
        let row = qualifier.and_then(|qualifier| self.trigger_row(qualifier));
        let columns = row.unwrap_or_else(|| {
            self.scope
                .sources
                .iter()
                .filter(|source| {
                    qualifier.is_none_or(|qualifier| {
                        source
                            .reference_name()
                            .is_some_and(|reference| reference.eq_ignore_ascii_case(qualifier))
                    })
                })
                .flat_map(|source| self.columns_of(source))
                .collect()
        });
        columns
            .iter()
            .find(|column| column.name.eq_ignore_ascii_case(name))
            .and_then(|column| Family::of(column.type_name))
    }

    /// The family of the column a `VALUES` slot fills.
    fn inserted_type(&self, position: usize, column: Option<&str>) -> Option<Family> {
        Family::of(self.inserted_into(position, column)?.type_name)
    }
}
