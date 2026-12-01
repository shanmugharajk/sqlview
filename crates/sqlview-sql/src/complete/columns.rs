//! Column suggestions: of every table in scope, of one alias, or of a CTE or
//! subquery, in the order the clause wants them. What each source provides
//! is worked out in [`super::sources`].

use std::collections::HashMap;
use std::ops::Range;

use super::preferences::Family;
use super::sources::innermost_group;
use super::tables::relation_kind;
use super::values::ColumnRef;
use super::{ColumnOf, Completer, Names, Reason, Score, Suggestion, SuggestionKind};
use crate::TokenKind;
use crate::clause::Clause;
use crate::schema::Relation;
use crate::scope::{Source, SourceRelation};
use crate::tokens::Tokens;

impl<'a> Completer<'a> {
    /// Every visible column. The cursor's own query comes first: its
    /// columns bare, unless more than one of its tables has the name, then
    /// qualified, once per table. An enclosing query's columns (a subquery
    /// can use them) follow, always qualified.
    pub(super) fn columns(&self) -> Vec<Suggestion> {
        if self.scope.sources.is_empty() && !self.scope.prefix.is_empty() {
            return self.columns_anywhere();
        }
        let own_group = innermost_group(&self.scope.sources);
        let (own, outer) = self.own_and_outer_sources(own_group.as_ref());
        let correlated = own_group
            .as_ref()
            .is_some_and(|group| self.is_correlated(group, &outer));
        let own_columns = self.columns_by_source(&own);
        // A correlated subquery can use the outer query's columns, and a name
        // they share with it is ambiguous to the reader.
        let outer_columns = if correlated {
            self.columns_by_source(&outer)
        } else {
            Vec::new()
        };
        let mut suggestions = self.qualified_where_ambiguous(&own_columns, &outer_columns);
        suggestions.extend(self.rowids(&own));
        for (reference, columns) in &outer_columns {
            if let Some(reference) = reference {
                for column in columns {
                    suggestions.push(self.column_suggestion(Some(reference), column));
                }
            }
        }

        if let Some(group) = &own_group {
            self.tag_compared_column(&mut suggestions, group, &own, &outer);
        }
        self.tag_fallback_keys(&mut suggestions, &own);
        self.tag_for_clause(&mut suggestions);
        suggestions
    }

    /// Every visible column but those `offered` already: a key's partner
    /// leads the menu and isn't listed again among the columns.
    pub(super) fn columns_besides(&self, offered: &[Suggestion]) -> Vec<Suggestion> {
        let mut columns = self.columns();
        columns.retain(|column| !offered.iter().any(|other| other.insert == column.insert));
        columns
    }

    /// The visible sources of the cursor's own query (its `group`), and
    /// those of the queries around it.
    fn own_and_outer_sources(
        &self,
        own_group: Option<&Range<usize>>,
    ) -> (Vec<&'a Source>, Vec<&'a Source>) {
        self.scope
            .sources
            .iter()
            .partition(|source| Some(&source.group) == own_group)
    }

