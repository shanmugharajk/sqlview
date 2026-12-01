//! Joins from foreign keys: whole `JOIN` clauses, `ON` conditions and `USING` lists.

use super::sources::innermost_group;
use super::{Completer, Names, Suggestion, SuggestionKind, plain};
use crate::schema::{ForeignKey, Relation};
use crate::scope::{Scope, Source};
use crate::{Dialect, is_keyword};

impl<'a> Completer<'a> {
    /// After `JOIN`: `table alias ON alias.x = other.y` for every table with a
    /// foreign key to or from a table already in the query.
    ///
    /// The order is the order people join in: from the table joined last
    /// back to the first; for each, the tables its own keys point at (in the
    /// order they're declared), then the tables pointing at it. A join that's
    /// already written isn't offered again, and one along a key the query
    /// already uses goes last.
    pub(super) fn join_clauses(&self) -> Vec<Suggestion> {
        let joined = self.joined_sources();
        let taken: Vec<String> = joined
            .iter()
            .filter_map(|source| source.reference_name().map(str::to_lowercase))
            .collect();
        let mut tiers = Tiers::default();
        for source in joined.iter().rev() {
            let Some(table) = self.joined_table(source) else {
                continue;
            };
            self.cte_join_clauses(&table, &taken, &mut tiers);
            self.table_join_clauses(&table, &taken, &joined, &mut tiers);
        }
        let mut clauses = tiers.in_order();
        self.awaited_aliases_first(&mut clauses);
        clauses
    }

    /// A source as a table to join to: its name in the query and its relation.
    fn joined_table<'s>(&'s self, source: &'s Source) -> Option<JoinedTable<'s>> {
        let (namespace, relation) = self.joinable_table(source)?;
        Some(JoinedTable {
            reference: source.reference_name()?,
            namespace,
            relation,
        })
    }

    /// The clauses joining a visible CTE to `table`: CTEs join like the
    /// tables they stand for. Inside a recursive CTE's own body, joining to
    /// itself is the point: those lead.
    fn cte_join_clauses(&self, table: &JoinedTable, taken: &[String], tiers: &mut Tiers) {
        for cte in self.visible_ctes() {
            let (cte_namespace, cte_relation) = self.cte_relation(cte);
            let inside_it = cte.body.start <= self.scope.prefix_start
                && self.scope.prefix_start <= cte.body.end;
            let links = links_between(
                table.namespace,
                table.relation,
                &cte_namespace,
                &cte_relation,
            );
            for link in links.into_iter().map(Link::reversed) {
                let written = self.identifier(&cte.name);
                let clause = self.join_clause(&written, &cte.name, &link, table, taken);
                if inside_it && self.scope.recursive {
                    tiers.first.push(clause);
                } else {
                    tiers.reused.push(clause);
                }
            }
        }
    }

    /// The clauses joining a schema table to `table`, but for those already
    /// written between the query's `joined` tables.
    fn table_join_clauses(
        &self,
        table: &JoinedTable,
        taken: &[String],
        joined: &[&Source],
        tiers: &mut Tiers,
    ) {
        for (candidate_namespace, candidate, link) in
            self.links_from(table.namespace, table.relation)
        {
            let already_joined = joined.iter().any(|other| {
                self.joins_along(other, (candidate_namespace, candidate), &link, table)
            });
            if already_joined {
                continue;
            }
            let written = self.table_name(candidate_namespace, &candidate.name);
            let clause = self.join_clause(&written, &candidate.name, &link, table, taken);
            if self.mentions_all(table.reference, link.second_columns()) {
                tiers.reused.push(clause);
            } else {
                tiers.fresh.push(clause);
            }
        }
    }

