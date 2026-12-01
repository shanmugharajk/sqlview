//! What comes next in statements that define things: `CREATE`, `ALTER` and
//! `DROP`.
//!
//! A table is made of items, each a column definition (`name type
//! constraints…`) or a table constraint (`PRIMARY KEY (…)`). `CREATE TABLE`
//! lists them in its parentheses and `ALTER TABLE … ADD` takes one, so both
//! read an item the same way, in `table_item`.

use super::{Before, Next};
use crate::{Dialect, TokenKind};

const SQLITE_CREATE: &[&str] = &[
    "TABLE",
    "VIEW",
    "INDEX",
    "UNIQUE INDEX",
    "TRIGGER",
    "VIRTUAL TABLE",
    "TEMP TABLE",
    "TEMP VIEW",
];
const POSTGRES_CREATE: &[&str] = &[
    "TABLE",
    "VIEW",
    "INDEX",
    "UNIQUE INDEX",
    "MATERIALIZED VIEW",
    "FUNCTION",
    "OR REPLACE",
    "SCHEMA",
    "SEQUENCE",
    "TRIGGER",
    "TYPE",
    "EXTENSION",
    "TEMPORARY TABLE",
];
const SQLITE_DROP: &[&str] = &["TABLE", "VIEW", "INDEX", "TRIGGER"];
const POSTGRES_DROP: &[&str] = &[
    "TABLE",
    "VIEW",
    "MATERIALIZED VIEW",
    "INDEX",
    "SCHEMA",
    "FUNCTION",
    "SEQUENCE",
    "TRIGGER",
    "TYPE",
    "EXTENSION",
];
const POSTGRES_ALTER: &[&str] = &[
    "TABLE",
    "VIEW",
    "MATERIALIZED VIEW",
    "INDEX",
    "SCHEMA",
    "SEQUENCE",
    "FUNCTION",
    "TYPE",
    "ROLE",
    "DATABASE",
];
/// What a statement can create whose name comes right after the word.
const CREATED_KINDS: &[&str] = &[
    "TABLE",
    "VIEW",
    "INDEX",
    "TRIGGER",
    "SEQUENCE",
    "SCHEMA",
    "FUNCTION",
    "PROCEDURE",
    "TYPE",
];

const COLUMN_CONSTRAINTS: &[&str] = &[
    "PRIMARY KEY",
    "NOT NULL",
    "UNIQUE",
    "DEFAULT",
    "REFERENCES",
    "CHECK",
    "COLLATE",
    "GENERATED ALWAYS AS",
];
const TABLE_CONSTRAINTS: &[&str] = &[
    "PRIMARY KEY",
    "FOREIGN KEY",
    "UNIQUE",
    "CHECK",
    "CONSTRAINT",
];
const NAMED_CONSTRAINTS: &[&str] = &["PRIMARY KEY", "FOREIGN KEY", "UNIQUE", "CHECK"];
/// The words a table constraint starts with, which a column's name never is.
const STARTS_CONSTRAINT: &[&str] = &["CONSTRAINT", "PRIMARY", "FOREIGN", "UNIQUE", "CHECK"];
const AFTER_SQLITE_PRIMARY_KEY: &[&str] = &["AUTOINCREMENT", "ASC", "DESC", "NOT NULL"];
const AFTER_REFERENCE: &[&str] = &["ON DELETE", "ON UPDATE"];
const REFERENTIAL_ACTIONS: &[&str] = &[
    "CASCADE",
    "SET NULL",
    "SET DEFAULT",
    "RESTRICT",
    "NO ACTION",
];
const SQLITE_TABLE_OPTIONS: &[&str] = &["WITHOUT ROWID", "STRICT"];

