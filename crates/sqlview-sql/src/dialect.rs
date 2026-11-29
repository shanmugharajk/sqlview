//! The dialects sqlview speaks, and the small facts that differ between
//! them: how names are quoted and qualified, which namespace is the default,
//! and which quotes the lexer accepts.

/// The SQL dialects sqlview understands.
///
/// Drivers report their dialect; the language tools use it to lex, split and
/// complete SQL the way that database reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Sqlite,
    Postgres,
}

impl Dialect {
    /// `name` quoted as an identifier, so any name is safe in generated SQL.
    pub fn quote_identifier(self, name: &str) -> String {
        // Both dialects use standard double quotes, doubled inside the name.
        format!("\"{}\"", name.replace('"', "\"\""))
    }

    /// The namespace unqualified names resolve to: SQLite's `main` database,
    /// or Postgres's `public` schema.
    pub fn default_namespace(self) -> &'static str {
        match self {
            Dialect::Sqlite => "main",
            Dialect::Postgres => "public",
        }
    }

    /// `name` quoted, and qualified with its namespace unless that's the default one.
    pub fn qualified_name(self, namespace: &str, name: &str) -> String {
        let name = self.quote_identifier(name);
        if namespace == self.default_namespace() {
            name
        } else {
            format!("{}.{name}", self.quote_identifier(namespace))
        }
    }

    /// Whether `$tag$ … $tag$` is a string, as in Postgres function bodies.
    pub(crate) fn has_dollar_quoted_strings(self) -> bool {
        self == Dialect::Postgres
    }

    /// Whether `` `name` `` and `[name]` quote identifiers, as in SQLite.
    pub(crate) fn has_bracket_and_backtick_identifiers(self) -> bool {
        self == Dialect::Sqlite
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualifies_names_outside_the_default_namespace() {
        assert_eq!(Dialect::Sqlite.qualified_name("main", "t"), "\"t\"");
        assert_eq!(
            Dialect::Postgres.qualified_name("sales", "orders"),
            "\"sales\".\"orders\""
        );
    }

    #[test]
    fn quotes_identifiers_safely() {
        assert_eq!(Dialect::Sqlite.quote_identifier("users"), "\"users\"");
        assert_eq!(
            Dialect::Postgres.quote_identifier("we\"ird"),
            "\"we\"\"ird\""
        );
    }
}
