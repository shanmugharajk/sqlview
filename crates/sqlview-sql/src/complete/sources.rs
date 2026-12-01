//! What a name in `FROM` stands for, and what it provides.
//!
//! A source is a schema table or view, a CTE, or a subquery. This resolves
//! it to a relation, lists the columns it provides (expanding `*` through
//! CTEs and subqueries), and sees subqueries, CTEs and views as tables for
//! joining: with the foreign keys and primary key they carry over from the
//! tables they read.

use std::ops::Range;

use super::keys::declared_keys;
use super::{ColumnOf, Completer};
use crate::schema::{ColumnInfo, ForeignKey, Relation, Schema};
use crate::scope::{Cte, Source, SourceRelation};

impl<'a> Completer<'a> {
    /// The columns a source provides, expanding `*` in CTEs and subqueries
    /// where the schema can tell what it stands for.
    pub(super) fn columns_of(&self, source: &'a Source) -> Vec<ColumnOf<'a>> {
        self.columns_of_within(source, 0)
    }

    /// `columns_of`, `depth` CTEs or subqueries deep: a recursive CTE could
    /// otherwise expand itself forever.
    fn columns_of_within(&self, source: &'a Source, depth: usize) -> Vec<ColumnOf<'a>> {
        match &source.relation {
            SourceRelation::Derived {
                columns,
                body,
                origins,
                ..
            } => self.named_columns(columns, origins, Some(body), depth),
            SourceRelation::Renamed { columns, .. } => {
                self.named_columns(columns, &[], None, depth)
            }
            SourceRelation::Named { namespace, name } => {
                if namespace.is_none()
                    && let Some(cte) = self.cte(name)
                {
                    return self.named_columns(&cte.columns, &cte.origins, Some(&cte.body), depth);
                }
                self.find_relation(namespace.as_deref(), name)
                    .map(|(_, relation)| ColumnOf::all_of(relation))
                    .unwrap_or_default()
            }
        }
    }

    /// Columns a CTE or subquery's select list names. `*` expands to every
    /// column of the tables its `body` reads, and `t.*` to those of `t`.
    fn named_columns(
        &self,
        names: &'a [String],
        origins: &[Option<String>],
        body: Option<&Range<usize>>,
        depth: usize,
    ) -> Vec<ColumnOf<'a>> {
        const MAX_DEPTH: usize = 4;
        let body_sources: Vec<&'a Source> = self
            .scope
            .all_sources
            .iter()
            .filter(|source| Some(&source.group) == body)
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
                            columns.extend(ColumnOf::all_of(relation));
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

    /// The table a source joins as: a subquery, CTE or view seen as a table
    /// (`derived_relations`), or else the schema table it names.
    pub(super) fn joinable_table(&self, source: &Source) -> Option<(&str, &Relation)> {
        if let Some(derived) = self
            .derived
            .iter()
            .find(|derived| derived.source_at == source.position)
        {
            return Some((derived.namespace.as_str(), &derived.relation));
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
    pub(super) fn derived_relations(&self) -> Vec<DerivedTable> {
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
                    SourceRelation::Renamed { columns, .. } => {
                        self.lineage(source.reference_name()?, columns, &[], Vec::new())
                    }
                    SourceRelation::Named {
                        namespace: None,
                        name,
                    } if self.cte(name).is_some() => self.cte_relation(self.cte(name)?),
                    SourceRelation::Named { .. } => {
                        let (_, view) = self.resolve_in_schema(source)?;
                        self.view_relation(view)?
                    }
                };
                Some(DerivedTable {
                    source_at: source.position,
                    namespace,
                    relation,
                })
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
    pub(super) fn view_relation(&self, view: &Relation) -> Option<(String, Relation)> {
        let definition = view.definition.as_deref()?;
        if view.kind == crate::schema::RelationKind::Table || !declared_keys(view).is_empty() {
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
                SourceRelation::Renamed { .. } | SourceRelation::Derived { .. } => None,
            })
            .collect();
        let columns: Vec<String> = view
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect();
        let (namespace, relation) = self.lineage(&view.name, &columns, &[], readers);
        let carries_keys = !declared_keys(&relation).is_empty() || !relation.primary_key.is_empty();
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
        let outputs = Outputs { columns, origins };
        let foreign_keys = readers
            .iter()
            .flat_map(|(_, relation)| outputs.carried_foreign_keys(relation))
            .collect();
        let stands_for = readers.iter().find_map(|(namespace, relation)| {
            outputs
                .carried_primary_key(relation)
                .map(|key| (*namespace, *relation, key))
        });
        let (namespace, relation_name, primary_key) = match stands_for {
            // Standing for a table: its key, under its name, so keys to it reach here too.
            Some((namespace, relation, key)) => (namespace.to_string(), relation.name.clone(), key),
            None => (String::new(), name.to_string(), Vec::new()),
        };
        let relation = Relation {
            name: relation_name,
            kind: crate::schema::RelationKind::View,
            columns: columns
                .iter()
                .map(|column| ColumnInfo {
                    name: column.clone(),
                    type_name: String::new(),
                    nullable: true,
                    values: Vec::new(),
                })
                .collect(),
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

/// The group of the innermost query among `sources`: the cursor's own,
/// when they're the sources visible there. Those groups all enclose the
/// cursor, so the innermost is the one that starts last.
pub(super) fn innermost_group<'s>(
    sources: impl IntoIterator<Item = &'s Source>,
) -> Option<Range<usize>> {
    sources
        .into_iter()
        .map(|source| source.group.clone())
        .max_by_key(|group| group.start)
}

/// A subquery, CTE or view the query reads, seen as a table for joining.
pub(super) struct DerivedTable {
    /// The `Source::position` of the source it is.
    source_at: usize,
    /// The namespace of the table it stands for, or empty.
    namespace: String,
    relation: Relation,
}

/// A derived table's output columns, with the column of its tables each
/// plainly reads (`None`: the one of its own name).
struct Outputs<'c> {
    columns: &'c [String],
    origins: &'c [Option<String>],
}

impl Outputs<'_> {
    /// The column output `position` reads.
    fn origin(&self, position: usize) -> &str {
        self.origins
            .get(position)
            .and_then(Option::as_deref)
            .unwrap_or(&self.columns[position])
    }

    /// The output reading `column` of `relation`, if one does.
    fn reading(&self, relation: &Relation, column: &str) -> Option<&String> {
        let position = (0..self.columns.len()).find(|&position| {
            self.origin(position).eq_ignore_ascii_case(column)
                && relation
                    .columns
                    .iter()
                    .any(|own| own.name.eq_ignore_ascii_case(column))
        })?;
        Some(&self.columns[position])
    }

    /// `columns` of `relation` as the outputs that read them, if all are read.
    fn renamed(&self, relation: &Relation, columns: &[String]) -> Option<Vec<String>> {
        columns
            .iter()
            .map(|column| self.reading(relation, column).cloned())
            .collect()
    }

    /// The foreign keys of `relation` the outputs carry whole, renamed to them.
    fn carried_foreign_keys(&self, relation: &Relation) -> Vec<ForeignKey> {
        declared_keys(relation)
            .iter()
            .filter_map(|key| {
                Some(ForeignKey {
                    columns: self.renamed(relation, &key.columns)?,
                    ..key.clone()
                })
            })
            .collect()
    }

    /// The primary key of `relation`, if the outputs carry it whole.
    fn carried_primary_key(&self, relation: &Relation) -> Option<Vec<String>> {
        self.renamed(relation, &relation.primary_key)
            .filter(|key| !key.is_empty())
    }
}