const SQLITE_ALTER_TABLE: &[&str] = &["ADD COLUMN", "RENAME TO", "RENAME COLUMN", "DROP COLUMN"];
const POSTGRES_ALTER_TABLE: &[&str] = &[
    "ADD COLUMN",
    "ALTER COLUMN",
    "DROP COLUMN",
    "RENAME COLUMN",
    "RENAME TO",
    "ADD CONSTRAINT",
    "DROP CONSTRAINT",
    "RENAME CONSTRAINT",
    "OWNER TO",
    "SET SCHEMA",
    "ENABLE ROW LEVEL SECURITY",
    "DISABLE ROW LEVEL SECURITY",
];
const ALTER_COLUMN: &[&str] = &[
    "TYPE",
    "SET DEFAULT",
    "DROP DEFAULT",
    "SET NOT NULL",
    "DROP NOT NULL",
    "SET DATA TYPE",
];
const DROP_BEHAVIOURS: &[&str] = &["CASCADE", "RESTRICT"];
const TRIGGER_EVENTS: &[&str] = &["INSERT", "UPDATE", "DELETE", "UPDATE OF"];
const INDEX_METHODS: &[&str] = &["btree", "hash", "gin", "gist", "brin", "spgist"];
const AFTER_RETURN_TYPE: &[&str] = &[
    "AS",
    "LANGUAGE",
    "IMMUTABLE",
    "STABLE",
    "VOLATILE",
    "STRICT",
    "SECURITY DEFINER",
];
const AFTER_FUNCTION_BODY: &[&str] = &[
    "LANGUAGE",
    "IMMUTABLE",
    "STABLE",
    "VOLATILE",
    "STRICT",
    "SECURITY DEFINER",
];

