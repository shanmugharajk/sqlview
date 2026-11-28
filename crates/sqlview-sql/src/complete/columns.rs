//! Columns: of every table in scope, of one alias, or of a CTE or subquery.

use std::collections::HashMap;
use std::ops::Range;

use super::tables::relation_kind;
use super::{ColumnOf, Completer, Suggestion, SuggestionKind};
use crate::schema::{Relation, Schema};
use crate::scope::{Cte, Source, SourceRelation};

impl<'a> Completer<'a> {
    /// Every visible column. A name more than one table has is offered
    /// qualified, once per table, so the choice is never ambiguous.
    pub(super) fn columns(&self) -> Vec<Suggestion> {
        let per_source: Vec<(Option<&str>, Vec<ColumnOf>)> = self
            .scope
            .sources
            .iter()
            .map(|source| (source.reference_name(), self.columns_of(source)))
            .collect();
        let mut times_seen: HashMap<String, usize> = HashMap::new();
        for (_, columns) in &per_source {
            for column in columns {
                *times_seen.entry(column.name.to_lowercase()).or_default() += 1;
            }
        }
        let mut suggestions = Vec::new();
        for (reference, columns) in &per_source {
            for column in columns {
                let ambiguous = times_seen[&column.name.to_lowercase()] > 1;
                let (label, insert) = match reference {
                    Some(reference) if ambiguous => (
                        format!("{reference}.{}", column.name),
                        format!(
                            "{}.{}",
                            self.identifier(reference),
                            self.identifier(column.name)
                        ),
                    ),
                    _ => (column.name.to_string(), self.identifier(column.name)),
                };
                suggestions.push(Suggestion {
                    label,
                    insert,
                    kind: SuggestionKind::Column,
                    detail: column.type_name.to_lowercase(),
                });
            }
        }
        suggestions
    }

    /// Aliases and table names, to start typing `alias.`.
    pub(super) fn source_names(&self) -> Vec<Suggestion> {
        self.scope
            .sources
            .iter()
            .filter_map(|source| {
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
            })
            .collect()
    }

    /// After `qualifier.`: that alias's or table's columns, or that schema's tables.
    pub(super) fn members(&self, qualifier: &str) -> Vec<Suggestion> {
        let source = self.scope.sources.iter().find(|source| {
            source
                .reference_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(qualifier))
        });
        let columns = source
            .map(|source| self.columns_of(source))
            .unwrap_or_default();
        if !columns.is_empty() {
            return columns
                .into_iter()
                .map(|column| Suggestion {
                    label: column.name.to_string(),
                    insert: self.identifier(column.name),
                    kind: SuggestionKind::Column,
                    detail: column.type_name.to_lowercase(),
                })
                .collect();
        }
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
        if !in_namespace.is_empty() {
            return in_namespace;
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
            SourceRelation::Derived { columns, body } => self.named_columns(columns, body, depth),
            SourceRelation::Named { namespace, name } => {
                if namespace.is_none()
                    && let Some(cte) = self.cte(name)
                {
                    return self.named_columns(&cte.columns, &cte.body, depth);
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
        let mut columns = Vec::new();
        for name in names {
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
                columns.push(ColumnOf {
                    name,
                    type_name: "",
                    values: &[],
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

    /// The schema relation a named source refers to, if it isn't a CTE.
    pub(super) fn resolve_named(&self, source: &Source) -> Option<(&'a str, &'a Relation)> {
        match &source.relation {
            SourceRelation::Named { namespace, name }
                if namespace.is_some() || self.cte(name).is_none() =>
            {
                self.find_relation(namespace.as_deref(), name)
            }
            _ => None,
        }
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
        in_default.or_else(|| (anywhere.len() == 1).then(|| anywhere[0]))
    }
}
