//! Columns: of every table in scope, of one alias, or of a CTE or subquery.

use std::collections::HashMap;
use std::ops::Range;

use super::next::{self, Clause};
use super::tables::relation_kind;
use super::{ColumnOf, Completer, Suggestion, SuggestionKind};
use crate::schema::{ColumnInfo, Relation, Schema};
use crate::scope::{Cte, Source, SourceRelation};

impl<'a> Completer<'a> {
    /// Every visible column. The cursor's own query comes first: its
    /// columns bare, unless more than one of its tables has the name, then
    /// qualified, once per table. An enclosing query's columns (a subquery
    /// can use them) follow, always qualified.
    pub(super) fn columns(&self) -> Vec<Suggestion> {
        let own_group = self
            .scope
            .sources
            .iter()
            .map(|source| source.group.clone())
            .max_by_key(|group| group.start);
        // An `INSERT`'s target is written to, not read: `INSERT INTO t SELECT |`.
        let feeding_an_insert = self.statement_starts_with(&["INSERT", "REPLACE"])
            && next::clause(self.statement, self.scope.prefix_start, self.dialect)
                == Clause::Select;
        let target = feeding_an_insert.then(|| {
            self.scope
                .sources
                .iter()
                .min_by_key(|source| source.position)
        });
        let (own, outer): (Vec<&Source>, Vec<&Source>) = self
            .scope
            .sources
            .iter()
            .filter(|source| {
                target
                    .flatten()
                    .is_none_or(|target| !std::ptr::eq(*source, target))
            })
            .partition(|source| Some(&source.group) == own_group.as_ref());
        let correlated = own_group
            .as_ref()
            .is_some_and(|group| self.is_correlated(group, &outer));
        let own_columns: Vec<(Option<&str>, Vec<ColumnOf>)> = own
            .iter()
            .map(|source| (source.reference_name(), self.columns_of(source)))
            .collect();
        // A correlated subquery uses the outer tables, so a name they share
        // with it is ambiguous to the reader: qualify it.
        let outer_columns: Vec<(Option<&str>, Vec<ColumnOf>)> = if correlated {
            outer
                .iter()
                .map(|source| (source.reference_name(), self.columns_of(source)))
                .collect()
        } else {
            Vec::new()
        };
        let mut times_seen: HashMap<String, usize> = HashMap::new();
        for (_, columns) in own_columns.iter().chain(&outer_columns) {
            for column in columns {
                *times_seen.entry(column.name.to_lowercase()).or_default() += 1;
            }
        }
        if self.scope.sources.is_empty() && !self.scope.prefix.is_empty() {
            return self.columns_anywhere();
        }
        let mut suggestions = Vec::new();
        for (reference, columns) in &own_columns {
            for column in columns {
                let ambiguous = times_seen[&column.name.to_lowercase()] > 1;
                suggestions.push(self.column_suggestion(reference.filter(|_| ambiguous), column));
            }
        }
        // SQLite tables have a `rowid` too: offered once its name is being typed.
        if self.dialect == crate::Dialect::Sqlite && !self.scope.prefix.is_empty() {
            for source in &own {
                if self.resolve_in_schema(source).is_some_and(|(_, relation)| {
                    relation.kind == crate::schema::RelationKind::Table
                }) {
                    let reference = source.reference_name().filter(|_| own.len() > 1);
                    let rowid = ColumnOf {
                        name: "rowid",
                        type_name: "integer",
                        values: &[],
                    };
                    suggestions.push(self.column_suggestion(reference, &rowid));
                }
            }
        }
        // A correlated subquery can use the outer query's columns, qualified.
        if correlated {
            for source in &outer {
                if let Some(reference) = source.reference_name() {
                    for column in self.columns_of(source) {
                        suggestions.push(self.column_suggestion(Some(reference), &column));
                    }
                }
            }
        }
        // `x IN (SELECT |`: the column matching `x` comes first, or when `x`
        // is the outer table's key, the inner key pointing back at it.
        if let Some(compared) = own_group.as_ref().and_then(|group| {
            super::values::compared_column(self.statement, group.start, self.dialect)
        }) {
            let back_references = self.keys_back_to(&outer, &own, &compared.name);
            suggestions.sort_by_key(|suggestion| {
                let name = suggestion.label.rsplit('.').next().unwrap_or_default();
                if back_references
                    .iter()
                    .any(|key| key.eq_ignore_ascii_case(name))
                {
                    0
                } else if name == compared.name {
                    1
                } else {
                    2
                }
            });
        }
        // `coalesce(assignee_id, |`: another key to the same table.
        self.sibling_argument_first(&mut suggestions, &own);
        self.order_for_clause(suggestions)
    }

    /// The columns of `inner` tables whose foreign keys point at the `outer`
    /// table whose primary key is `key`.
    fn keys_back_to(&self, outer: &[&Source], inner: &[&Source], key: &str) -> Vec<String> {
        let Some((outer_namespace, outer_relation)) = outer.iter().find_map(|source| {
            self.resolve_in_schema(source).filter(|(_, relation)| {
                relation.primary_key.len() == 1 && relation.primary_key[0].eq_ignore_ascii_case(key)
            })
        }) else {
            return Vec::new();
        };
        inner
            .iter()
            .filter_map(|source| self.resolve_in_schema(source))
            .flat_map(|(_, relation)| &relation.foreign_keys)
            .filter(|foreign| {
                foreign.columns.len() == 1
                    && foreign
                        .referenced_namespace
                        .eq_ignore_ascii_case(outer_namespace)
                    && foreign
                        .referenced_relation
                        .eq_ignore_ascii_case(&outer_relation.name)
            })
            .map(|foreign| foreign.columns[0].clone())
            .collect()
    }