    /// Whether `other`, a table of the query, is `candidate` joined to
    /// `table` along `link` already: its condition is written.
    fn joins_along(
        &self,
        other: &Source,
        candidate: (&str, &Relation),
        link: &Link,
        table: &JoinedTable,
    ) -> bool {
        let (candidate_namespace, candidate) = candidate;
        let Some(other_name) = other.reference_name() else {
            return false;
        };
        let is_candidate = self
            .joinable_table(other)
            .is_some_and(|(namespace, relation)| {
                namespace == candidate_namespace && relation.name == candidate.name
            });
        if !is_candidate {
            return false;
        }

        let condition = link.condition(other_name, table.reference, |name| self.identifier(name));
        already_written(&self.written, &condition)
    }

    /// `written alias ON alias.x = table.y`, with an alias made from `name`
    /// that none of the `taken` ones is.
    fn join_clause(
        &self,
        written: &str,
        name: &str,
        link: &Link,
        table: &JoinedTable,
        taken: &[String],
    ) -> Suggestion {
        let alias = unique_alias(name, taken, self.dialect);
        let condition = link.condition(&alias, table.reference, |name| self.identifier(name));
        let clause = format!("{written} {alias} {} {condition}", self.keyword_case("ON"));
        join_suggestion(clause)
    }

    /// An alias the query already uses but hasn't defined says which table
    /// is coming: `SELECT c.body FROM issues i JOIN |` → `comments c`.
    fn awaited_aliases_first(&self, clauses: &mut [Suggestion]) {
        let awaited = self.awaited_aliases();
        clauses.sort_by_key(|clause| {
            let alias = clause.label.split(' ').nth(1).unwrap_or_default();
            !awaited
                .iter()
                .any(|awaited| awaited.eq_ignore_ascii_case(alias))
        });
    }

