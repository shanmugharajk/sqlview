//! What the context prefers when several suggestions match equally well.
//!
//! The matcher ranks by how well a suggestion fits what's typed. This adds
//! what an expert would reach for at this spot:
//!
//! - a value of the type expected: after `expires_at < `, other timestamps
//!   and `now()`; after `is_active = `, `true`; inside `lower(`, text columns;
//!   inside `sum(`, numbers that aren't keys;
//! - in `HAVING`, aggregates; in `WHERE`, `ON` and `GROUP BY`, no aggregates
//!   at all, since they aren't allowed there;
//! - after `timestamp - `, `INTERVAL`.

use super::next::{self, Clause};
use super::{Completer, Suggestion, SuggestionKind};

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
    /// Whether `suggestion` is what the context wants first.
    pub(super) fn prefer(&self, suggestion: &Suggestion) -> bool {
        let name = suggestion.label.trim_end_matches("()").to_ascii_lowercase();
        match suggestion.kind {
            // A CTE defined right here is likelier than a table of a similar name.
            SuggestionKind::Table | SuggestionKind::View => {
                (self.ctes_first && suggestion.detail == "CTE")
                    || self
                        .tables
                        .iter()
                        .any(|table| table.eq_ignore_ascii_case(&suggestion.label))
            }
            SuggestionKind::Function if self.aggregates => AGGREGATES.contains(&name.as_str()),
            SuggestionKind::Function => {
                self.family == Some(Family::Temporal)
                    && matches!(name.as_str(), "now" | "current_timestamp" | "current_date")
            }
            SuggestionKind::Keyword | SuggestionKind::Expected => {
                (self.family == Some(Family::Boolean) && matches!(name.as_str(), "true" | "false"))
                    || (self.interval && name == "interval")
            }
            SuggestionKind::Column => {
                let column = name.rsplit('.').next().unwrap_or_default();
                let is_key = column == "id" || column.ends_with("_id");
                self.family.is_some()
                    && !self.assigning
                    && Family::of(&suggestion.detail) == self.family
                    && self.compared.as_deref() != Some(column)
                    && !(self.family == Some(Family::Number) && is_key)
            }
            _ => false,
        }
    }
}

impl Completer<'_> {
    /// What the context prefers at the cursor.
    pub(super) fn preferences(&self) -> Preferences {
        let at = self.scope.prefix_start;
        let before = self.statement[..at].trim_end();
        let clause = next::clause(self.statement, at, self.dialect);
        let mut preferences = Preferences {
            aggregates: clause == Clause::Having,
            tables: self.tables_with_written_columns(),
            ctes_first: self.scope.context == crate::scope::Context::Table,
            ..Preferences::default()
        };
        if before.ends_with('-') || before.ends_with('+') {
            preferences.interval = true;
            return preferences;
        }
        // A value compared with, or assigned to, a column.
        if let Some(compared) = super::values::compared_column(self.statement, at, self.dialect) {
            preferences.assigning = clause == Clause::Other && self.in_assignment();
            // Against a key, the key's partner leads (offered as a join), not
            // any number of the same type.
            let name = compared.name.to_ascii_lowercase();
            let is_key = name == "id" || name.ends_with("_id");
            // A column with allowed values gets those first, not other columns.
            if !is_key && self.quoted_values().is_empty() {
                preferences.family = self.type_of(compared.qualifier.as_deref(), &compared.name);
            }
            preferences.compared = Some(compared.name.to_ascii_lowercase());
            return preferences;
        }
        if let Some((position, column)) =
            super::values::inserted_position(self.statement, at, self.dialect)
        {
            preferences.assigning = true;
            preferences.family = self.inserted_type(position, column.as_deref());
            return preferences;
        }
        // An argument of a function that takes one family (not its `ORDER BY`).
        if let Some(function) = self
            .enclosing_function()
            .filter(|_| clause != Clause::OrderBy)
        {
            let takes = |list: &[&str]| list.contains(&function.as_str());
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
        let words: Vec<String> = self
            .statement
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|word| word.len() > 2 && !crate::is_keyword(word, self.dialect))
            .map(str::to_ascii_lowercase)
            .collect();
        let mut best = 0;
        let mut tables = Vec::new();
        for (_, relation) in self.schema.relations() {
            let named = relation
                .columns
                .iter()
                .filter(|column| {
                    column.name != "id" && words.contains(&column.name.to_ascii_lowercase())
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
            next::clause(self.statement, self.scope.prefix_start, self.dialect),
            Clause::Where | Clause::GroupBy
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
        let target = self
            .scope
            .all_sources
            .iter()
            .min_by_key(|source| source.position)?;
        let columns = self.columns_of(target);
        let column = match column {
            Some(name) => columns
                .iter()
                .find(|candidate| candidate.name.eq_ignore_ascii_case(name)),
            None => columns.get(position),
        }?;
        Family::of(column.type_name)
    }

    /// Whether the cursor is on the right of `column = ` in a `SET` list.
    fn in_assignment(&self) -> bool {
        let before = self.statement[..self.scope.prefix_start].to_ascii_uppercase();
        let set = before.rfind("SET");
        let where_ = before.rfind("WHERE");
        set.is_some_and(|set| where_.is_none_or(|where_| where_ < set))
    }

    /// The function whose parentheses the cursor is directly in: `lower(|`.
    pub(super) fn enclosing_function(&self) -> Option<String> {
        let before = &self.statement[..self.scope.prefix_start];
        let mut depth = 0usize;
        for (at, c) in before.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' if depth == 0 => {
                    let name: String = before[..at]
                        .trim_end()
                        .chars()
                        .rev()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    return (!name.is_empty()).then(|| name.to_ascii_lowercase());
                }
                '(' => depth -= 1,
                _ => {}
            }
        }
        None
    }
}
