//! Tables, views, CTEs and schemas, after `FROM`, `JOIN`, `UPDATE` and the like.

use super::{Completer, Names, Reason, Score, Suggestion, SuggestionKind};
use crate::TokenKind;
use crate::schema::{Relation, RelationKind};

impl Completer<'_> {
    /// Tables, with those a foreign key links to the query first, in the
    /// order their join clauses would be offered.
    pub(super) fn tables_linked_first(&self) -> Vec<Suggestion> {
        let mut linked: Vec<(&str, &str)> = Vec::new();
        for source in self.joined_sources().iter().rev() {
            if let Some((namespace, relation)) = self.joinable_table(source) {
                for (candidate_namespace, candidate, _) in self.links_from(namespace, relation) {
                    linked.push((candidate_namespace, &candidate.name));
                }
            }
        }
        // Where each linked table first comes, looked up once per table.
        let mut first_link: std::collections::HashMap<(&str, &str), usize> =
            std::collections::HashMap::new();
        for (index, table) in linked.iter().enumerate() {
            first_link.entry(*table).or_insert(index);
        }
        let mut tables = self.tables();
        for table in &mut tables {
            let link = table
                .namespace()
                .and_then(|namespace| first_link.get(&(namespace, table.label.as_str())))
                .copied();
            table.score.set_order(link.unwrap_or(usize::MAX));
        }
        tables
    }

    /// Tables (and views when `views`), only those in `namespace` when given.
    pub(super) fn tables_where(&self, views: bool, namespace: Option<&str>) -> Vec<Suggestion> {
        self.tables()
            .into_iter()
            .filter(|suggestion| match suggestion.kind {
                SuggestionKind::Table => true,
                SuggestionKind::View => views,
                _ => false,
            })
            .filter(|suggestion| {
                namespace.is_none_or(|wanted| {
                    suggestion
                        .namespace()
                        .is_some_and(|namespace| namespace.eq_ignore_ascii_case(wanted))
                })
            })
            .map(|suggestion| match namespace {
                // `ON archive.|` already says where: write the bare name.
                Some(_) => Suggestion {
                    insert: self.identifier(&suggestion.label),
                    ..suggestion
                },
                None => suggestion,
            })
            .collect()
    }

    /// The CTEs the cursor can name: inside a CTE's body, only those defined
    /// before it (and itself, in `WITH RECURSIVE`).
    pub(super) fn visible_ctes(&self) -> impl Iterator<Item = &crate::scope::Cte> {
        let at = self.scope.prefix_start;
        let inside = self
            .scope
            .ctes
            .iter()
            .position(|cte| cte.body.start <= at && at <= cte.body.end);
        let recursive = self.scope.recursive;
        self.scope
            .ctes
            .iter()
            .enumerate()
            .filter_map(move |(index, cte)| match inside {
                Some(current) if index > current || (index == current && !recursive) => None,
                _ => Some(cte),
            })
    }

    /// Whether the join being written takes no condition: `CROSS JOIN`, `NATURAL JOIN`.
    pub(super) fn joins_without_condition(&self) -> bool {
        // The `JOIN` is the last token before the table being typed.
        self.tokens
            .last_before(self.scope.prefix_start)
            .is_some_and(|join| {
                self.tokens.preceded_by(join, "CROSS") || self.tokens.preceded_by(join, "NATURAL")
            })
    }

    /// Whether the word being typed after `JOIN` is already followed by an
    /// alias or `ON`: `JOIN pro|jects p ON …`.
    pub(super) fn join_already_written(&self) -> bool {
        let tokens = self.tokens;
        let end = self.scope.word_end;
        let next = tokens.starting_before(end);
        let apart = tokens
            .get(next)
            .is_some_and(|token| token.range.start > end);
        let alias_or_on = match tokens.kind(next) {
            Some(TokenKind::QuotedIdentifier) => true,
            Some(TokenKind::Word) => {
                tokens.is_any(next, &["ON", "AS"])
                    || !crate::is_keyword(tokens.text_of(next), self.dialect)
            }
            _ => false,
        };
        apart && alias_or_on
    }

    /// Everything that can go where a table does: the statement's CTEs, the
    /// schema's tables and views, tables the script creates (and built-in
    /// ones), and the schemas to qualify a name with.
    pub(super) fn tables(&self) -> Vec<Suggestion> {
        let default = self.dialect.default_namespace();
        let mut suggestions = self.cte_suggestions();
        suggestions.extend(self.schema_table_suggestions());
        suggestions.extend(self.extra_table_suggestions());
        suggestions.extend(
            self.schema
                .namespaces
                .iter()
                .filter(|namespace| namespace.name != default)
                .map(|namespace| Suggestion {
                    label: namespace.name.clone(),
                    insert: self.identifier(&namespace.name),
                    kind: SuggestionKind::Schema,
                    detail: "schema".into(),
                    names: Names::Nothing,
                    score: Score::default(),
                }),
        );
        for suggestion in &mut suggestions {
            let off_path = suggestion
                .namespace()
                .is_some_and(|namespace| namespace != default);
            if off_path {
                suggestion.tag(Reason::OffSearchPath);
            }
        }
        suggestions
    }

    /// The CTEs visible here.
    fn cte_suggestions(&self) -> Vec<Suggestion> {
        self.visible_ctes()
            .map(|cte| Suggestion {
                label: cte.name.clone(),
                insert: self.identifier(&cte.name),
                kind: SuggestionKind::Table,
                detail: "CTE".into(),
                names: Names::Cte,
                score: Score::default(),
            })
            .collect()
    }

    /// The schema's tables and views, qualified outside the default namespace.
    fn schema_table_suggestions(&self) -> impl Iterator<Item = Suggestion> + '_ {
        let default = self.dialect.default_namespace();
        self.schema.relations().map(move |(namespace, relation)| {
            let insert = if namespace == default {
                self.identifier(&relation.name)
            } else {
                format!(
                    "{}.{}",
                    self.identifier(namespace),
                    self.identifier(&relation.name)
                )
            };
            Suggestion {
                label: relation.name.clone(),
                insert,
                kind: relation_kind(relation),
                detail: namespace.to_string(),
                names: Names::Table,
                score: Score::default(),
            }
        })
    }

    /// Tables the script created, and (once typing shows it) the database's
    /// built-in ones. A built-in table function is written as a call.
    fn extra_table_suggestions(&self) -> impl Iterator<Item = Suggestion> + '_ {
        let typed = self.scope.prefix.to_ascii_lowercase();
        self.extra.iter().filter_map(move |(namespace, relation)| {
            let built_in = super::catalog::built_in(self.dialect)
                .iter()
                .any(|(_, candidate)| candidate.name == relation.name);
            if built_in && (typed.len() < 2 || !relation.name.starts_with(&typed)) {
                return None;
            }
            if built_in && super::catalog::is_table_function(&relation.name, self.dialect) {
                return Some(Suggestion {
                    label: format!("{}()", relation.name),
                    insert: format!("{}(", relation.name),
                    kind: SuggestionKind::Function,
                    detail: namespace.clone(),
                    names: Names::Nothing,
                    score: Score::default(),
                });
            }
            Some(Suggestion {
                label: relation.name.clone(),
                insert: self.identifier(&relation.name),
                kind: relation_kind(relation),
                detail: namespace.clone(),
                names: Names::Table,
                score: Score::default(),
            })
        })
    }
}

pub(super) fn relation_kind(relation: &Relation) -> SuggestionKind {
    match relation.kind {
        RelationKind::Table => SuggestionKind::Table,
        RelationKind::View | RelationKind::MaterializedView => SuggestionKind::View,
    }
}
