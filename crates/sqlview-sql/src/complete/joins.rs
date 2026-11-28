//! Joins from foreign keys: whole `JOIN` clauses, `ON` conditions and `USING` lists.

use super::{Completer, Suggestion, SuggestionKind};
use crate::schema::{ForeignKey, Relation};
use crate::scope::{Scope, Source};
use crate::{Dialect, is_keyword};

impl<'a> Completer<'a> {
    /// After `JOIN`: `table alias ON alias.x = other.y` for every table with a
    /// foreign key to or from a table already in the query.
    pub(super) fn join_clauses(&self) -> Vec<Suggestion> {
        let mut suggestions = Vec::new();
        let taken: Vec<String> = self
            .settled_sources()
            .filter_map(|source| source.reference_name().map(str::to_lowercase))
            .collect();
        for source in self.settled_sources() {
            let (Some(reference), Some((namespace, relation))) =
                (source.reference_name(), self.resolve_named(source))
            else {
                continue;
            };
            for (candidate_namespace, candidate) in self.schema.relations() {
                for link in links_between(candidate_namespace, candidate, namespace, relation) {
                    let alias = unique_alias(&candidate.name, &taken, self.dialect);
                    let condition = link.condition(&alias, reference, |name| self.identifier(name));
                    let table = if candidate_namespace == self.dialect.default_namespace() {
                        self.identifier(&candidate.name)
                    } else {
                        format!(
                            "{}.{}",
                            self.identifier(candidate_namespace),
                            self.identifier(&candidate.name)
                        )
                    };
                    let clause = format!("{table} {alias} ON {condition}");
                    suggestions.push(Suggestion {
                        label: clause.clone(),
                        insert: clause,
                        kind: SuggestionKind::Join,
                        detail: "FK".into(),
                    });
                }
            }
        }
        suggestions
    }

    /// After `ON`: the foreign-key conditions between the table just joined
    /// and each table before it.
    pub(super) fn join_conditions(&self) -> Vec<Suggestion> {
        // The table just joined is the last one named before the cursor, in
        // the cursor's own query (a subquery has its own joins).
        let joined: Vec<&Source> = self
            .settled_sources()
            .filter(|source| source.group == self.scope.cursor_group)
            .collect();
        let Some((newest, earlier)) = joined.split_last() else {
            return Vec::new();
        };
        let (Some(newest_name), Some((newest_namespace, newest_relation))) =
            (newest.reference_name(), self.resolve_named(newest))
        else {
            return Vec::new();
        };
        let mut suggestions = Vec::new();
        for source in earlier {
            let (Some(name), Some((namespace, relation))) =
                (source.reference_name(), self.resolve_named(source))
            else {
                continue;
            };
            for link in links_between(newest_namespace, newest_relation, namespace, relation) {
                let condition = link.condition(newest_name, name, |name| self.identifier(name));
                if already_written(self.statement, &condition) {
                    continue;
                }
                suggestions.push(Suggestion {
                    label: condition.clone(),
                    insert: condition,
                    kind: SuggestionKind::Join,
                    detail: "FK".into(),
                });
            }
        }
        suggestions
    }

    /// Inside `JOIN … USING (`: the columns the table just joined shares with
    /// a table before it, in the joined table's order.
    pub(super) fn shared_columns(&self) -> Vec<Suggestion> {
        let settled: Vec<&Source> = self.settled_sources().collect();
        let Some((newest, earlier)) = settled.split_last() else {
            return Vec::new();
        };
        let earlier_names: Vec<String> = earlier
            .iter()
            .filter(|source| source.group == newest.group)
            .flat_map(|source| self.columns_of(source))
            .map(|column| column.name.to_lowercase())
            .collect();
        self.columns_of(newest)
            .into_iter()
            .filter(|column| earlier_names.contains(&column.name.to_lowercase()))
            .map(|column| Suggestion {
                label: column.name.to_string(),
                insert: self.identifier(column.name),
                kind: SuggestionKind::Column,
                detail: column.type_name.to_lowercase(),
            })
            .collect()
    }

