//! Tables, views, CTEs and schemas, after `FROM`, `JOIN`, `UPDATE` and the like.

use super::{Completer, Suggestion, SuggestionKind};
use crate::schema::{Relation, RelationKind};

impl Completer<'_> {
    pub(super) fn tables(&self) -> Vec<Suggestion> {
        let default = self.dialect.default_namespace();
        let mut suggestions: Vec<Suggestion> = self
            .scope
            .ctes
            .iter()
            .map(|cte| Suggestion {
                label: cte.name.clone(),
                insert: self.identifier(&cte.name),
                kind: SuggestionKind::Table,
                detail: "CTE".into(),
            })
            .collect();
        suggestions.extend(self.schema.relations().map(|(namespace, relation)| {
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
            }
        }));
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
                }),
        );
        suggestions
    }
}

pub(super) fn relation_kind(relation: &Relation) -> SuggestionKind {
    match relation.kind {
        RelationKind::Table => SuggestionKind::Table,
        RelationKind::View | RelationKind::MaterializedView => SuggestionKind::View,
    }
}
