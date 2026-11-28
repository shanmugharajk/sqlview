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

/// The password on the first line that matches, as libpq reads it: lines
/// starting with `#` are comments, the first four fields end at a `:`, and
/// the password is the rest of the line. A Unix socket host matches `localhost`.
fn find_password(contents: &str, config: &PostgresConfig) -> Option<String> {
    let port = config.port.to_string();
    let host = if config.host.starts_with('/') {
        "localhost"
    } else {
        config.host.as_str()
    };
    contents
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(split_fields)
        .find(|fields| {
            matches(&fields[0], host)
                && matches(&fields[1], &port)
                && matches(&fields[2], &config.database)
                && matches(&fields[3], &config.user)
        })
        .map(|[.., password]| password)
}

fn matches(pattern: &str, value: &str) -> bool {
    pattern == "*" || pattern == value
}

/// Splits a line into host, port, database, user and password. `\:` and
/// `\\` stand for themselves; the password takes the rest of the line.
fn split_fields(line: &str) -> Option<[String; 5]> {
    let mut fields: [String; 5] = Default::default();
    let mut field = 0;
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => fields[field].extend(characters.next()),
            ':' if field < 4 => field += 1,
            other => fields[field].push(other),
        }
    }
    (field == 4).then_some(fields)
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
localhost:5432:*:carol:has:a:colon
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
        assert_eq!(
            find_password(FILE, &config("/tmp", 5432, "x", "carol")).as_deref(),
            Some("has:a:colon"),
            "a socket matches localhost, and the password is the rest of the line"
        );
    }
}
