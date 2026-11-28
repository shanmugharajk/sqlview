//! Keywords, functions, and writing names the way SQL needs them.

use super::{Completer, Suggestion, SuggestionKind};
use crate::Dialect;
use crate::schema::Function;

impl Completer<'_> {
    pub(super) fn keywords(&self, keywords: &[&str]) -> Vec<Suggestion> {
        let lowercase = self.typing_lowercase();
        keywords
            .iter()
            .map(|keyword| {
                let text = if lowercase {
                    keyword.to_lowercase()
                } else {
                    keyword.to_string()
                };
                Suggestion {
                    label: text.clone(),
                    insert: text,
                    kind: SuggestionKind::Keyword,
                    detail: String::new(),
                }
            })
            .collect()
    }

    /// Keywords the grammar expects here, in the case being typed, ahead of
    /// anything else.
    pub(super) fn expected_keywords(&self, keywords: &[&str]) -> Vec<Suggestion> {
        let lowercase = self.typing_lowercase();
        keywords
            .iter()
            .filter(|keyword| match self.dialect {
                Dialect::Postgres => !SQLITE_ONLY.contains(keyword),
                Dialect::Sqlite => !POSTGRES_ONLY.contains(keyword),
            })
            .map(|keyword| {
                let text = if lowercase {
                    keyword.to_lowercase()
                } else {
                    keyword.to_string()
                };
                Suggestion {
                    label: text.clone(),
                    insert: text,
                    kind: SuggestionKind::Expected,
                    detail: String::new(),
                }
            })
            .collect()
    }

    /// Words offered exactly as written: pragmas and their values.
    pub(super) fn literal_words(&self, words: &[&str]) -> Vec<Suggestion> {
        words
            .iter()
            .map(|word| Suggestion {
                label: word.to_string(),
                insert: word.to_string(),
                kind: SuggestionKind::Expected,
                detail: String::new(),
            })
            .collect()
    }

    /// The statements that can start here, in this dialect.
    pub(super) fn statement_keywords(&self) -> &'static [&'static str] {
        match self.dialect {
            Dialect::Sqlite => SQLITE_STATEMENT_KEYWORDS,
            Dialect::Postgres => POSTGRES_STATEMENT_KEYWORDS,
        }
    }

    /// The attached databases (SQLite) or schemas other than the default.
    pub(super) fn databases(&self) -> Vec<Suggestion> {
        let default = self.dialect.default_namespace();
        self.schema
            .namespaces
            .iter()
            .filter(|namespace| namespace.name != default && namespace.name != "temp")
            .map(|namespace| Suggestion {
                label: namespace.name.clone(),
                insert: self.identifier(&namespace.name),
                kind: SuggestionKind::Schema,
                detail: String::new(),
            })
            .collect()
    }

    /// Type names, for `CAST(x AS |` and `x::|`.
    pub(super) fn types(&self) -> Vec<Suggestion> {
        let types = match self.dialect {
            Dialect::Postgres => POSTGRES_TYPES,
            Dialect::Sqlite => SQLITE_TYPES,
        };
        types
            .iter()
            .map(|name| Suggestion {
                label: name.to_string(),
                insert: name.to_string(),
                kind: SuggestionKind::Keyword,
                detail: "type".into(),
            })
            .collect()
    }

    /// The windows the statement names in its `WINDOW` clause, for `OVER |`.
    pub(super) fn windows(&self) -> Vec<Suggestion> {
        // `WINDOW w1 AS (…), w2 AS (…)`: each name right before `AS (`, after the `WINDOW`.
        let tokens: Vec<crate::Token> = crate::tokenize(self.statement, self.dialect)
            .into_iter()
            .filter(|token| !token.is_trivia())
            .collect();
        let text = |index: usize| &self.statement[tokens[index].range.clone()];
        let Some(window) = (0..tokens.len()).find(|&index| {
            tokens[index].kind == crate::TokenKind::Word
                && text(index).eq_ignore_ascii_case("WINDOW")
        }) else {
            return Vec::new();
        };
        (window + 1..tokens.len().saturating_sub(2))
            .filter(|&index| {
                tokens[index].kind == crate::TokenKind::Word
                    && text(index + 1).eq_ignore_ascii_case("AS")
                    && tokens[index + 2].kind == crate::TokenKind::OpenParen
            })
            .map(|index| Suggestion {
                label: text(index).to_string(),
                insert: self.identifier(text(index)),
                kind: SuggestionKind::Alias,
                detail: "window".into(),
            })
            .collect()
    }

    /// A keyword written inside a longer suggestion, in the statement's own case.
    pub(super) fn keyword_case(&self, keyword: &str) -> String {
        if self.scope.lowercase_keywords {
            keyword.to_lowercase()
        } else {
            keyword.to_string()
        }
    }

    pub(super) fn functions(&self) -> Vec<Suggestion> {
        let dialect_only = match self.dialect {
            Dialect::Sqlite => SQLITE_FUNCTIONS,
            Dialect::Postgres => POSTGRES_FUNCTIONS,
        };
        let lowercase = !self.scope.prefix.chars().any(char::is_uppercase);
        let built_in = COMMON_FUNCTIONS.iter().chain(dialect_only).map(|function| {
            let name = if lowercase {
                function.to_string()
            } else {
                function.to_uppercase()
            };
            Suggestion {
                label: format!("{name}()"),
                insert: format!("{name}("),
                kind: SuggestionKind::Function,
                detail: String::new(),
            }
        });
        let default = self.dialect.default_namespace();
        let own = self.schema.namespaces.iter().flat_map(|namespace| {
            namespace.functions.iter().map(move |function| {
                let qualified = if namespace.name == default {
                    self.identifier(&function.name)
                } else {
                    format!(
                        "{}.{}",
                        self.identifier(&namespace.name),
                        self.identifier(&function.name)
                    )
                };
                self.function_suggestion(function, &qualified)
            })
        });
        own.chain(built_in).collect()
    }

    /// Functions, but no aggregates where they aren't allowed (`WHERE`, `GROUP BY`).
    pub(super) fn functions_allowed_here(&self) -> Vec<Suggestion> {
        let allowed = self.aggregates_allowed();
        self.functions()
            .into_iter()
            .filter(|function| allowed || !Self::is_aggregate(&function.label))
            .collect()
    }

    /// The database's own functions in `namespace`, for after `namespace.`.
    /// Where a table goes, only those that return rows.
    pub(super) fn functions_in(&self, namespace: &str, table_position: bool) -> Vec<Suggestion> {
        self.schema
            .namespaces
            .iter()
            .filter(|candidate| candidate.name.eq_ignore_ascii_case(namespace))
            .flat_map(|namespace| &namespace.functions)
            .filter(|function| !table_position || returns_rows(function))
            .map(|function| self.function_suggestion(function, &self.identifier(&function.name)))
            .collect()
    }

    /// Whether the word before `qualifier.` puts a table here: `FROM`, `JOIN`, …
    pub(super) fn typing_a_table(&self) -> bool {
        let before = self.statement[..self.scope.prefix_start]
            .trim_end_matches('.')
            .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '"')
            .trim_end();
        let word = before
            .rsplit(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or_default();
        ["FROM", "JOIN", "INTO", "UPDATE", "TABLE", "USING"]
            .iter()
            .any(|keyword| keyword.eq_ignore_ascii_case(word))
            || before.ends_with(',')
    }

    /// A function of the database, written `written`, showing its signature.
    fn function_suggestion(&self, function: &Function, written: &str) -> Suggestion {
        Suggestion {
            label: format!("{}()", function.name),
            // Overloads differ only in their detail; the menu keeps the first.
            insert: format!("{written}("),
            kind: SuggestionKind::Function,
            detail: format!("({}) → {}", function.arguments, function.result),
        }
    }

    /// Keywords follow the case the user types: `sel` suggests `select`.
    /// Keywords follow the case being typed, or else the case the statement already uses.
    pub(super) fn typing_lowercase(&self) -> bool {
        let prefix = &self.scope.prefix;
        if prefix.is_empty() {
            self.scope.lowercase_keywords
        } else {
            !prefix.chars().any(char::is_uppercase)
        }
    }

    /// `name` as it must be written: bare when SQL reads it back the same,
    /// quoted otherwise. Reserved words and spaces always need quotes;
    /// capitals do in Postgres, which folds unquoted names to lowercase.
    pub(super) fn identifier(&self, name: &str) -> String {
        let folds_case = self.dialect == Dialect::Postgres;
        let allowed = |c: char| {
            c == '_'
                || c.is_ascii_digit()
                || c.is_ascii_lowercase()
                || (!folds_case && c.is_ascii_uppercase())
        };
        let plain = name
            .chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
            && name.chars().all(allowed)
            && !RESERVED_WORDS
                .iter()
                .any(|reserved| reserved.eq_ignore_ascii_case(name));
        if plain {
            name.to_string()
        } else {
            self.dialect.quote_identifier(name)
        }
    }
}