    /// In `coalesce(a, |` and its kin, columns that are keys to the same table as `a` first.
    fn sibling_argument_first(&self, suggestions: &mut [Suggestion], own: &[&Source]) {
        let Some(function) = self.enclosing_function() else {
            return;
        };
        if !["coalesce", "greatest", "least", "nullif", "ifnull"].contains(&function.as_str()) {
            return;
        }
        let before = &self.statement[..self.scope.prefix_start];
        let Some(previous) = before.rsplit(['(', ',']).nth(1).map(|argument| {
            argument
                .trim()
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_string()
        }) else {
            return;
        };
        let keys: Vec<&crate::schema::ForeignKey> = own
            .iter()
            .filter_map(|source| self.resolve_in_schema(source))
            .flat_map(|(_, relation)| &relation.foreign_keys)
            .filter(|key| key.columns.len() == 1)
            .collect();
        let Some(target) = keys
            .iter()
            .find(|key| key.columns[0].eq_ignore_ascii_case(&previous))
        else {
            return;
        };
        suggestions.sort_by_key(|suggestion| {
            let name = suggestion.label.rsplit('.').next().unwrap_or_default();
            !keys.iter().any(|key| {
                key.referenced_relation == target.referenced_relation
                    && key.columns[0].eq_ignore_ascii_case(name)
                    && !name.eq_ignore_ascii_case(&previous)
            })
        });
    }

    /// Orders columns for the clause being written: in a select list, those
    /// already selected go last; in `GROUP BY`, the selected ones come first;
    /// `ORDER BY` can also use the select list's own names (`headcount`).
    fn order_for_clause(&self, mut suggestions: Vec<Suggestion>) -> Vec<Suggestion> {
        let selected = &self.scope.output_names;
        let is_selected = |suggestion: &Suggestion| {
            let name = suggestion.label.rsplit('.').next().unwrap_or_default();
            selected
                .iter()
                .any(|output| output.eq_ignore_ascii_case(name))
        };
        match next::clause(self.statement, self.scope.prefix_start, self.dialect) {
            Clause::Select => suggestions.sort_by_key(is_selected),
            // The selected columns first, but those already grouped by last.
            Clause::GroupBy => {
                let grouped = self.listed_in_clause("BY");
                suggestions.sort_by_key(|suggestion| {
                    let name = suggestion.label.rsplit('.').next().unwrap_or_default();
                    let is_grouped = grouped.iter().any(|done| done.eq_ignore_ascii_case(name));
                    (is_grouped, !is_selected(suggestion))
                });
            }
            // What people sort a query by: an explicit sort key, then a
            // timestamp. Only for its first sort key, not in a window or call.
            Clause::OrderBy if self.first_sort_key() => {
                suggestions.sort_by_key(|suggestion| {
                    let name = suggestion
                        .label
                        .rsplit('.')
                        .next()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let sort_key = [
                        "order_index",
                        "position",
                        "sort_order",
                        "sort_index",
                        "ordinal",
                        "seq",
                        "rank",
                    ]
                    .contains(&name.as_str());
                    let temporal = super::ranking::Family::of(&suggestion.detail)
                        == Some(super::ranking::Family::Temporal)
                        || name.ends_with("_at")
                        || name.ends_with("_date");
                    if sort_key {
                        0
                    } else if temporal {
                        1
                    } else {
                        2
                    }
                });
                let output_only: Vec<Suggestion> = selected
                    .iter()
                    .filter(|output| {
                        !suggestions.iter().any(|suggestion| {
                            suggestion.label.rsplit('.').next() == Some(output.as_str())
                        })
                    })
                    .map(|output| Suggestion {
                        label: output.clone(),
                        insert: self.identifier(output),
                        kind: SuggestionKind::Column,
                        detail: "output".into(),
                    })
                    .collect();
                suggestions.splice(0..0, output_only);
            }
            Clause::OrderBy => {
                let sorted = self.listed_in_clause("BY");
                suggestions.sort_by_key(|suggestion| {
                    let name = suggestion.label.rsplit('.').next().unwrap_or_default();
                    sorted.iter().any(|done| {
                        done.split_whitespace()
                            .next()
                            .is_some_and(|done| done.eq_ignore_ascii_case(name))
                    })
                });
            }
            Clause::Where | Clause::Having | Clause::Other => {}
        }
        suggestions
    }

    /// Whether the cursor is the first item right after a query's `ORDER BY`.
    fn first_sort_key(&self) -> bool {
        let before = self.statement[..self.scope.prefix_start]
            .trim_end()
            .to_ascii_uppercase();
        before.ends_with("ORDER BY") && self.enclosing_function().is_none()
    }