impl Before<'_> {
    /// The word at token `index`, in uppercase, to match on.
    fn upper(&self, index: usize) -> Option<String> {
        self.tokens.word(index).map(str::to_ascii_uppercase)
    }

    fn is_postgres(&self) -> bool {
        self.dialect == Dialect::Postgres
    }

    /// `keywords` in Postgres, nothing in SQLite, which has no such words here.
    fn only_in_postgres(&self, keywords: &'static [&'static str]) -> Next {
        if self.is_postgres() {
            Next::Only(keywords)
        } else {
            Next::Nothing
        }
    }

    /// A table to name: no views.
    fn a_table() -> Next {
        Next::Tables {
            views: false,
            namespace: None,
        }
    }

    // --- CREATE -----------------------------------------------------------

    pub(super) fn create(&self, last: usize, typed: &str) -> Option<Next> {
        if last == 0 {
            return Some(Next::Only(match self.dialect {
                Dialect::Sqlite => SQLITE_CREATE,
                Dialect::Postgres => POSTGRES_CREATE,
            }));
        }
        let word = self.upper(last);
        match word.as_deref() {
            Some("TEMP" | "TEMPORARY") if last == 1 => {
                return Some(Next::Only(&["TABLE", "VIEW", "TRIGGER"]));
            }
            Some("OR") if last == 1 => return Some(self.only_in_postgres(&["REPLACE"])),
            Some("REPLACE") if last == 2 => {
                return Some(Next::Only(&["VIEW", "FUNCTION", "PROCEDURE"]));
            }
            Some("MATERIALIZED") => return Some(Next::Only(&["VIEW"])),
            Some("IF") => return Some(Next::Only(&["NOT EXISTS"])),
            _ => {}
        }
        let kind_at = (1..=last.min(4)).find(|&index| self.tokens.is_any(index, CREATED_KINDS))?;
        let kind = self.upper(kind_at)?;
        // Right after the kind (or `IF NOT EXISTS`): naming the new object.
        if last == kind_at
            || (word.as_deref() == Some("EXISTS") && self.tokens.preceded_by(last, "NOT"))
        {
            return Some(Next::Nothing);
        }
        match kind.as_str() {
            "TABLE" => self.create_table(last, kind_at, typed),
            "INDEX" => self.create_index(last, kind_at),
            "TRIGGER" => self.create_trigger(last, kind_at),
            "FUNCTION" | "PROCEDURE" => self.create_function(last, kind_at),
            "VIEW" if self.name_ends_at(kind_at, last) => Some(Next::Only(&["AS"])),
            _ => None,
        }
    }

    /// Where the `[schema.]name` right after `kind_at` (or after its
    /// `IF NOT EXISTS`) ends.
    fn name_end(&self, kind_at: usize) -> usize {
        let mut start = kind_at + 1;
        if self.tokens.is(start, "IF") {
            start += 3;
        }
        if self.tokens.kind(start + 1) == Some(TokenKind::Dot) {
            start + 2
        } else {
            start
        }
    }

    /// Whether `last` ends the name right after `kind_at`.
    fn name_ends_at(&self, kind_at: usize, last: usize) -> bool {
        last == self.name_end(kind_at)
    }

    /// Whether tokens `start..=last` are one `[schema.]name`.
    fn names_one_table(&self, start: usize, last: usize) -> bool {
        last == start || (last == start + 2 && self.tokens.kind(start + 1) == Some(TokenKind::Dot))
    }

    fn create_table(&self, last: usize, kind_at: usize, typed: &str) -> Option<Next> {
        if self.tokens.preceded_by(kind_at, "VIRTUAL") {
            return Some(if self.name_ends_at(kind_at, last) {
                Next::Only(&["USING"])
            } else if self.tokens.is(last, "USING") {
                Next::Literal(&["fts5", "fts4", "rtree", "geopoly"])
            } else {
                Next::Nothing
            });
        }
        // `CREATE TABLE t AS …` has no column list: the query decides.
        let open = self.name_end(kind_at) + 1;
        if self.tokens.kind(open) != Some(TokenKind::OpenParen) {
            return None;
        }
        match self.tokens.matching(open) {
            Some(close) => Some(self.after_column_list(close, last)),
            None => self.table_item(self.item_start(open, last), last, typed),
        }
    }

    /// After the column list closed at `close`: SQLite's table options.
    fn after_column_list(&self, close: usize, last: usize) -> Next {
        if self.dialect != Dialect::Sqlite {
            return Next::Nothing;
        }
        if self.tokens.is(last, "WITHOUT") {
            Next::Only(&["ROWID"])
        } else if last == close || self.tokens.kind(last) == Some(TokenKind::Comma) {
            Next::Only(SQLITE_TABLE_OPTIONS)
        } else {
            Next::Nothing
        }
    }

    /// Where the item the end is in starts, in the list opened at `open`:
    /// after its last comma. Past `last` when the item isn't begun.
    fn item_start(&self, open: usize, last: usize) -> usize {
        let in_list = self.tokens.depth(open) + 1;
        (open + 1..=last)
            .rev()
            .find(|&index| {
                self.tokens.kind(index) == Some(TokenKind::Comma)
                    && self.tokens.depth(index) == in_list
            })
            .map_or(open + 1, |comma| comma + 1)
    }

    // --- A table's items --------------------------------------------------

    /// What comes next in the column definition or table constraint that
    /// starts at token `start` and runs to `last`.
    fn table_item(&self, start: usize, last: usize, typed: &str) -> Option<Next> {
        if start > last {
            // A column's name comes; a constraint once two letters show it.
            return Some(if typed.chars().count() < 2 {
                Next::Nothing
            } else {
                Next::Only(TABLE_CONSTRAINTS)
            });
        }
        if let Some(open) = self.tokens.open_at_end().filter(|&open| open > start) {
            return self.in_item_parentheses(start, open, last);
        }
        // A collation's name, a generated column's expression: not this grammar's.
        if self.tokens.is_any(last, &["COLLATE", "AS"]) {
            return None;
        }
        self.after_item_word(start, last)
            .or_else(|| Some(self.after_item_part(start, last)))
    }

    /// Inside parentheses of the item that starts at `start`, the innermost
    /// opened at `open`: a constraint's columns, a referenced table's, a
    /// type's size, or an expression the context completes.
    fn in_item_parentheses(&self, start: usize, open: usize, last: usize) -> Option<Next> {
        let starts_entry = last == open || self.tokens.kind(last) == Some(TokenKind::Comma);
        let entry = |next: Next| Some(if starts_entry { next } else { Next::Nothing });
        if self.in_expression(start, open) {
            return None;
        }
        if self.tokens.is_any(open - 1, &["KEY", "UNIQUE"]) {
            return entry(Next::TargetColumns {
                listed: self.tokens.names_in(open + 1..last + 1),
            });
        }
        if self.opens_referenced_columns(open) {
            return entry(Next::ReferencedColumns);
        }
        // A type's size: `numeric(10, 2)`.
        Some(Next::Nothing)
    }

    /// Whether the parenthesis at `open`, or one around it within the item
    /// that starts at `start`, holds an expression: a `CHECK`, a `DEFAULT`
    /// or a generated column's `AS (…)`.
    fn in_expression(&self, start: usize, open: usize) -> bool {
        let mut open = Some(open);
        while let Some(index) = open.filter(|&index| index > start) {
            if self.tokens.is_any(index - 1, &["CHECK", "DEFAULT", "AS"]) {
                return true;
            }
            open = self.tokens.enclosing_open(index);
        }
        false
    }

    /// Whether the `(` at `open` lists the columns of a `REFERENCES table (`.
    fn opens_referenced_columns(&self, open: usize) -> bool {
        let table_start = if open >= 3 && self.tokens.kind(open - 2) == Some(TokenKind::Dot) {
            open - 3
        } else {
            open - 1
        };
        self.tokens.is_name(open - 1) && self.tokens.preceded_by(table_start, "REFERENCES")
    }

    /// The word at `last` asks for a particular next word.
    fn after_item_word(&self, start: usize, last: usize) -> Option<Next> {
        let is_constraint = self.tokens.is_any(start, STARTS_CONSTRAINT);
        let follows = |keyword| self.tokens.preceded_by(last, keyword);
        let next = match self.upper(last)?.as_str() {
            "CONSTRAINT" => Next::Nothing,
            "PRIMARY" | "FOREIGN" => Next::Only(&["KEY"]),
            "NOT" => Next::Only(&["NULL"]),
            "DEFAULT" => Next::Expression,
            "GENERATED" if self.is_postgres() => {
                Next::Only(&["ALWAYS AS IDENTITY", "BY DEFAULT AS IDENTITY", "ALWAYS AS"])
            }
            "GENERATED" => Next::Only(&["ALWAYS AS"]),
            "REFERENCES" => Self::a_table(),
            "ON" => Next::Only(&["DELETE", "UPDATE"]),
            "DELETE" | "UPDATE" if follows("ON") => Next::Only(REFERENTIAL_ACTIONS),
            // A parenthesis comes: `CHECK (`, a constraint's `PRIMARY KEY (`, `UNIQUE (`.
            "CHECK" => Next::Nothing,
            "KEY" | "UNIQUE" if is_constraint => Next::Nothing,
            "KEY" if follows("PRIMARY") && !self.is_postgres() => {
                Next::Only(AFTER_SQLITE_PRIMARY_KEY)
            }
            _ => return None,
        };
        Some(next)
    }

    /// After a finished part of the item that starts at `start`: its name,
    /// its type, a constraint.
    fn after_item_part(&self, start: usize, last: usize) -> Next {
        let is_constraint = self.tokens.is_any(start, STARTS_CONSTRAINT);
        if last == start && !is_constraint {
            return Next::Types;
        }
        if self.tokens.is(start, "CONSTRAINT") && last == start + 1 {
            return Next::Only(NAMED_CONSTRAINTS);
        }
        if let Some(open) = self.tokens.matching(last) {
            let foreign_key = self.tokens.preceded_by(open, "KEY")
                && open >= 2
                && self.tokens.is(open - 2, "FOREIGN");
            if foreign_key {
                return Next::Only(&["REFERENCES"]);
            }
            if self.opens_referenced_columns(open) {
                return Next::Only(AFTER_REFERENCE);
            }
        }
        let names_referenced_table = self.tokens.is_name(last)
            && (self.tokens.preceded_by(last, "REFERENCES")
                || (last >= 3
                    && self.tokens.kind(last - 1) == Some(TokenKind::Dot)
                    && self.tokens.is(last - 3, "REFERENCES")));
        if names_referenced_table {
            return Next::Only(AFTER_REFERENCE);
        }
        if is_constraint {
            Next::Nothing
        } else {
            Next::Only(COLUMN_CONSTRAINTS)
        }
    }

    // --- CREATE INDEX, TRIGGER, FUNCTION ------------------------------------

    fn create_index(&self, last: usize, kind_at: usize) -> Option<Next> {
        let on = (kind_at..=last).find(|&index| self.tokens.is(index, "ON"));
        let Some(on) = on else {
            // After the index's name.
            return Some(Next::Only(&["ON"]));
        };
        if last == on {
            // An index in another schema can only be on a table there.
            let namespace = (self.tokens.kind(kind_at + 2) == Some(TokenKind::Dot))
                .then(|| self.tokens.word(kind_at + 1).map(str::to_string))
                .flatten();
            return Some(Next::Tables {
                views: false,
                namespace,
            });
        }
        if self.names_one_table(on + 1, last) {
            return Some(self.only_in_postgres(&["USING"]));
        }
        if self.tokens.is(last, "USING") {
            return Some(Next::Literal(INDEX_METHODS));
        }
        match self.tokens.open_at_end() {
            Some(open) if last == open || self.tokens.kind(last) == Some(TokenKind::Comma) => {
                Some(Next::TargetColumns {
                    listed: self.tokens.names_in(open + 1..last + 1),
                })
            }
            Some(_) if self.tokens.kind(last) == Some(TokenKind::Word) => {
                Some(Next::Only(&["COLLATE", "ASC", "DESC"]))
            }
            None if self.tokens.kind(last) == Some(TokenKind::CloseParen)
                && !self.mentions("WHERE") =>
            {
                Some(if self.is_postgres() {
                    Next::Only(&["WHERE", "INCLUDE"])
                } else {
                    Next::Only(&["WHERE"])
                })
            }
            _ => None,
        }
    }

    fn create_trigger(&self, last: usize, kind_at: usize) -> Option<Next> {
        if self.mentions("BEGIN") {
            return None; // The body: its own statements decide.
        }
        let word = self.upper(last);
        if self.name_ends_at(kind_at, last) {
            return Some(Next::Only(&["BEFORE", "AFTER", "INSTEAD OF"]));
        }
        let on = (kind_at..=last).find(|&index| self.tokens.is(index, "ON"));
        let next = match (word.as_deref(), on) {
            (Some("BEFORE" | "AFTER"), None) => Next::Only(TRIGGER_EVENTS),
            (Some("OF"), None) if self.tokens.preceded_by(last, "INSTEAD") => {
                Next::Only(TRIGGER_EVENTS)
            }
            (Some("OF"), None) => Next::TargetColumns { listed: Vec::new() },
            (Some("INSERT" | "UPDATE" | "DELETE"), None) => Next::Only(&["ON"]),
            (_, None) if self.tokens.kind(last) == Some(TokenKind::Word) && self.mentions("OF") => {
                Next::Only(&["ON"])
            }
            (Some("ON"), Some(_)) => Next::Tables {
                views: true,
                namespace: None,
            },
            (Some("ROW"), Some(_)) => Next::Only(&["BEGIN", "WHEN"]),
            (_, Some(on)) if self.names_one_table(on + 1, last) => {
                Next::Only(&["BEGIN", "FOR EACH ROW", "WHEN"])
            }
            (_, Some(_)) if self.mentions("WHEN") && self.ends_operand(last) => {
                Next::Only(&["BEGIN", "AND", "OR"])
            }
            _ => return None,
        };
        Some(next)
    }

    /// A function's header: its arguments, what it returns, its attributes.
    fn create_function(&self, last: usize, kind_at: usize) -> Option<Next> {
        let arguments = (kind_at + 1..=last)
            .find(|&index| self.tokens.kind(index) == Some(TokenKind::OpenParen));
        let Some(open) = arguments else {
            return Some(Next::Nothing); // Still naming it.
        };
        let Some(close) = self.tokens.matching(open) else {
            return Some(self.in_arguments(open, last));
        };
        let next = match self.upper(last).as_deref() {
            _ if last == close && self.tokens.is(kind_at, "FUNCTION") => Next::Only(&["RETURNS"]),
            _ if last == close => Next::Only(&["LANGUAGE", "AS"]),
            Some("RETURNS" | "SETOF") => Next::Types,
            Some("LANGUAGE") => Next::Literal(&["sql", "plpgsql"]),
            // The body, or the columns of `RETURNS TABLE (…)`.
            Some("AS" | "TABLE") => Next::Nothing,
            _ if self.tokens.kind(last) == Some(TokenKind::String) => {
                Next::Only(AFTER_FUNCTION_BODY)
            }
            _ if self.tokens.open_at_end().is_some() => Next::Nothing,
            _ => Next::Only(AFTER_RETURN_TYPE),
        };
        Some(next)
    }

    /// In a function's argument list opened at `open`: a name, then its type.
    fn in_arguments(&self, open: usize, last: usize) -> Next {
        let starts_argument =
            |index: usize| index == open || self.tokens.kind(index) == Some(TokenKind::Comma);
        if !starts_argument(last) && starts_argument(last - 1) {
            Next::Types
        } else {
            Next::Nothing
        }
    }

    // --- DROP ---------------------------------------------------------------

    pub(super) fn drop(&self, last: usize) -> Option<Next> {
        if last == 0 {
            return Some(Next::Only(match self.dialect {
                Dialect::Sqlite => SQLITE_DROP,
                Dialect::Postgres => POSTGRES_DROP,
            }));
        }
        let kind_at = if self.tokens.is(1, "MATERIALIZED") {
            2
        } else {
            1
        };
        let word = self.upper(last);
        let names_one = last == kind_at
            || word.as_deref() == Some("EXISTS")
            || self.tokens.kind(last) == Some(TokenKind::Comma);
        let next = match (self.upper(kind_at).as_deref(), word.as_deref()) {
            (_, Some("MATERIALIZED")) => Next::Only(&["VIEW"]),
            (_, Some("IF")) => Next::Only(&["EXISTS"]),
            (Some("TABLE"), _) if names_one => Self::a_table(),
            (Some("VIEW"), _) if names_one => Next::Views,
            (Some("SCHEMA"), _) if names_one => Next::Schemas,
            (Some(_), _) if names_one => Next::Nothing,
            (Some("TABLE" | "VIEW" | "SCHEMA" | "SEQUENCE" | "TYPE"), _) => {
                self.only_in_postgres(DROP_BEHAVIOURS)
            }
            _ => Next::Nothing,
        };
        Some(next)
    }

    // --- ALTER --------------------------------------------------------------

    pub(super) fn alter(&self, last: usize, typed: &str) -> Option<Next> {
        if last == 0 {
            return Some(if self.is_postgres() {
                Next::Only(POSTGRES_ALTER)
            } else {
                Next::Only(&["TABLE"])
            });
        }
        if self.tokens.is(last, "MATERIALIZED") {
            return Some(Next::Only(&["VIEW"]));
        }
        if !self.tokens.is(1, "TABLE") {
            return Some(Next::Nothing);
        }
        // `ALTER TABLE [IF EXISTS] [ONLY] [schema.]name`
        let mut table = 2;
        if self.tokens.is(table, "IF") {
            if last == table {
                return Some(Next::Only(&["EXISTS"]));
            }
            table += 2;
        }
        if self.tokens.is(table, "ONLY") {
            table += 1;
        }
        if last < table {
            return Some(Self::a_table());
        }
        let table_end = if self.tokens.kind(table + 1) == Some(TokenKind::Dot) {
            table + 2
        } else {
            table
        };
        if last < table_end {
            return None;
        }
        let action = self.action_start(table_end, last);
        if action > last {
            return Some(Next::Only(if self.is_postgres() {
                POSTGRES_ALTER_TABLE
            } else {
                SQLITE_ALTER_TABLE
            }));
        }
        self.alter_table_action(action, last, typed)
    }

    /// Where the action the end is in starts, after the table's name ending
    /// at `table_end` or the comma after the action before. Past `last` when
    /// it isn't begun.
    fn action_start(&self, table_end: usize, last: usize) -> usize {
        (table_end + 1..=last)
            .rev()
            .find(|&index| {
                self.tokens.kind(index) == Some(TokenKind::Comma) && self.tokens.depth(index) == 0
            })
            .map_or(table_end + 1, |comma| comma + 1)
    }

    /// One action of an `ALTER TABLE`, from its first word at `action`.
    fn alter_table_action(&self, action: usize, last: usize, typed: &str) -> Option<Next> {
        let postgres = self.is_postgres();
        match self.upper(action)?.as_str() {
            "ADD" => self.add_action(action, last, typed),
            "DROP" => Some(self.drop_action(action, last)),
            "RENAME" => Some(self.rename_action(action, last)),
            "ALTER" if postgres => self.alter_column(action, last),
            "OWNER" if postgres && last == action => Some(Next::Only(&["TO"])),
            "SET" if postgres && last == action => {
                Some(Next::Only(&["SCHEMA", "LOGGED", "UNLOGGED", "TABLESPACE"]))
            }
            "SET" if postgres && self.tokens.is(last, "SCHEMA") => Some(Next::Schemas),
            "ENABLE" | "DISABLE" if postgres && last == action => {
                Some(Next::Only(&["ROW LEVEL SECURITY", "TRIGGER"]))
            }
            _ => Some(Next::Nothing),
        }
    }

    /// `ADD [COLUMN] [IF NOT EXISTS] …`: a column definition or a constraint.
    fn add_action(&self, action: usize, last: usize, typed: &str) -> Option<Next> {
        if last == action {
            return Some(if self.is_postgres() {
                Next::Only(&["COLUMN", "CONSTRAINT"])
            } else {
                Next::Only(&["COLUMN"])
            });
        }
        let mut start = action + 1;
        if self.tokens.is(start, "COLUMN") {
            start += 1;
        }
        if self.tokens.is(start, "IF") {
            if last == start {
                return Some(Next::Only(&["NOT EXISTS"]));
            }
            start += 3;
        }
        if start > last {
            return Some(Next::Nothing); // Naming the column.
        }
        self.table_item(start, last, typed)
    }

    /// `DROP [COLUMN] [IF EXISTS] name` or `DROP CONSTRAINT name`.
    fn drop_action(&self, action: usize, last: usize) -> Next {
        if last == action {
            return if self.is_postgres() {
                Next::Only(&["COLUMN", "CONSTRAINT"])
            } else {
                Next::Only(&["COLUMN"])
            };
        }
        if !self.tokens.is(action + 1, "COLUMN") {
            return Next::Nothing;
        }
        let mut name = action + 2;
        if self.tokens.is(name, "IF") {
            if last == name {
                return Next::Only(&["EXISTS"]);
            }
            name += 2;
        }
        if last < name {
            Next::TargetColumns { listed: Vec::new() }
        } else if last == name {
            self.only_in_postgres(DROP_BEHAVIOURS)
        } else {
            Next::Nothing
        }
    }

    /// `RENAME TO name`, `RENAME [COLUMN] old TO new`, `RENAME CONSTRAINT old TO new`.
    fn rename_action(&self, action: usize, last: usize) -> Next {
        if last == action {
            return if self.is_postgres() {
                Next::Only(&["TO", "COLUMN", "CONSTRAINT"])
            } else {
                Next::Only(&["TO", "COLUMN"])
            };
        }
        let renamed_at = if self.tokens.is_any(action + 1, &["COLUMN", "CONSTRAINT"]) {
            action + 2
        } else {
            action + 1
        };
        if self.tokens.is(last, "COLUMN") {
            Next::TargetColumns { listed: Vec::new() }
        } else if last == renamed_at && !self.tokens.is(last, "TO") {
            Next::Only(&["TO"])
        } else {
            Next::Nothing // A new name.
        }
    }

    /// Postgres's `ALTER [COLUMN] name …`.
    fn alter_column(&self, action: usize, last: usize) -> Option<Next> {
        if last == action {
            return Some(Next::Only(&["COLUMN"]));
        }
        let column = if self.tokens.is(action + 1, "COLUMN") {
            action + 2
        } else {
            action + 1
        };
        if column > last {
            return Some(Next::TargetColumns { listed: Vec::new() });
        }
        if last == column {
            return Some(Next::Only(ALTER_COLUMN));
        }
        let follows = |keyword| self.tokens.preceded_by(last, keyword);
        let next = match self.upper(last).as_deref() {
            Some("TYPE") => Next::Types,
            Some("SET") => Next::Only(&["DEFAULT", "NOT NULL", "DATA TYPE"]),
            Some("DROP") => Next::Only(&["DEFAULT", "NOT NULL", "IDENTITY"]),
            Some("DATA") => Next::Only(&["TYPE"]),
            Some("NOT") => Next::Only(&["NULL"]),
            Some("DEFAULT") if follows("SET") => Next::Expression,
            _ if follows("TYPE") => Next::Only(&["USING", "COLLATE"]),
            // `USING expression`: the context completes it.
            _ if (column..=last).any(|index| self.tokens.is(index, "USING")) => return None,
            _ => Next::Nothing,
        };
        Some(next)
    }
}