/// Words that can't be used as a bare name in either dialect.
pub(super) const RESERVED_WORDS: &[&str] = &[
    "ALL",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "BETWEEN",
    "BOTH",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DO",
    "DROP",
    "ELSE",
    "END",
    "EXCEPT",
    "EXISTS",
    "FALSE",
    "FETCH",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "GRANT",
    "GROUP",
    "HAVING",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "LEADING",
    "LEFT",
    "LIKE",
    "LIMIT",
    "NATURAL",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "PRIMARY",
    "REFERENCES",
    "RIGHT",
    "SELECT",
    "SET",
    "TABLE",
    "THEN",
    "TO",
    "TRAILING",
    "TRUE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USER",
    "USING",
    "VALUES",
    "WHEN",
    "WHERE",
    "WITH",
];

const SQLITE_STATEMENT_KEYWORDS: &[&str] = &[
    "SELECT",
    "WITH",
    "INSERT INTO",
    "UPDATE",
    "DELETE FROM",
    "REPLACE INTO",
    "CREATE TABLE",
    "CREATE INDEX",
    "CREATE VIEW",
    "CREATE TRIGGER",
    "ALTER TABLE",
    "DROP TABLE",
    "EXPLAIN",
    "EXPLAIN QUERY PLAN",
    "PRAGMA",
    "VACUUM",
    "ANALYZE",
    "ATTACH",
    "DETACH",
    "REINDEX",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "RELEASE",
];