    /// Each source's name in the query, with its columns.
    fn columns_by_source(
        &self,
        sources: &[&'a Source],
    ) -> Vec<(Option<&'a str>, Vec<ColumnOf<'a>>)> {
        sources
            .iter()
            .map(|source| (source.reference_name(), self.columns_of(source)))
            .collect()
    }

    /// The `own` columns, qualified by their source where more than one
    /// source (`outer` ones too) has a column of that name.
    fn qualified_where_ambiguous(
        &self,
        own: &[(Option<&str>, Vec<ColumnOf>)],
        outer: &[(Option<&str>, Vec<ColumnOf>)],
    ) -> Vec<Suggestion> {
        let mut times_seen: HashMap<String, usize> = HashMap::new();
        for (_, columns) in own.iter().chain(outer) {
            for column in columns {
                *times_seen.entry(column.name.to_lowercase()).or_default() += 1;
            }
        }
        let mut suggestions = Vec::new();
        for (reference, columns) in own {
            for column in columns {
                let ambiguous = times_seen[&column.name.to_lowercase()] > 1;
                suggestions.push(self.column_suggestion(reference.filter(|_| ambiguous), column));
            }
        }
        suggestions
    }

    /// SQLite tables have a `rowid` too: offered once its name is being
    /// typed, since it's rarely wanted and would crowd every list.
    fn rowids(&self, own: &[&Source]) -> Vec<Suggestion> {
        if self.dialect != crate::Dialect::Sqlite || self.scope.prefix.is_empty() {
            return Vec::new();
        }
        own.iter()
            .filter(|source| self.is_schema_table(source))
            .map(|source| {
                let reference = source.reference_name().filter(|_| own.len() > 1);
                self.column_suggestion(reference, &ColumnOf::ROWID)
            })
            .collect()
    }

    /// Whether `source` is a table of the schema (not a view, CTE or subquery).
    fn is_schema_table(&self, source: &Source) -> bool {
        self.resolve_in_schema(source)
            .is_some_and(|(_, relation)| relation.kind == crate::schema::RelationKind::Table)
    }

    /// `x IN (SELECT |`, the query in `group`: the column matching `x`
    /// (`LikeNamed`), or when `x` is the outer table's key, the inner key
    /// pointing back at it (`BackReference`). It's almost always the one being matched.
    fn tag_compared_column(
        &self,
        suggestions: &mut [Suggestion],
        group: &Range<usize>,
        own: &[&Source],
        outer: &[&Source],
    ) {
        let Some(compared) = super::values::compared_column(self.tokens, group.start) else {
            return;
        };
        let back_references = self.keys_back_to(outer, own, &compared.name);
        for suggestion in suggestions {
            let name = suggestion.column().unwrap_or_default();
            let points_back = back_references
                .iter()
                .any(|key| key.eq_ignore_ascii_case(name));
            if points_back {
                suggestion.tag(Reason::BackReference);
            } else if name == compared.name {
                suggestion.tag(Reason::LikeNamed);
            }
        }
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

    /// In `coalesce(assignee_id, |` and its kin, the other keys to the same
    /// table: a fallback for a key is usually another key to that table.
    fn tag_fallback_keys(&self, suggestions: &mut [Suggestion], own: &[&Source]) {
        let Some(function) = self.enclosing_function() else {
            return;
        };
        let takes_alternatives = ["coalesce", "greatest", "least", "nullif", "ifnull"]
            .iter()
            .any(|name| name.eq_ignore_ascii_case(function));
        if !takes_alternatives {
            return;
        }
        let Some(previous) = self.previous_argument() else {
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
        for suggestion in suggestions {
            let name = suggestion.column().unwrap_or_default();
            let falls_back = keys.iter().any(|key| {
                key.referenced_relation == target.referenced_relation
                    && key.columns[0].eq_ignore_ascii_case(name)
                    && !name.eq_ignore_ascii_case(&previous)
            });
            if falls_back {
                suggestion.tag(Reason::FallbackKey);
            }
        }
    }

    /// The column the argument before the cursor's ends with: the
    /// `assignee_id` of `coalesce(t.assignee_id, |`.
    fn previous_argument(&self) -> Option<String> {
        let before = self.before();
        let open = before.open_at_end()?;
        let separator = (open + 1..before.len()).rev().find(|&index| {
            before.kind(index) == Some(TokenKind::Comma)
                && before.depth(index) == before.depth(open) + 1
        })?;
        before.name(separator - 1)
    }

    /// Tags what the clause being written makes of each column: in a select
    /// list, those already selected; in `GROUP BY`, the selected ones and
    /// those grouped by already; in `ORDER BY`, sort keys and those sorted
    /// by already. A query's first sort key can also be one of the select
    /// list's own names (`headcount`), added here.
    fn tag_for_clause(&self, suggestions: &mut Vec<Suggestion>) {
        match self.clause() {
            Some(Clause::Select) => {
                for suggestion in suggestions.iter_mut() {
                    if self.is_selected(suggestion) {
                        suggestion.tag(Reason::AlreadySelected);
                    }
                }
            }
            Some(Clause::GroupBy) => {
                let grouped = self.listed_since_by();
                for suggestion in suggestions.iter_mut() {
                    let name = suggestion.column().unwrap_or_default();
                    if grouped.iter().any(|done| done.eq_ignore_ascii_case(name)) {
                        suggestion.tag(Reason::AlreadyGrouped);
                    }
                    if self.is_selected(suggestion) {
                        suggestion.tag(Reason::SelectedForGrouping);
                    }
                }
            }
            Some(Clause::OrderBy) if self.starts_sort_keys(self.scope.prefix_start) => {
                tag_sort_keys(suggestions);
                let outputs = self.output_names_besides(suggestions);
                suggestions.extend(outputs);
            }
            Some(Clause::OrderBy) => {
                let sorted = self.listed_since_by();
                for suggestion in suggestions.iter_mut() {
                    let name = suggestion.column().unwrap_or_default();
                    if sorted.iter().any(|done| done.eq_ignore_ascii_case(name)) {
                        suggestion.tag(Reason::AlreadySorted);
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether the query's select list already has the column `suggestion` names.
    fn is_selected(&self, suggestion: &Suggestion) -> bool {
        let name = suggestion.column().unwrap_or_default();
        self.scope
            .selected
            .iter()
            .any(|selected| selected.is(None, name))
    }

    /// The select list's own names (`count(*) AS headcount`) that no column
    /// of `columns` has, as a query's first sort key.
    fn output_names_besides(&self, columns: &[Suggestion]) -> Vec<Suggestion> {
        self.scope
            .output_names
            .iter()
            .filter(|output| {
                !columns
                    .iter()
                    .any(|suggestion| suggestion.column() == Some(output.as_str()))
            })
            .map(|output| {
                let mut suggestion = Suggestion {
                    label: output.clone(),
                    insert: self.identifier(output),
                    kind: SuggestionKind::Column,
                    detail: "output".into(),
                    names: Names::Column { name_at: 0 },
                    score: Score::default(),
                };
                suggestion.tag(Reason::OutputName);
                suggestion
            })
            .collect()
    }

    /// The columns already listed in the clause the cursor is in, since its
    /// keyword: `GROUP BY status, |` → `status`.
    fn listed_since_by(&self) -> Vec<String> {
        let before = self.before();
        let Some(by) = self.scope.place.keyword() else {
            return Vec::new();
        };
        before
            .list_items_after(by)
            .into_iter()
            .filter_map(|item| before.column_named_at(item))
            .collect()
    }

    /// The columns of the table the statement changes (`INSERT INTO t`,
    /// `UPDATE t`, `ALTER TABLE t`), leaving out those already `listed`.
    pub(super) fn target_columns(&self, listed: &[String]) -> Vec<Suggestion> {
        let Some(target) = self.target_source() else {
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
        let order = self.target_order(target);
        for suggestion in &mut suggestions {
            let name = suggestion.column().unwrap_or_default().to_lowercase();
            if let Some(reason) = order.reason(&name) {
                suggestion.tag(reason);
            }
        }
        suggestions
    }

    /// How early each of the `target` table's columns is wanted.
    fn target_order(&self, target: &Source) -> TargetOrder {
        let tokens = self.tokens;
        let inserted = inserted_columns(tokens);
        let in_conflict_target = self
            .before()
            .open_at_end()
            .is_some_and(|open| tokens.preceded_by(open, "CONFLICT"));
        if in_conflict_target {
            return TargetOrder::ConflictTarget { inserted };
        }
        if tokens.mentions("CONFLICT") && tokens.mentions("DO") {
            let conflict_key = conflict_key(tokens);
            return TargetOrder::Upsert {
                inserted,
                conflict_key,
            };
        }
        let relation = self.resolve_in_schema(target).map(|(_, relation)| relation);
        if self.tokens.statement_is_any(&["INSERT", "REPLACE"]) {
            return TargetOrder::Insert {
                generated_key: relation.and_then(generated_key),
            };
        }
        if self.tokens.statement_is_any(&["UPDATE"]) {
            return TargetOrder::Update {
                keys: relation.map(key_columns).unwrap_or_default(),
            };
        }
        TargetOrder::AsDeclared
    }

    /// The columns of the table a `REFERENCES table (|` names, the last
    /// table named before the cursor. Its key is tagged `PrimaryKey`: a
    /// foreign key almost always references it.
    pub(super) fn referenced_table_columns(&self) -> Vec<Suggestion> {
        let referenced = self
            .scope
            .all_sources
            .iter()
            .filter(|source| source.position < self.scope.prefix_start)
            .max_by_key(|source| source.position);
        let Some(referenced) = referenced else {
            return Vec::new();
        };
        let key = self
            .resolve_in_schema(referenced)
            .map(|(_, relation)| relation.primary_key.as_slice())
            .unwrap_or_default();
        let mut suggestions = self.bare_columns(&self.columns_of(referenced));
        for suggestion in &mut suggestions {
            let in_key = suggestion
                .column()
                .is_some_and(|column| key.iter().any(|name| name == column));
            if in_key {
                suggestion.tag(Reason::PrimaryKey);
            }
        }
        suggestions
    }

    /// The table the statement changes (`INSERT INTO t`, `UPDATE t`): the
    /// first it names after its verb, so not one a CTE before it reads.
    pub(super) fn target_source(&self) -> Option<&'a Source> {
        let verb_at = self
            .tokens
            .get(self.tokens.main_verb())
            .map_or(0, |verb| verb.range.start);
        self.scope
            .all_sources
            .iter()
            .filter(|source| source.position >= verb_at)
            .min_by_key(|source| source.position)
    }

    /// Whether the subquery in `group` refers to the enclosing query: it
    /// follows `EXISTS` or `LATERAL`, or names an outer table already.
    fn is_correlated(&self, group: &Range<usize>, outer: &[&Source]) -> bool {
        if outer.is_empty() {
            return false;
        }
        let tokens = self.tokens;
        let follows_exists = tokens.last_before(group.start).is_some_and(|open| {
            tokens.kind(open) == Some(TokenKind::OpenParen)
                && open > 0
                && tokens.is_any(open - 1, &["EXISTS", "LATERAL"])
        });
        if follows_exists {
            return true;
        }
        // `o.` inside it, but not the `o` of `sales.o.`.
        let qualifies = |index: usize, name: &str| {
            tokens.is_named(index, name)
                && tokens.kind(index + 1) == Some(TokenKind::Dot)
                && !(index > 0 && tokens.kind(index - 1) == Some(TokenKind::Dot))
        };
        outer
            .iter()
            .filter_map(|source| source.reference_name())
            .any(|name| {
                tokens
                    .within(group.clone())
                    .any(|index| qualifies(index, name))
            })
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
        Some(ColumnOf::all_of(relation))
    }

    /// Tags an alias's columns for what's being written:
    /// - in a select list, those already selected;
    /// - as a query's first sort key, sort keys and timestamps;
    /// - after `WHERE x.`, the key and columns with allowed values (a status);
    /// - after `x.reporter_id = x.`, the other keys to the same table, and itself.
    fn tag_members(&self, suggestions: &mut [Suggestion], source: &Source, qualifier: &str) {
        let compared = self.compared_with_member();
        let relation = self.resolve_in_schema(source).map(|(_, relation)| relation);
        self.tag_members_for_clause(suggestions, relation, qualifier, compared.as_ref());

        // Comparing a key of this same row: its siblings, never itself.
        let same_row = compared
            .as_ref()
            .filter(|compared| compared.is_of(qualifier));
        if let (Some(compared), Some(relation)) = (same_row, relation) {
            tag_sibling_keys(suggestions, relation, &compared.name);
        }
    }

    /// What the clause makes of the columns of `qualifier`: selected ones in a
    /// select list, sort keys in `ORDER BY`, the key and status-like columns
    /// in `WHERE`.
    fn tag_members_for_clause(
        &self,
        suggestions: &mut [Suggestion],
        relation: Option<&Relation>,
        qualifier: &str,
        compared: Option<&ColumnRef>,
    ) {
        match self.clause() {
            Some(Clause::Select) => {
                for suggestion in suggestions {
                    let name = suggestion.column().unwrap_or_default();
                    let selected = self
                        .scope
                        .selected
                        .iter()
                        .any(|selected| selected.is(Some(qualifier), name));
                    if selected {
                        suggestion.tag(Reason::AlreadySelected);
                    }
                }
            }
            Some(Clause::OrderBy) if self.starts_sort_keys(self.qualifier_start()) => {
                tag_sort_keys(suggestions);
            }
            Some(Clause::Where | Clause::On) if compared.is_none() => {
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
                let key: Vec<&str> = relation
                    .map(|relation| relation.primary_key.iter().map(String::as_str).collect())
                    .unwrap_or_default();
                for suggestion in suggestions {
                    let name = suggestion.column().unwrap_or_default();
                    if key.contains(&name) {
                        suggestion.tag(Reason::PrimaryKey);
                    } else if with_values.contains(&name) {
                        suggestion.tag(Reason::HasAllowedValues);
                    }
                }
            }
            _ => {}
        }
    }

    /// After `TrackId = NEW.|`: the column named like the one compared,
    /// since a comparison usually matches like names.
    fn tag_like_named(&self, suggestions: &mut [Suggestion], qualifier: &str) {
        // In `SET a = NEW.|` it's an assignment, not a comparison.
        if self.in_assignment() {
            return;
        }

        // `x.a = x.|` compares within one row; `tag_members` handles that.
        let Some(compared) = self
            .compared_with_member()
            .filter(|compared| !compared.is_of(qualifier))
        else {
            return;
        };
        tag_named(suggestions, &compared.name);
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
            super::matching::is_subsequence(&typed, &name)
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
                    names: Names::Column { name_at: 0 },
                    score: Score::default(),
                });
            }
        }
        suggestions
    }

    /// A column, qualified by `reference` when given.
    pub(super) fn column_suggestion(
        &self,
        reference: Option<&str>,
        column: &ColumnOf,
    ) -> Suggestion {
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
            names: Names::Column {
                name_at: label.len() - column.name.len(),
            },
            score: Score::default(),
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
        if self.tokens.mentions("CONFLICT") && self.tokens.mentions("DO") {
            rows.push("excluded");
        }
        let rows = rows.into_iter().map(|row| Suggestion {
            label: row.to_string(),
            insert: row.to_string(),
            kind: SuggestionKind::Alias,
            detail: "row".into(),
            names: Names::Nothing,
            score: Score::default(),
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
                names: Names::Nothing,
                score: Score::default(),
            })
        }))
        .collect()
    }

    /// After `qualifier.`: that alias's or table's columns, or that schema's tables.
    pub(super) fn members(&self, qualifier: &str) -> Vec<Suggestion> {
        // `NEW.` and `OLD.` in a trigger: the row of its table.
        if let Some(row) = self.trigger_row(qualifier) {
            let mut suggestions = self.bare_columns(&row);
            self.tag_like_named(&mut suggestions, qualifier);
            return suggestions;
        }
        if qualifier.eq_ignore_ascii_case("EXCLUDED") && self.tokens.mentions("CONFLICT") {
            return self.excluded_members();
        }
        if let Some(members) = self.source_members(qualifier) {
            return members;
        }
        let in_namespace = self.namespace_members(qualifier);
        if !in_namespace.is_empty() {
            // `JOIN billing.|`: whole join clauses for that schema's tables first.
            let schema_joins = if self.typing_after_join() {
                self.join_clauses_in(qualifier)
            } else {
                Vec::new()
            };
            return [schema_joins, in_namespace].concat();
        }
        // A table used by its full name without being in FROM yet: `orders.`.
        self.find_relation(None, qualifier)
            .map(|(_, relation)| self.bare_columns(&ColumnOf::all_of(relation)))
            .unwrap_or_default()
    }

    /// `columns`, unqualified.
    fn bare_columns(&self, columns: &[ColumnOf]) -> Vec<Suggestion> {
        columns
            .iter()
            .map(|column| self.column_suggestion(None, column))
            .collect()
    }

    /// `ON CONFLICT … DO UPDATE SET x = EXCLUDED.|`: the columns of the row
    /// that wasn't inserted. In `SET name = EXCLUDED.|`, an upsert copies
    /// like to like: `name` is tagged `LikeNamed`.
    fn excluded_members(&self) -> Vec<Suggestion> {
        let mut suggestions = self
            .target_source()
            .map(|target| self.bare_columns(&self.columns_of(target)))
            .unwrap_or_default();
        if let Some(assigned) = self.compared_with_member() {
            tag_named(&mut suggestions, &assigned.name);
        }
        suggestions
    }

    /// The columns of the source the query names `qualifier`, ordered for
    /// what's being written. `None` when there's no such source, or the
    /// columns of the one there are unknown.
    fn source_members(&self, qualifier: &str) -> Option<Vec<Suggestion>> {
        let source = self.scope.sources.iter().find(|source| {
            source
                .reference_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(qualifier))
        })?;
        let columns = self.columns_of(source);
        if columns.is_empty() {
            return None;
        }
        let mut suggestions = self.bare_columns(&columns);
        if self.dialect == crate::Dialect::Sqlite
            && !self.scope.prefix.is_empty()
            && self.is_schema_table(source)
        {
            suggestions.push(self.column_suggestion(None, &ColumnOf::ROWID));
        }

        // In a join condition, the columns a foreign key links come first, in the order found.
        let linking = self.linking_columns(source);
        if linking.is_empty() {
            self.tag_like_named(&mut suggestions, qualifier);
            self.tag_members(&mut suggestions, source, qualifier);
        }
        for suggestion in &mut suggestions {
            let column = suggestion.column().unwrap_or_default();
            let link = linking
                .iter()
                .position(|name| name.eq_ignore_ascii_case(column));
            if !linking.is_empty() {
                suggestion.score.set_order(link.unwrap_or(usize::MAX));
            }
        }
        Some(suggestions)
    }

