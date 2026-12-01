//! Every SQLite function completion offers is one the bundled SQLite has,
//! taking as many arguments as completion shows.

use rusqlite::Connection;
use sqlview_sql::Dialect;
use sqlview_sql::complete::built_in_functions;

/// Written as SQL syntax, not called as a function, so not in SQLite's list.
const SYNTAX: &[&str] = &["cast"];

#[test]
fn every_built_in_function_exists_with_its_arguments() {
    let known = function_list();

    for (name, arguments) in built_in_functions(Dialect::Sqlite) {
        if SYNTAX.contains(&name) {
            continue;
        }
        let counts: Vec<i64> = known
            .iter()
            .filter(|(known_name, _)| known_name == name)
            .map(|(_, count)| *count)
            .collect();
        assert!(!counts.is_empty(), "SQLite has no `{name}`");

        // A negative count takes any number of arguments.
        let takes_any = counts.iter().any(|count| *count < 0);
        let shown = Arity::of(arguments);
        if shown.any_more {
            assert!(takes_any, "`{name}` doesn't take any number of arguments");
            continue;
        }
        for count in shown.least..=shown.most {
            assert!(
                takes_any || counts.contains(&count),
                "`{name}` doesn't take {count} arguments: SQLite says {counts:?}"
            );
        }
    }
}

/// Every function SQLite has, with how many arguments each form takes.
fn function_list() -> Vec<(String, i64)> {
    let connection = Connection::open_in_memory().expect("an in-memory database opens");
    let mut statement = connection
        .prepare("SELECT name, narg FROM pragma_function_list")
        .expect("the function list is there");
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("the function list reads")
        .collect::<Result<_, _>>()
        .expect("every row reads")
}

/// How many arguments a shown argument list takes: `value [, offset]` takes
/// one or two, `value, …` one or more.
struct Arity {
    least: i64,
    most: i64,
    any_more: bool,
}

impl Arity {
    fn of(arguments: &str) -> Arity {
        let mut arity = Arity {
            least: 0,
            most: 0,
            any_more: false,
        };
        let mut optional_depth = 0;
        let mut starts_an_argument = true;
        for c in arguments.chars() {
            match c {
                '[' => optional_depth += 1,
                ']' => optional_depth -= 1,
                ',' => starts_an_argument = true,
                '…' => arity.any_more = true,
                c if c.is_whitespace() => {}
                _ if starts_an_argument => {
                    starts_an_argument = false;
                    arity.most += 1;
                    if optional_depth == 0 {
                        arity.least += 1;
                    }
                }
                _ => {}
            }
        }
        arity
    }
}
