//! Passwords from `~/.pgpass`, the file `psql` and other tools read.
//!
//! See <https://www.postgresql.org/docs/current/libpq-pgpass.html>.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use sqlview_driver::PostgresConfig;

/// The password `.pgpass` holds for this connection, if any.
///
/// Like libpq, the file is ignored unless only its owner can read it, and
/// `PGPASSFILE` can point somewhere else.
pub fn password_from_pgpass(config: &PostgresConfig) -> Option<String> {
    let path = std::env::var_os("PGPASSFILE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".pgpass")))?;
    let metadata = std::fs::metadata(&path).ok()?;
    if metadata.permissions().mode() & 0o077 != 0 {
        return None;
    }
    let contents = std::fs::read_to_string(path).ok()?;
    find_password(&contents, config)
}

/// The password on the first line that matches, as libpq reads it.
fn find_password(contents: &str, config: &PostgresConfig) -> Option<String> {
    let port = config.port.to_string();
    contents
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .map(split_fields)
        .find(|fields| {
            fields.len() == 5
                && matches(&fields[0], &config.host)
                && matches(&fields[1], &port)
                && matches(&fields[2], &config.database)
                && matches(&fields[3], &config.user)
        })
        .map(|mut fields| fields.remove(4))
}

fn matches(pattern: &str, value: &str) -> bool {
    pattern == "*" || pattern == value
}

/// Splits a line on `:`, where `\:` and `\\` stand for themselves.
fn split_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => fields.last_mut().unwrap().extend(characters.next()),
            ':' => fields.push(String::new()),
            other => fields.last_mut().unwrap().push(other),
        }
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(host: &str, port: u16, database: &str, user: &str) -> PostgresConfig {
        PostgresConfig {
            host: host.into(),
            port,
            ..PostgresConfig::new(user, database)
        }
    }

    const FILE: &str = "\
# comment
db.example.com:5432:shop:ada:first\\:secret
*:*:*:ada:fallback
localhost:54329:*:*:local\\\\pw
";

    #[test]
    fn the_first_matching_line_wins() {
        assert_eq!(
            find_password(FILE, &config("db.example.com", 5432, "shop", "ada")).as_deref(),
            Some("first:secret")
        );
        assert_eq!(
            find_password(FILE, &config("other", 1, "x", "ada")).as_deref(),
            Some("fallback")
        );
        assert_eq!(
            find_password(FILE, &config("localhost", 54329, "shop", "bob")).as_deref(),
            Some("local\\pw")
        );
        assert_eq!(find_password(FILE, &config("other", 1, "x", "bob")), None);
    }
}