    /// The sources before the cursor, leaving out the table name being typed
    /// right now (which scope analysis also reads as a source).
    pub(super) fn settled_sources(&self) -> impl Iterator<Item = &'a Source> {
        let typing_at = self.scope.prefix_start;
        let scope: &'a Scope = self.scope;
        scope
            .sources
            .iter()
            .filter(move |source| source.position < typing_at)
    }
}

/// How two tables join along one foreign key: pairs of (column in the first
/// table, column in the second).
pub(super) struct Link {
    pairs: Vec<(String, String)>,
}

impl Link {
    /// `first.a = second.b AND …`, using each table's name in the query,
    /// with every name written by `quote` as SQL needs it.
    pub(super) fn condition(
        &self,
        first: &str,
        second: &str,
        quote: impl Fn(&str) -> String,
    ) -> String {
        let (first, second) = (quote(first), quote(second));
        self.pairs
            .iter()
            .map(|(left, right)| format!("{first}.{} = {second}.{}", quote(left), quote(right)))
            .collect::<Vec<_>>()
            .join(" AND ")
    }
}

/// Every foreign key between `first` and `second`, in either direction, as
/// column pairs (first's column, second's column).
pub(super) fn links_between(
    first_namespace: &str,
    first: &Relation,
    second_namespace: &str,
    second: &Relation,
) -> Vec<Link> {
    let mut links = Vec::new();
    let points_at = |key: &ForeignKey, namespace: &str, relation: &Relation| {
        key.referenced_namespace.eq_ignore_ascii_case(namespace)
            && key.referenced_relation.eq_ignore_ascii_case(&relation.name)
    };
    // `first` references `second`.
    for key in first
        .foreign_keys
        .iter()
        .filter(|key| points_at(key, second_namespace, second))
    {
        let targets = referenced_columns(key, second);
        links.push(Link {
            pairs: key.columns.iter().cloned().zip(targets).collect(),
        });
    }
    // `second` references `first`.
    for key in second
        .foreign_keys
        .iter()
        .filter(|key| points_at(key, first_namespace, first))
    {
        let targets = referenced_columns(key, first);
        links.push(Link {
            pairs: targets
                .into_iter()
                .zip(key.columns.iter().cloned())
                .collect(),
        });
    }
    links
}

/// The columns a foreign key points at: as declared, or else the target's primary key.
pub(super) fn referenced_columns(key: &ForeignKey, target: &Relation) -> Vec<String> {
    if key.referenced_columns.is_empty() {
        target.primary_key.clone()
    } else {
        key.referenced_columns.clone()
    }
}

/// Whether every `a = b` of `condition` is already in `statement`, either
/// way round, ignoring spacing, case and quotes.
pub(super) fn already_written(statement: &str, condition: &str) -> bool {
    let plain = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_whitespace() && *c != '"')
            .flat_map(char::to_lowercase)
            .collect()
    };
    let written = plain(statement);
    condition.split(" AND ").all(|pair| {
        let Some((left, right)) = pair.split_once(" = ") else {
            return false;
        };
        written.contains(&plain(&format!("{left}={right}")))
            || written.contains(&plain(&format!("{right}={left}")))
    })
}

/// A short alias for a table: the first letters of its words
/// (`order_lines` → `ol`, `UserAccounts` → `ua`), made unique against the
/// aliases already taken and never a keyword (`order_refunds` → `or2`, not `or`).
pub(super) fn unique_alias(table: &str, taken: &[String], dialect: Dialect) -> String {
    let mut initials = String::new();
    let mut previous: Option<char> = None;
    for c in table.chars() {
        // A word starts the name, follows a separator, or is a capital after a small letter.
        let starts_word = match previous {
            None => true,
            Some(before) => {
                !before.is_alphanumeric() || (before.is_lowercase() && c.is_uppercase())
            }
        };
        if starts_word && c.is_ascii_alphanumeric() {
            initials.push(c.to_ascii_lowercase());
        }
        previous = Some(c);
    }
    let base = match initials.chars().next() {
        Some(first) if first.is_ascii_alphabetic() => initials,
        _ => "t".to_string(),
    };
    if !taken.contains(&base) && !is_keyword(&base, dialect) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}{n}"))
        .find(|candidate| !taken.contains(candidate))
        .expect("some number is free")
}