    /// The names already listed since the last `keyword` before the cursor:
    /// `GROUP BY status, |` → `status`.
    fn listed_in_clause(&self, keyword: &str) -> Vec<String> {
        let before = &self.statement[..self.scope.prefix_start];
        let upper = before.to_ascii_uppercase();
        let Some(at) = rfind_word(&upper, keyword) else {
            return Vec::new();
        };
        before[at + keyword.len()..]
            .split(',')
            .map(|item| {
                item.trim()
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .trim_matches('"')
                    .to_string()
            })
            .filter(|name| !name.is_empty())
            .collect()
    }

    /// The columns of the table the statement changes (`INSERT INTO t`,
    /// `UPDATE t`, `ALTER TABLE t`), leaving out those already `listed`.
    pub(super) fn target_columns(&self, listed: &[String]) -> Vec<Suggestion> {
        let Some(target) = self
            .scope
            .all_sources
            .iter()
            .min_by_key(|source| source.position)
        else {
            return Vec::new();
        };
        let mut suggestions: Vec<Suggestion> = self
            .columns_of(target)
            .iter()
            .filter(|column| {
                !listed
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(column.name))
            })
            .map(|column| self.column_suggestion(None, column))
            .collect();
        let rank = self.target_column_rank(target);
        suggestions.sort_by_key(|suggestion| rank(&suggestion.label.to_lowercase()));
        suggestions
    }

    /// How early a target column is wanted, lower first:
    /// - `INSERT INTO t (|`: a generated integer key last;
    /// - `UPDATE t SET |`: keys last, since data is what changes;
    /// - `ON CONFLICT (|`: the inserted columns first;
    /// - `DO UPDATE SET |`: inserted columns first, the conflict key last.
    fn target_column_rank(&self, target: &Source) -> impl Fn(&str) -> u8 {
        let relation = self.resolve_in_schema(target).map(|(_, relation)| relation);
        let primary_key: Vec<String> = relation
            .map(|relation| {
                relation
                    .primary_key
                    .iter()
                    .map(|column| column.to_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let foreign_keys: Vec<String> = relation
            .map(|relation| {
                relation
                    .foreign_keys
                    .iter()
                    .flat_map(|key| key.columns.iter().map(|column| column.to_lowercase()))
                    .collect()
            })
            .unwrap_or_default();
        let generated_key = relation.and_then(|relation| {
            let [key] = relation.primary_key.as_slice() else {
                return None;
            };
            let column = relation.columns.iter().find(|column| &column.name == key)?;
            (super::ranking::Family::of(&column.type_name) == Some(super::ranking::Family::Number))
                .then(|| key.to_lowercase())
        });
        let upper = self.statement.to_ascii_uppercase();
        let before = upper[..self.scope.prefix_start].to_string();
        let inserted = parenthesized_after(self.statement, &upper, "INTO");
        let conflict_key = parenthesized_after(self.statement, &upper, "CONFLICT");
        let in_conflict_target = before
            .rfind("CONFLICT")
            .is_some_and(|at| before[at..].contains('(') && !before[at..].contains(')'));
        let upsert = upper.contains("CONFLICT") && upper.contains(" DO ");
        let inserting = self.statement_starts_with(&["INSERT", "REPLACE"]);
        let updating = self.statement_starts_with(&["UPDATE"]);
        move |name: &str| {
            if in_conflict_target {
                u8::from(!inserted.iter().any(|column| column == name))
            } else if upsert {
                if conflict_key.iter().any(|column| column == name) {
                    2
                } else {
                    u8::from(!inserted.iter().any(|column| column == name))
                }
            } else if inserting {
                u8::from(generated_key.as_deref() == Some(name))
            } else if updating {
                u8::from(
                    primary_key
                        .iter()
                        .chain(&foreign_keys)
                        .any(|column| column == name),
                )
            } else {
                0
            }
        }
    }

    /// Whether the statement's first word is one of `words`.
    fn statement_starts_with(&self, words: &[&str]) -> bool {
        let first = self
            .statement
            .trim_start()
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or_default();
        words.iter().any(|word| word.eq_ignore_ascii_case(first))
    }

    /// Whether the statement uses `word` as a word anywhere.
    fn statement_mentions(&self, word: &str) -> bool {
        self.statement
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|candidate| candidate.eq_ignore_ascii_case(word))
    }

    /// Whether the subquery in `group` refers to the enclosing query: it
    /// follows `EXISTS` or `LATERAL`, or names an outer table already.
    fn is_correlated(&self, group: &Range<usize>, outer: &[&Source]) -> bool {
        if outer.is_empty() {
            return false;
        }
        let before = self.statement[..group.start].trim_end_matches(['(', ' ', '\n', '\t']);
        let keyword_before = before
            .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
            .next()
            .unwrap_or_default();
        if keyword_before.eq_ignore_ascii_case("EXISTS")
            || keyword_before.eq_ignore_ascii_case("LATERAL")
        {
            return true;
        }
        let inside = self.statement[group.clone()].to_lowercase();
        outer
            .iter()
            .filter_map(|source| source.reference_name())
            .any(|name| mentions_qualifier(&inside, &name.to_lowercase()))
    }

    /// In a trigger, the columns of the row `NEW` or `OLD` (as `qualifier`)
    /// stands for, when the trigger has that row.
    pub(super) fn trigger_row(&self, qualifier: &str) -> Option<Vec<ColumnOf<'a>>> {
        let trigger = self.trigger.as_ref()?;
        let has_row = (qualifier.eq_ignore_ascii_case("NEW") && trigger.has_new)
            || (qualifier.eq_ignore_ascii_case("OLD") && trigger.has_old);
        if !has_row {
            return None;
        }
        let (namespace, name) = &trigger.table;
        let (_, relation) = self.find_relation(namespace.as_deref(), name)?;
        Some(
            relation
                .columns
                .iter()
                .map(|column| ColumnOf {
                    name: &column.name,
                    type_name: &column.type_name,
                    values: &column.values,
                })
                .collect(),
        )
    }

    /// Orders an alias's columns for what's being written:
    /// - in a select list, those already selected go last;
    /// - as a query's first sort key, sort keys and timestamps first;
    /// - after `WHERE x.`, columns with allowed values (a status) first;
    /// - after `x.reporter_id = x.`, the other keys to the same table first.
    fn order_members(&self, suggestions: &mut [Suggestion], source: &Source, qualifier: &str) {
        let before = self.statement[..self.scope.prefix_start]
            .trim_end_matches('.')
            .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '"');
        let compared = super::values::compared_column(self.statement, before.len(), self.dialect);
        let relation = self.resolve_in_schema(source).map(|(_, relation)| relation);
        match next::clause(self.statement, self.scope.prefix_start, self.dialect) {
            Clause::Select => {
                let selected = &self.scope.output_names;
                suggestions.sort_by_key(|suggestion| {
                    selected
                        .iter()
                        .any(|output| output.eq_ignore_ascii_case(&suggestion.label))
                });
            }
            Clause::OrderBy if before.trim_end().to_ascii_uppercase().ends_with("ORDER BY") => {
                suggestions
                    .sort_by_key(|suggestion| sort_key_rank(&suggestion.label, &suggestion.detail));
            }
            Clause::Where if compared.is_none() => {
                let with_values: Vec<&str> = relation
                    .map(|relation| {
                        relation
                            .columns
                            .iter()
                            .filter(|column| !column.values.is_empty())
                            .map(|column| column.name.as_str())
                            .collect()
                    })
                    .unwrap_or_default();
                // The key stays first; a status-like column follows it.
                let key: Vec<&str> = relation
                    .map(|relation| relation.primary_key.iter().map(String::as_str).collect())
                    .unwrap_or_default();
                suggestions.sort_by_key(|suggestion| {
                    let label = suggestion.label.as_str();
                    if key.contains(&label) {
                        0
                    } else if with_values.contains(&label) {
                        1
                    } else {
                        2
                    }
                });
            }
            _ => {}
        }
        // Comparing a key of this same row: its siblings, never itself.
        let same_row = compared.as_ref().filter(|compared| {
            compared
                .qualifier
                .as_deref()
                .is_some_and(|other| other.eq_ignore_ascii_case(qualifier))
        });
        if let (Some(compared), Some(relation)) = (same_row, relation) {
            let target = relation.foreign_keys.iter().find(|key| {
                key.columns.len() == 1 && key.columns[0].eq_ignore_ascii_case(&compared.name)
            });
            let siblings: Vec<&str> = relation
                .foreign_keys
                .iter()
                .filter(|key| {
                    key.columns.len() == 1
                        && target.is_some_and(|target| {
                            target.referenced_relation == key.referenced_relation
                        })
                        && !key.columns[0].eq_ignore_ascii_case(&compared.name)
                })
                .map(|key| key.columns[0].as_str())
                .collect();
            suggestions.sort_by_key(|suggestion| {
                if suggestion.label.eq_ignore_ascii_case(&compared.name) {
                    2
                } else if siblings.contains(&suggestion.label.as_str()) {
                    0
                } else {
                    1
                }
            });
        }
    }

    /// After `TrackId = NEW.|`: the column named like the one compared comes first.
    fn compared_name_first(&self, suggestions: &mut [Suggestion]) {
        let before_member = self.statement[..self.scope.prefix_start]
            .trim_end_matches('.')
            .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '"');
        // In `SET a = NEW.|` it's an assignment, not a comparison: no reordering.
        let nearest_clause = before_member
            .to_ascii_uppercase()
            .split(|c: char| !c.is_alphanumeric())
            .rev()
            .find(|word| ["SET", "WHERE", "ON", "WHEN", "AND", "OR"].contains(word))
            .map(str::to_string);
        if nearest_clause.as_deref() == Some("SET") {
            return;
        }
        // `x.a = x.|` compares within one row; `order_members` handles that.
        let qualifier =
            self.statement[before_member.len()..self.scope.prefix_start].trim_end_matches('.');
        if let Some(compared) =
            super::values::compared_column(self.statement, before_member.len(), self.dialect)
        {
            let same_row = compared
                .qualifier
                .as_deref()
                .is_some_and(|other| other.eq_ignore_ascii_case(qualifier));
            if !same_row {
                suggestions.sort_by_key(|suggestion| {
                    !suggestion.label.eq_ignore_ascii_case(&compared.name)
                });
            }
        }
    }

    /// With no table in the query yet (`SELECT full_n|`): every column in the
    /// schema, once per name, each saying which table has it.
    fn columns_anywhere(&self) -> Vec<Suggestion> {
        // A big schema has tens of thousands of columns: keep only those whose
        // letters the typing could match, once per name, and stop at a menu's worth.
        const ENOUGH: usize = 400;
        let typed = self.scope.prefix.to_ascii_lowercase();
        let could_match = |name: &str| {
            let name = name.to_ascii_lowercase();
            super::rank::is_subsequence(&typed, &name)
        };
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut suggestions = Vec::new();
        for (_, relation) in self.schema.relations() {
            for column in &relation.columns {
                if suggestions.len() >= ENOUGH || !could_match(&column.name) {
                    continue;
                }
                if !seen.insert(column.name.to_ascii_lowercase()) {
                    continue;
                }
                suggestions.push(Suggestion {
                    label: column.name.clone(),
                    insert: self.identifier(&column.name),
                    kind: SuggestionKind::Column,
                    detail: relation.name.clone(),
                });
            }
        }
        suggestions
    }

    /// A column, qualified by `reference` when given.
    fn column_suggestion(&self, reference: Option<&str>, column: &ColumnOf) -> Suggestion {
        let (label, insert) = match reference {
            Some(reference) => (
                format!("{reference}.{}", column.name),
                format!(
                    "{}.{}",
                    self.identifier(reference),
                    self.identifier(column.name)
                ),
            ),
            None => (column.name.to_string(), self.identifier(column.name)),
        };
        Suggestion {
            label,
            insert,
            kind: SuggestionKind::Column,
            detail: column.type_name.to_lowercase(),
        }
    }

    /// Aliases and table names, to start typing `alias.`.
    pub(super) fn source_names(&self) -> Vec<Suggestion> {
        // Rows with names of their own: a trigger's `NEW` and `OLD`, an upsert's `excluded`.
        let mut rows: Vec<&str> = Vec::new();
        if let Some(trigger) = &self.trigger {
            if trigger.has_new {
                rows.push("NEW");
            }
            if trigger.has_old {
                rows.push("OLD");
            }
        }
        if self.statement_mentions("CONFLICT") && self.statement_mentions("DO") {
            rows.push("excluded");
        }
        let rows = rows.into_iter().map(|row| Suggestion {
            label: row.to_string(),
            insert: row.to_string(),
            kind: SuggestionKind::Alias,
            detail: "row".into(),
        });
        rows.chain(self.scope.sources.iter().filter_map(|source| {
            let name = source.reference_name()?;
            Some(Suggestion {
                label: name.to_string(),
                insert: self.identifier(name),
                kind: SuggestionKind::Alias,
                detail: match &source.relation {
                    SourceRelation::Named { name: table, .. } if source.alias.is_some() => {
                        table.clone()
                    }
                    _ => String::new(),
                },
            })
        }))
        .collect()
    }

    /// After `qualifier.`: that alias's or table's columns, or that schema's tables.
    pub(super) fn members(&self, qualifier: &str) -> Vec<Suggestion> {
        // `NEW.` and `OLD.` in a trigger: the row of its table.
        if let Some(columns) = self.trigger_row(qualifier) {
            let mut suggestions: Vec<Suggestion> = columns
                .iter()
                .map(|column| self.column_suggestion(None, column))
                .collect();
            self.compared_name_first(&mut suggestions);
            return suggestions;
        }
        // `ON CONFLICT … DO UPDATE SET x = EXCLUDED.|`: the row that wasn't inserted.
        if qualifier.eq_ignore_ascii_case("EXCLUDED") && self.statement_mentions("CONFLICT") {
            let target = self
                .scope
                .all_sources
                .iter()
                .min_by_key(|source| source.position);
            let mut suggestions: Vec<Suggestion> = target
                .map(|target| {
                    self.columns_of(target)
                        .iter()
                        .map(|column| self.column_suggestion(None, column))
                        .collect()
                })
                .unwrap_or_default();
            // `SET name = EXCLUDED.|`: an upsert copies like to like.
            let before = self.statement[..self.scope.prefix_start]
                .trim_end_matches('.')
                .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
            if let Some(assigned) =
                super::values::compared_column(self.statement, before.len(), self.dialect)
            {
                suggestions.sort_by_key(|suggestion| {
                    !suggestion.label.eq_ignore_ascii_case(&assigned.name)
                });
            }
            return suggestions;
        }
        let source = self.scope.sources.iter().find(|source| {
            source
                .reference_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(qualifier))
        });
        let columns = source
            .map(|source| self.columns_of(source))
            .unwrap_or_default();
        if let Some(source) = source.filter(|_| !columns.is_empty()) {
            // In a join condition, the columns a foreign key links come first.
            let linking = self.linking_columns(source);
            let mut suggestions: Vec<Suggestion> = columns
                .into_iter()
                .map(|column| Suggestion {
                    label: column.name.to_string(),
                    insert: self.identifier(column.name),
                    kind: SuggestionKind::Column,
                    detail: column.type_name.to_lowercase(),
                })
                .collect();
            if self.dialect == crate::Dialect::Sqlite
                && !self.scope.prefix.is_empty()
                && self.resolve_in_schema(source).is_some_and(|(_, relation)| {
                    relation.kind == crate::schema::RelationKind::Table
                })
            {
                suggestions.push(Suggestion {
                    label: "rowid".into(),
                    insert: "rowid".into(),
                    kind: SuggestionKind::Column,
                    detail: "integer".into(),
                });
            }
            suggestions.sort_by_key(|suggestion| {
                linking
                    .iter()
                    .position(|name| name.eq_ignore_ascii_case(&suggestion.label))
                    .unwrap_or(usize::MAX)
            });
            if linking.is_empty() {
                self.compared_name_first(&mut suggestions);
                self.order_members(&mut suggestions, source, qualifier);
            }
            return suggestions;
        }
        // `JOIN billing.|`: whole join clauses for that schema's tables first.
        let schema_joins: Vec<Suggestion> = if self.typing_after_join() {
            self.join_clauses_in(qualifier)
        } else {
            Vec::new()
        };
        let in_namespace: Vec<Suggestion> = self
            .schema
            .relations()
            .filter(|(namespace, _)| namespace.eq_ignore_ascii_case(qualifier))
            .map(|(_, relation)| Suggestion {
                label: relation.name.clone(),
                insert: self.identifier(&relation.name),
                kind: relation_kind(relation),
                detail: qualifier.to_string(),
            })
            .collect();
        let in_namespace = [
            in_namespace,
            self.functions_in(qualifier, self.typing_a_table()),
        ]
        .concat();
        if !in_namespace.is_empty() {
            return [schema_joins, in_namespace].concat();
        }
        // A table used by its full name without being in FROM yet: `orders.`.
        self.find_relation(None, qualifier)
            .map(|(_, relation)| {
                relation
                    .columns
                    .iter()
                    .map(|column| Suggestion {
                        label: column.name.clone(),
                        insert: self.identifier(&column.name),
                        kind: SuggestionKind::Column,
                        detail: column.type_name.to_lowercase(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The columns a source provides, expanding `*` in CTEs and subqueries
    /// where the schema can tell what it stands for.
    pub(super) fn columns_of(&self, source: &'a Source) -> Vec<ColumnOf<'a>> {
        self.columns_of_within(source, 0)
    }

    /// `columns_of`, `depth` CTEs or subqueries deep: a recursive CTE could
    /// otherwise expand itself forever.
    pub(super) fn columns_of_within(&self, source: &'a Source, depth: usize) -> Vec<ColumnOf<'a>> {
        match &source.relation {
            SourceRelation::Derived {
                columns,
                body,
                origins,
                ..
            } => self.named_columns(columns, origins, body, depth),
            SourceRelation::Named { namespace, name } => {
                if namespace.is_none()
                    && let Some(cte) = self.cte(name)
                {
                    return self.named_columns(&cte.columns, &cte.origins, &cte.body, depth);
                }
                self.find_relation(namespace.as_deref(), name)
                    .map(|(_, relation)| {
                        relation
                            .columns
                            .iter()
                            .map(|column| ColumnOf {
                                name: &column.name,
                                type_name: &column.type_name,
                                values: &column.values,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }
        }
    }

    /// Columns a CTE or subquery's select list names. `*` expands to every
    /// column of the tables its body reads, and `t.*` to those of `t`.
    pub(super) fn named_columns(
        &self,
        names: &'a [String],
        origins: &[Option<String>],
        body: &Range<usize>,
        depth: usize,
    ) -> Vec<ColumnOf<'a>> {
        const MAX_DEPTH: usize = 4;
        let body_sources: Vec<&'a Source> = self
            .scope
            .all_sources
            .iter()
            .filter(|source| source.group == *body)
            .collect();
        // What the body reads, worked out once (not once per column, which
        // multiplies through a chain of CTEs).
        let mut body_columns: Option<Vec<ColumnOf<'a>>> = None;
        let mut columns = Vec::new();
        for (position, name) in names.iter().enumerate() {
            if depth >= MAX_DEPTH && name.ends_with('*') {
                continue;
            }
            if name == "*" {
                for source in &body_sources {
                    columns.extend(self.columns_of_within(source, depth + 1));
                }
            } else if let Some(qualifier) = name.strip_suffix(".*") {
                let named = body_sources.iter().find(|source| {
                    source
                        .reference_name()
                        .is_some_and(|reference| reference.eq_ignore_ascii_case(qualifier))
                });
                match named {
                    Some(source) => columns.extend(self.columns_of_within(source, depth + 1)),
                    None => {
                        if let Some((_, relation)) = self.find_relation(None, qualifier) {
                            columns.extend(relation.columns.iter().map(|column| ColumnOf {
                                name: &column.name,
                                type_name: &column.type_name,
                                values: &column.values,
                            }));
                        }
                    }
                }
            } else {
                // A plain column reference keeps that column's type and values.
                let origin = origins
                    .get(position)
                    .cloned()
                    .flatten()
                    .filter(|_| depth < MAX_DEPTH);
                let read = origin.and_then(|origin| {
                    body_columns
                        .get_or_insert_with(|| {
                            body_sources
                                .iter()
                                .flat_map(|source| self.columns_of_within(source, depth + 1))
                                .collect()
                        })
                        .iter()
                        .find(|column| column.name.eq_ignore_ascii_case(&origin))
                        .map(|column| (column.type_name, column.values))
                });
                columns.push(ColumnOf {
                    name,
                    type_name: read.map_or("", |(type_name, _)| type_name),
                    values: read.map_or(&[], |(_, values)| values),
                });
            }
        }
        columns
    }

    pub(super) fn cte(&self, name: &str) -> Option<&'a Cte> {
        self.scope
            .ctes
            .iter()
            .find(|cte| cte.name.eq_ignore_ascii_case(name))
    }

    /// The relation a source reads: a table or view in the schema, or a
    /// subquery or CTE seen as one (in no namespace).
    pub(super) fn resolve_named(&self, source: &Source) -> Option<(&str, &Relation)> {
        if let Some((_, namespace, derived)) = self
            .derived
            .iter()
            .find(|(position, _, _)| *position == source.position)
        {
            return Some((namespace.as_str(), derived));
        }
        self.resolve_in_schema(source)
    }

    /// The schema relation a named source refers to, if it isn't a CTE.
    pub(super) fn resolve_in_schema(&self, source: &Source) -> Option<(&'a str, &'a Relation)> {
        match &source.relation {
            SourceRelation::Named { namespace, name }
                if namespace.is_some() || self.cte(name).is_none() =>
            {
                self.find_relation(namespace.as_deref(), name)
            }
            _ => None,
        }
    }

    /// Every subquery, CTE and view the query reads, seen as a table for
    /// joining: with the foreign keys its columns carry from the tables it
    /// reads, and standing for a table whose primary key it carries.
    /// `(SELECT assignee_id … FROM tasks) j` joins to employees as `tasks`
    /// would; a CTE that selects `GenreId` from `Genre` joins as `Genre` does.
    pub(super) fn derived_relations(&self) -> Vec<(usize, String, Relation)> {
        self.scope
            .all_sources
            .iter()
            .filter_map(|source| {
                let (namespace, relation) = match &source.relation {
                    SourceRelation::Derived {
                        columns,
                        body,
                        origins,
                        ..
                    } => self.lineage(
                        source.reference_name()?,
                        columns,
                        origins,
                        self.readers(body),
                    ),
                    SourceRelation::Named {
                        namespace: None,
                        name,
                    } if self.cte(name).is_some() => self.cte_relation(self.cte(name)?),
                    SourceRelation::Named { .. } => {
                        let (_, view) = self.resolve_in_schema(source)?;
                        self.view_relation(view)?
                    }
                };
                Some((source.position, namespace, relation))
            })
            .collect()
    }

    /// A CTE seen as a table.
    pub(super) fn cte_relation(&self, cte: &Cte) -> (String, Relation) {
        self.lineage(
            &cte.name,
            &cte.columns,
            &cte.origins,
            self.readers(&cte.body),
        )
    }

    /// The schema tables read directly in the query whose group is `body`.
    fn readers(&self, body: &Range<usize>) -> Vec<(&'a str, &'a Relation)> {
        self.scope
            .all_sources
            .iter()
            .filter(|inner| inner.group == *body)
            .filter_map(|inner| self.resolve_in_schema(inner))
            .collect()
    }

    /// A view with a definition and no keys of its own, seen as a table
    /// through the tables its definition reads.
    fn view_relation(&self, view: &Relation) -> Option<(String, Relation)> {
        let definition = view.definition.as_deref()?;
        if view.kind == crate::schema::RelationKind::Table || !view.foreign_keys.is_empty() {
            return None;
        }
        let scope = crate::scope::analyze(definition, definition.len(), self.dialect);
        let readers: Vec<(&'a str, &'a Relation)> = scope
            .sources
            .iter()
            .filter_map(|source| match &source.relation {
                SourceRelation::Named { namespace, name } => {
                    self.find_relation(namespace.as_deref(), name)
                }
                SourceRelation::Derived { .. } => None,
            })
            .collect();
        let columns: Vec<String> = view
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect();
        let (namespace, relation) = self.lineage(&view.name, &columns, &[], readers);
        let carries_keys = !relation.foreign_keys.is_empty() || !relation.primary_key.is_empty();
        carries_keys.then_some((namespace, relation))
    }

    /// The table-like relation `name` makes of output `columns` (each plainly
    /// reading the column in `origins`, or one of its own name) over `readers`.
    fn lineage(
        &self,
        name: &str,
        columns: &[String],
        origins: &[Option<String>],
        readers: Vec<(&'a str, &'a Relation)>,
    ) -> (String, Relation) {
        let origin = |position: usize| -> &str {
            origins
                .get(position)
                .and_then(Option::as_deref)
                .unwrap_or(&columns[position])
        };
        // Output column `position` reads `column` of `relation`.
        let output_reading = |relation: &Relation, column: &str| {
            (0..columns.len()).find(|&position| {
                origin(position).eq_ignore_ascii_case(column)
                    && relation
                        .columns
                        .iter()
                        .any(|own| own.name.eq_ignore_ascii_case(column))
            })
        };
        let mut foreign_keys = Vec::new();
        let mut stands_for: Option<(&str, &Relation, Vec<String>)> = None;
        for (namespace, relation) in &readers {
            for key in &relation.foreign_keys {
                let renamed: Option<Vec<String>> = key
                    .columns
                    .iter()
                    .map(|column| {
                        output_reading(relation, column).map(|position| columns[position].clone())
                    })
                    .collect();
                if let Some(renamed) = renamed {
                    foreign_keys.push(crate::schema::ForeignKey {
                        columns: renamed,
                        ..key.clone()
                    });
                }
            }
            let key: Option<Vec<String>> = relation
                .primary_key
                .iter()
                .map(|column| {
                    output_reading(relation, column).map(|position| columns[position].clone())
                })
                .collect();
            if stands_for.is_none()
                && let Some(key) = key.filter(|key| !key.is_empty())
            {
                stands_for = Some((namespace, relation, key));
            }
        }
        let column_infos = columns
            .iter()
            .map(|column| ColumnInfo {
                name: column.clone(),
                type_name: String::new(),
                nullable: true,
                values: Vec::new(),
            })
            .collect();
        let (namespace, relation_name, primary_key) = match stands_for {
            // Standing for a table: its key, under its name, so keys to it reach here too.
            Some((namespace, relation, key)) => (namespace.to_string(), relation.name.clone(), key),
            None => (String::new(), name.to_string(), Vec::new()),
        };
        let relation = Relation {
            name: relation_name,
            kind: crate::schema::RelationKind::View,
            columns: column_infos,
            primary_key,
            foreign_keys,
            definition: None,
        };
        (namespace, relation)
    }

    /// A relation by name: in the given namespace, or else in the default
    /// namespace, or else the only one with that name anywhere.
    pub(super) fn find_relation(
        &self,
        namespace: Option<&str>,
        name: &str,
    ) -> Option<(&'a str, &'a Relation)> {
        let schema: &'a Schema = self.schema;
        let mut in_default = None;
        let mut anywhere = Vec::new();
        for (relation_namespace, relation) in schema.relations() {
            if !relation.name.eq_ignore_ascii_case(name) {
                continue;
            }
            match namespace {
                Some(wanted) if relation_namespace.eq_ignore_ascii_case(wanted) => {
                    return Some((relation_namespace, relation));
                }
                Some(_) => {}
                None if relation_namespace == self.dialect.default_namespace() => {
                    in_default = Some((relation_namespace, relation));
                }
                None => anywhere.push((relation_namespace, relation)),
            }
        }
        in_default
            .or_else(|| (anywhere.len() == 1).then(|| anywhere[0]))
            .or_else(|| {
                let extra: &'a [(String, Relation)] = self.extra;
                extra
                    .iter()
                    .find(|(relation_namespace, relation)| {
                        relation.name.eq_ignore_ascii_case(name)
                            && namespace.is_none_or(|wanted| {
                                relation_namespace.eq_ignore_ascii_case(wanted)
                            })
                    })
                    .map(|(relation_namespace, relation)| (relation_namespace.as_str(), relation))
            })
    }
}

/// How likely a column is to be what a query sorts by: an explicit sort key
/// (0), a timestamp (1), anything else (2).
fn sort_key_rank(label: &str, type_name: &str) -> u8 {
    let name = label
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let sort_key = [
        "order_index",
        "position",
        "sort_order",
        "sort_index",
        "ordinal",
        "seq",
        "rank",
    ]
    .contains(&name.as_str());
    let temporal = super::ranking::Family::of(type_name) == Some(super::ranking::Family::Temporal)
        || name.ends_with("_at")
        || name.ends_with("_date");
    if sort_key {
        0
    } else if temporal {
        1
    } else {
        2
    }
}

/// The names in the first parentheses after `keyword` (searched in `upper`,
/// the statement in capitals), in lowercase: `INTO t (a, b)` → `a`, `b`.
fn parenthesized_after(statement: &str, upper: &str, keyword: &str) -> Vec<String> {
    let Some(at) = upper.find(keyword) else {
        return Vec::new();
    };
    let rest = &statement[at..];
    let Some(open) = rest.find('(') else {
        return Vec::new();
    };
    // Only when the parentheses belong to this clause, not a later one.
    if rest[..open].contains(';') || rest[..open].to_uppercase().contains("VALUES") {
        return Vec::new();
    }
    let inside = rest[open + 1..].split(')').next().unwrap_or_default();
    inside
        .split(',')
        .map(|name| name.trim().trim_matches('"').to_lowercase())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Whether `text` uses `name` as a qualifier (`s.id`), as a whole word: not
/// the `s.` at the end of `sales.`.
fn mentions_qualifier(text: &str, name: &str) -> bool {
    let qualified = format!("{name}.");
    text.match_indices(&qualified).any(|(at, _)| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_alphanumeric() && before != '_' && before != '.')
    })
}

/// Where the last whole-word `word` starts in `text`: the `BY` of
/// `GROUP BY`, not the one ending `created_by`.
fn rfind_word(text: &str, word: &str) -> Option<usize> {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    text.rmatch_indices(word).map(|(at, _)| at).find(|&at| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(is_name) && !after.is_some_and(is_name)
    })
}