    /// Qualifiers the statement uses (`c.body`) that no table in it defines.
    fn awaited_aliases(&self) -> Vec<String> {
        let defined: Vec<&str> = self
            .scope
            .all_sources
            .iter()
            .filter_map(|source| source.reference_name())
            .collect();
        let mut awaited: Vec<String> = Vec::new();
        let text = self.statement;
        for (at, _) in text.match_indices('.') {
            let qualifier: String = text[..at]
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let is_schema = self
                .schema
                .namespaces
                .iter()
                .any(|namespace| namespace.name.eq_ignore_ascii_case(&qualifier));
            if !qualifier.is_empty()
                && !qualifier.chars().next().is_some_and(|c| c.is_ascii_digit())
                && !is_schema
                && !defined
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&qualifier))
                && !awaited.contains(&qualifier)
            {
                awaited.push(qualifier);
            }
        }
        awaited
    }

    /// The tables `relation` joins to along a foreign key, as (namespace,
    /// table, link from that table to `relation`): first those its own keys
    /// point at, in declaration order, then those whose keys point at it.
    pub(super) fn links_from(
        &self,
        namespace: &str,
        relation: &'a Relation,
    ) -> Vec<(&'a str, &'a Relation, Link)> {
        let mut links = Vec::new();
        for key in &relation.foreign_keys {
            let Some((target_namespace, target)) =
                self.schema
                    .relations()
                    .find(|(candidate_namespace, candidate)| {
                        candidate_namespace.eq_ignore_ascii_case(&key.referenced_namespace)
                            && candidate
                                .name
                                .eq_ignore_ascii_case(&key.referenced_relation)
                    })
            else {
                continue;
            };
            let pairs = referenced_columns(key, target)
                .into_iter()
                .zip(key.columns.iter().cloned())
                .collect();
            links.push((target_namespace, target, Link { pairs }));
        }
        for (candidate_namespace, candidate) in self.schema.relations() {
            for key in candidate
                .foreign_keys
                .iter()
                .filter(|key| points_at(key, namespace, relation))
            {
                let pairs = key
                    .columns
                    .iter()
                    .cloned()
                    .zip(referenced_columns(key, relation))
                    .collect();
                links.push((candidate_namespace, candidate, Link { pairs }));
            }
        }
        links
    }

    /// After `ON`: the foreign-key conditions between the table just joined
    /// and each table before it, nearest first. For a table joined to itself,
    /// the new copy is the one referenced (`m.id = e.manager_id`). Keys the
    /// query already uses go last.
    pub(super) fn join_conditions(&self) -> Vec<Suggestion> {
        let joined = self.joined_sources();
        let Some((newest, earlier)) = joined.split_last() else {
            return Vec::new();
        };
        let Some(newest) = self.joined_table(newest) else {
            return Vec::new();
        };
        let mut tiers = Tiers::default();
        for source in earlier.iter().rev() {
            if let Some(other) = self.joined_table(source) {
                self.conditions_between(&newest, &other, &mut tiers);
            }
        }
        let mut conditions = tiers.in_order();
        alias_named_keys_first(&mut conditions, newest.reference);
        conditions
    }

    /// The conditions joining the `newest` table to an `other` one before it:
    /// the other's keys to it first, then its own keys to the other.
    ///
    /// A table with several keys to the newest one, one of them used already
    /// (`t.assignee_id`), most likely joins along another (`t.reporter_id`):
    /// those lead.
    fn conditions_between(&self, newest: &JoinedTable, other: &JoinedTable, tiers: &mut Tiers) {
        let keys_to_newest: Vec<&ForeignKey> = other
            .relation
            .foreign_keys
            .iter()
            .filter(|key| points_at(key, newest.namespace, newest.relation))
            .collect();
        let a_key_is_used = keys_to_newest
            .iter()
            .any(|key| self.mentions_all(other.reference, key.columns.iter().map(String::as_str)));
        let links = links_between(
            other.namespace,
            other.relation,
            newest.namespace,
            newest.relation,
        );
        for link in links.into_iter().map(Link::reversed) {
            let Some(condition) = self.unwritten_part(&link, newest.reference, other.reference)
            else {
                continue;
            };
            let other_side_used = self.mentions_all(other.reference, link.second_columns())
                || self.mentions_all(newest.reference, link.first_columns());
            let sibling_key = a_key_is_used
                && keys_to_newest.len() > 1
                && keys_to_newest.iter().any(|key| {
                    key.columns
                        .iter()
                        .map(String::as_str)
                        .eq(link.second_columns())
                });
            let suggestion = join_suggestion(condition);
            if other_side_used {
                tiers.reused.push(suggestion);
            } else if sibling_key {
                tiers.first.push(suggestion);
            } else {
                tiers.fresh.push(suggestion);
            }
        }
    }

    /// `link`'s condition between `first` and `second`, but for the pairs of
    /// a composite key already written. `None` when all of them are.
    fn unwritten_part(&self, link: &Link, first: &str, second: &str) -> Option<String> {
        let condition = link.condition(first, second, |name| self.identifier(name));
        let remaining: Vec<&str> = condition
            .split(" AND ")
            .filter(|pair| !already_written(&self.written, pair))
            .collect();
        (!remaining.is_empty()).then(|| remaining.join(" AND "))
    }

    /// Right after `t.fk_column =`: the column the key points at, in the
    /// tables of the query (`e.id`), or the columns pointing at it. Found from
    /// the declared key, whatever the column is called.
    pub(super) fn key_partners(&self) -> Vec<Suggestion> {
        let Some(compared) = &self.compared else {
            return Vec::new();
        };
        let owner = self
            .scope
            .sources
            .iter()
            .find(|source| match &compared.qualifier {
                Some(qualifier) => source
                    .reference_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(qualifier)),
                None => self
                    .columns_of(source)
                    .iter()
                    .any(|column| column.name.eq_ignore_ascii_case(&compared.name)),
            });
        let Some((owner_namespace, owner_relation)) =
            owner.and_then(|owner| self.joinable_table(owner))
        else {
            return Vec::new();
        };
        let mut partners = Vec::new();
        for source in &self.scope.sources {
            if owner.is_some_and(|owner| std::ptr::eq(owner, source)) {
                continue;
            }
            let (Some(reference), Some((namespace, relation))) =
                (source.reference_name(), self.joinable_table(source))
            else {
                continue;
            };
            for link in links_between(owner_namespace, owner_relation, namespace, relation) {
                for (mine, theirs) in &link.pairs {
                    if mine.eq_ignore_ascii_case(&compared.name) {
                        let label = format!("{reference}.{theirs}");
                        partners.push(Suggestion {
                            insert: format!(
                                "{}.{}",
                                self.identifier(reference),
                                self.identifier(theirs)
                            ),
                            label,
                            kind: SuggestionKind::Join,
                            detail: "FK".into(),
                            names: Names::Nothing,
                        });
                    }
                }
            }
        }
        partners
    }

    /// The columns of `member` a foreign key links to the rest of a join
    /// condition: after `ON d.id = e.|`, `department_id`; after `ON pay.|`,
    /// the keys between `pay` and the other tables. Empty outside a condition.
    pub(super) fn linking_columns(&self, member: &Source) -> Vec<String> {
        let Some((member_namespace, member_relation)) = self.joinable_table(member) else {
            return Vec::new();
        };
        let others: Vec<&Source> = self
            .scope
            .sources
            .iter()
            .filter(|source| !std::ptr::eq(*source, member))
            .collect();
        let mut linking = Vec::new();
        if let Some(compared) = self.compared_with_member() {
            for other in &others {
                let names_it = compared.qualifier.as_ref().is_none_or(|qualifier| {
                    other
                        .reference_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case(qualifier))
                });
                let Some((namespace, relation)) = self.joinable_table(other).filter(|_| names_it)
                else {
                    continue;
                };
                for link in links_between(member_namespace, member_relation, namespace, relation) {
                    for (mine, theirs) in link.pairs {
                        if theirs.eq_ignore_ascii_case(&compared.name) {
                            linking.push(mine);
                        }
                    }
                }
            }
            return linking;
        }
        if !self.word_before_qualifier_is(&["ON", "AND"]) {
            return linking;
        }
        for other in others {
            if let Some((namespace, relation)) = self.joinable_table(other) {
                for link in links_between(member_namespace, member_relation, namespace, relation) {
                    linking.extend(link.pairs.into_iter().map(|(mine, _)| mine));
                }
            }
        }
        linking
    }

    /// Whether the cursor is typing the table of a join: `JOIN billing.|`.
    pub(super) fn typing_after_join(&self) -> bool {
        self.word_before_qualifier_is(&["JOIN"])
    }

    /// Join clauses for the tables of `namespace`, written without it, for
    /// after `JOIN namespace.`.
    pub(super) fn join_clauses_in(&self, namespace: &str) -> Vec<Suggestion> {
        // Tables in the default namespace are written bare already.
        if namespace.eq_ignore_ascii_case(self.dialect.default_namespace()) {
            return self
                .join_clauses()
                .into_iter()
                .filter(|suggestion| {
                    let table = suggestion.label.split(' ').next().unwrap_or_default();
                    !table.contains('.')
                })
                .collect();
        }
        let prefix = format!("{}.", self.identifier(namespace));
        self.join_clauses()
            .into_iter()
            .filter_map(|suggestion| {
                let label = suggestion.label.strip_prefix(&prefix)?.to_string();
                Some(Suggestion {
                    insert: label.clone(),
                    label,
                    ..suggestion
                })
            })
            .collect()
    }

    /// The tables of the query the cursor is in (not of an enclosing one),
    /// before the cursor, in the order they're named.
    pub(super) fn joined_sources(&self) -> Vec<&'a Source> {
        let settled: Vec<&'a Source> = self.settled_sources().collect();
        let Some(own_group) = innermost_group(settled.iter().copied()) else {
            return Vec::new();
        };
        settled
            .into_iter()
            .filter(|source| source.group == own_group)
            .collect()
    }

    /// Whether the statement already uses every `name.column` of `columns`.
    fn mentions_all<'c>(&self, name: &str, mut columns: impl Iterator<Item = &'c str>) -> bool {
        let written = &self.written;
        columns.all(|column| written.contains(&plain(&format!("{name}.{column}"))))
    }

    /// A table as written in a query: qualified unless it's in the default namespace.
    pub(super) fn table_name(&self, namespace: &str, name: &str) -> String {
        if namespace == self.dialect.default_namespace() {
            self.identifier(name)
        } else {
            format!("{}.{}", self.identifier(namespace), self.identifier(name))
        }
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
        // Those already in the list aren't offered again.
        let list = self.statement[..self.scope.prefix_start]
            .rsplit('(')
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let listed: Vec<&str> = list
            .split(',')
            .map(|name| name.trim().trim_matches('"'))
            .collect();
        self.columns_of(newest)
            .into_iter()
            .filter(|column| earlier_names.contains(&column.name.to_lowercase()))
            .filter(|column| !listed.contains(&column.name.to_lowercase().as_str()))
            .map(|column| self.column_suggestion(None, &column))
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

/// A table already in the query, as joins see it.
struct JoinedTable<'s> {
    /// Its name in the query: its alias, or else its own name.
    reference: &'s str,
    namespace: &'s str,
    relation: &'s Relation,
}