    /// After `namespace.`: its tables, views and functions.
    fn namespace_members(&self, namespace: &str) -> Vec<Suggestion> {
        let relations = self
            .schema
            .relations()
            .filter(|(candidate, _)| candidate.eq_ignore_ascii_case(namespace))
            .map(|(_, relation)| Suggestion {
                label: relation.name.clone(),
                insert: self.identifier(&relation.name),
                kind: relation_kind(relation),
                detail: namespace.to_string(),
                names: Names::Table,
                score: Score::default(),
            });
        relations
            .chain(self.functions_in(namespace, self.typing_a_table()))
            .collect()
    }
}

/// How early a target column is wanted, lower first.
enum TargetOrder {
    /// `ON CONFLICT (|`: the inserted columns first.
    ConflictTarget {
        inserted: Vec<String>,
    },
    /// `DO UPDATE SET |`: inserted columns first, the conflict key last.
    Upsert {
        inserted: Vec<String>,
        conflict_key: Vec<String>,
    },
    /// `INSERT INTO t (|`: a generated integer key last.
    Insert {
        generated_key: Option<String>,
    },
    /// `UPDATE t SET |`: keys last, since data is what changes.
    Update {
        keys: Vec<String>,
    },
    AsDeclared,
}

impl TargetOrder {
    /// Why the column `name`, in lowercase, is wanted early or late, if it is.
    fn reason(&self, name: &str) -> Option<Reason> {
        let listed = |columns: &[String]| columns.iter().any(|column| column == name);
        let reason = match self {
            TargetOrder::ConflictTarget { inserted } if listed(inserted) => Reason::Inserted,
            TargetOrder::Upsert { conflict_key, .. } if listed(conflict_key) => Reason::ConflictKey,
            TargetOrder::Upsert { inserted, .. } if listed(inserted) => Reason::Inserted,
            TargetOrder::Insert { generated_key } if generated_key.as_deref() == Some(name) => {
                Reason::GeneratedKey
            }
            TargetOrder::Update { keys } if listed(keys) => Reason::KeyColumn,
            _ => return None,
        };
        Some(reason)
    }
}