const POSTGRES_STATEMENT_KEYWORDS: &[&str] = &[
    "SELECT",
    "WITH",
    "INSERT INTO",
    "UPDATE",
    "DELETE FROM",
    "CREATE TABLE",
    "CREATE INDEX",
    "CREATE VIEW",
    "CREATE MATERIALIZED VIEW",
    "CREATE FUNCTION",
    "ALTER TABLE",
    "DROP TABLE",
    "TRUNCATE",
    "EXPLAIN",
    "EXPLAIN ANALYZE",
    "COPY",
    "VACUUM",
    "ANALYZE",
    "GRANT",
    "REVOKE",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
];

pub(super) const AFTER_TABLE_KEYWORDS: &[&str] = &[
    "WHERE",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "ON",
    "AS",
    "GROUP BY",
    "ORDER BY",
    "LIMIT",
    "SET",
    "VALUES",
    "USING",
];

/// Keywords that can begin an expression. Operators like `AND` or `IN` only
/// follow one, and the grammar offers those there.
pub(super) const STARTING_KEYWORDS: &[&str] = &[
    "NOT", "EXISTS", "CASE", "NULL", "TRUE", "FALSE", "DISTINCT", "SELECT", "INTERVAL",
];

pub(super) const COMMON_FUNCTIONS: &[&str] = &[
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "coalesce",
    "nullif",
    "lower",
    "upper",
    "length",
    "trim",
    "replace",
    "substr",
    "round",
    "abs",
    "cast",
    "random",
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

pub(super) const SQLITE_FUNCTIONS: &[&str] = &[
    "date",
    "datetime",
    "strftime",
    "julianday",
    "ifnull",
    "group_concat",
    "instr",
    "printf",
    "json_extract",
    "typeof",
    "last_insert_rowid",
    "changes",
    "total_changes",
    "unixepoch",
    "randomblob",
    "hex",
    "quote",
    "iif",
    "json",
    "json_object",
    "json_array",
    "json_group_array",
];

pub(super) const POSTGRES_FUNCTIONS: &[&str] = &[
    "now",
    "date_trunc",
    "extract",
    "to_char",
    "string_agg",
    "array_agg",
    "jsonb_build_object",
    "json_agg",
    "generate_series",
    "greatest",
    "least",
    "concat",
    "split_part",
    "age",
];

/// Whether a function returns rows, so it can stand where a table does.
fn returns_rows(function: &Function) -> bool {
    let result = function.result.trim_start().to_ascii_uppercase();
    result.starts_with("SETOF") || result.starts_with("TABLE")
}

/// Keywords only Postgres has.
const POSTGRES_ONLY: &[&str] = &[
    "ILIKE",
    "NOT ILIKE",
    "FOR UPDATE",
    "DISTINCT FROM",
    "NOT DISTINCT FROM",
];

/// Keywords only SQLite has.
const SQLITE_ONLY: &[&str] = &["GLOB", "REGEXP", "INDEXED BY", "NOT INDEXED"];

const POSTGRES_TYPES: &[&str] = &[
    "integer",
    "bigint",
    "smallint",
    "numeric",
    "real",
    "double precision",
    "text",
    "varchar",
    "char",
    "boolean",
    "date",
    "time",
    "timestamp",
    "timestamptz",
    "interval",
    "uuid",
    "json",
    "jsonb",
    "bytea",
    "inet",
];

const SQLITE_TYPES: &[&str] = &["INTEGER", "REAL", "TEXT", "BLOB", "NUMERIC"];