/// Join suggestions in three tiers, each kept in the order found.
#[derive(Default)]
struct Tiers {
    /// What leads: a recursive CTE joining itself, or another key to a
    /// table that one key already joins.
    first: Vec<Suggestion>,
    fresh: Vec<Suggestion>,
    /// Along a key the query already uses.
    reused: Vec<Suggestion>,
}

impl Tiers {
    fn in_order(self) -> Vec<Suggestion> {
        [self.first, self.fresh, self.reused].concat()
    }
}

/// A whole join clause or condition, from a foreign key.
fn join_suggestion(text: String) -> Suggestion {
    Suggestion {
        label: text.clone(),
        insert: text,
        kind: SuggestionKind::Join,
        detail: "FK".into(),
        names: Names::Nothing,
    }
}

/// The alias can name the key: `JOIN users assignee ON |` → `assignee_id`,
/// `JOIN users a ON |` → `assignee_id` too, `inviter` → `invited_by`. Those
/// conditions come first: the alias names the role the joined table plays.
fn alias_named_keys_first(conditions: &mut [Suggestion], alias: &str) {
    let alias = alias.to_ascii_lowercase();
    conditions.sort_by_key(|condition| {
        !condition
            .label
            .split([' ', '=', '.'])
            .filter(|part| !part.is_empty() && *part != "id" && !part.eq_ignore_ascii_case(&alias))
            .any(|column| names_a_key(&alias, &column.to_ascii_lowercase()))
    });
}