/// A relation's primary key when it's one integer column, which the
/// database generates, in lowercase.
fn generated_key(relation: &Relation) -> Option<String> {
    let [key] = relation.primary_key.as_slice() else {
        return None;
    };
    let column = relation.columns.iter().find(|column| &column.name == key)?;
    (Family::of(&column.type_name) == Some(Family::Number)).then(|| key.to_lowercase())
}

/// The columns of a relation's keys, primary and foreign, in lowercase.
fn key_columns(relation: &Relation) -> Vec<String> {
    relation
        .primary_key
        .iter()
        .chain(relation.foreign_keys.iter().flat_map(|key| &key.columns))
        .map(|column| column.to_lowercase())
        .collect()
}

/// After `x.reporter_id = x.|`: the other single-column keys to the same
/// table (`assignee_id`), and the compared column itself.
fn tag_sibling_keys(suggestions: &mut [Suggestion], relation: &Relation, compared: &str) {
    let target = relation
        .foreign_keys
        .iter()
        .find(|key| key.columns.len() == 1 && key.columns[0].eq_ignore_ascii_case(compared));
    let siblings: Vec<&str> = relation
        .foreign_keys
        .iter()
        .filter(|key| {
            key.columns.len() == 1
                && target
                    .is_some_and(|target| target.referenced_relation == key.referenced_relation)
                && !key.columns[0].eq_ignore_ascii_case(compared)
        })
        .map(|key| key.columns[0].as_str())
        .collect();
    for suggestion in suggestions {
        let name = suggestion.column().unwrap_or_default();
        if name.eq_ignore_ascii_case(compared) {
            suggestion.tag(Reason::ComparedItself);
        } else if siblings.contains(&name) {
            suggestion.tag(Reason::SiblingKey);
        }
    }
}

