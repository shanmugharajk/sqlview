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
    /// Whether `$tag$ … $tag$` is a string, as in Postgres function bodies.
    pub(crate) fn has_dollar_quoted_strings(self) -> bool {
        self == Dialect::Postgres
    }

    /// Whether `` `name` `` and `[name]` quote identifiers, as in SQLite.
    pub(crate) fn has_bracket_and_backtick_identifiers(self) -> bool {
        self == Dialect::Sqlite
    }
}