/// Whether foreign `key` points at `relation` in `namespace`.
fn points_at(key: &ForeignKey, namespace: &str, relation: &Relation) -> bool {
    key.referenced_namespace.eq_ignore_ascii_case(namespace)
        && key.referenced_relation.eq_ignore_ascii_case(&relation.name)
}

/// Whether an alias points at a key column: the column starts with the whole
/// alias (`a`, `assignee`), or they share a stem of four letters or more
/// (`inviter`, `invited_by`).
fn names_a_key(alias: &str, column: &str) -> bool {
    let shared = alias
        .chars()
        .zip(column.chars())
        .take_while(|(a, b)| a == b)
        .count();
    shared == alias.len() || shared >= 4
}

/// How two tables join along one foreign key: pairs of (column in the first
/// table, column in the second).
pub(super) struct Link {
    pairs: Vec<(String, String)>,
}

impl Link {
    /// The same link, from the second table's side.
    fn reversed(self) -> Link {
        Link {
            pairs: self
                .pairs
                .into_iter()
                .map(|(first, second)| (second, first))
                .collect(),
        }
    }

    fn first_columns(&self) -> impl Iterator<Item = &str> {
        self.pairs.iter().map(|(first, _)| first.as_str())
    }

    fn second_columns(&self) -> impl Iterator<Item = &str> {
        self.pairs.iter().map(|(_, second)| second.as_str())
    }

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

/// Whether every `a = b` of `condition` is already in `written` (the
/// statement in [`plain`] form), either way round, ignoring spacing, case and quotes.
pub(super) fn already_written(written: &str, condition: &str) -> bool {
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
    let initials = super::matching::initials(table);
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