/// Tags the column named `name`, in any case, as named like the one compared.
fn tag_named(suggestions: &mut [Suggestion], name: &str) {
    for suggestion in suggestions {
        if suggestion
            .column()
            .is_some_and(|column| column.eq_ignore_ascii_case(name))
        {
            suggestion.tag(Reason::LikeNamed);
        }
    }
}

/// Tags what people sort a query by: an explicit sort key, then a timestamp.
fn tag_sort_keys(suggestions: &mut [Suggestion]) {
    for suggestion in suggestions {
        let reason = sort_key_reason(suggestion.column().unwrap_or_default(), &suggestion.detail);
        if let Some(reason) = reason {
            suggestion.tag(reason);
        }
    }
}

/// Whether a column is what a query sorts by: an explicit sort key, or a timestamp.
fn sort_key_reason(column: &str, type_name: &str) -> Option<Reason> {
    let name = column.to_ascii_lowercase();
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
    let temporal = Family::of(type_name) == Some(Family::Temporal)
        || name.ends_with("_at")
        || name.ends_with("_date");
    if sort_key {
        Some(Reason::SortKeyName)
    } else if temporal {
        Some(Reason::Timestamp)
    } else {
        None
    }
}

/// The columns an `INSERT INTO t (a, b)` lists, in lowercase.
fn inserted_columns(tokens: Tokens) -> Vec<String> {
    let Some(into) = (0..tokens.len()).find(|&index| tokens.is(index, "INTO")) else {
        return Vec::new();
    };
    // Past `[schema.]table` to its column list.
    let mut open = into + 2;
    while tokens.kind(open) == Some(TokenKind::Dot) {
        open += 2;
    }
    names_inside(tokens, open)
}

/// The columns of an upsert's conflict target, `ON CONFLICT (a, b)`, in lowercase.
fn conflict_key(tokens: Tokens) -> Vec<String> {
    (0..tokens.len())
        .find(|&index| tokens.is(index, "CONFLICT"))
        .map(|conflict| names_inside(tokens, conflict + 1))
        .unwrap_or_default()
}

/// The names inside the parentheses that open at token `open`, in
/// lowercase; none when no `(` is there.
fn names_inside(tokens: Tokens, open: usize) -> Vec<String> {
    if tokens.kind(open) != Some(TokenKind::OpenParen) {
        return Vec::new();
    }
    let close = tokens.matching(open).unwrap_or(tokens.len());
    tokens
        .names_in(open + 1..close)
        .into_iter()
        .map(|name| name.to_lowercase())
        .collect()
}
