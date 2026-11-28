//! Reading a connection URL like `postgres://user:secret@host:5432/shop?sslmode=require`.

use std::str::FromStr;

use sqlview_driver::{DriverError, PostgresConfig, SslMode};
use tokio_postgres::config::Host;

/// A connection URL's settings, and the password it carried, if any.
///
/// Missing parts get `psql`'s defaults: the user is the macOS user name, the
/// database is named after the user, the host is localhost, the port 5432.
pub fn parse_url(url: &str) -> Result<(PostgresConfig, Option<String>), DriverError> {
    let url = url.trim();
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err(DriverError::new(
            "A connection URL starts with postgres:// or postgresql://",
        ));
    }
    // tokio-postgres doesn't know every sslmode, so we read that one ourselves.
    let (url, ssl_mode) = take_ssl_mode(url)?;
    let parsed = tokio_postgres::Config::from_str(&url)
        .map_err(|error| DriverError::new(format!("That URL doesn't look right: {error}")))?;

    let user = parsed
        .get_user()
        .map(str::to_string)
        .or_else(|| std::env::var("USER").ok())
        .unwrap_or_default();
    let database = parsed
        .get_dbname()
        .map(str::to_string)
        .unwrap_or_else(|| user.clone());
    let host = match parsed.get_hosts().first() {
        Some(Host::Tcp(host)) => host.clone(),
        Some(Host::Unix(path)) => path.display().to_string(),
        None => "localhost".to_string(),
    };
    let mut config = PostgresConfig::new(user, database);
    config.host = host;
    config.port = parsed.get_ports().first().copied().unwrap_or(5432);
    config.ssl_mode = ssl_mode;
    if let Some(timeout) = parsed.get_connect_timeout() {
        config.connect_timeout_seconds = timeout.as_secs().max(1);
    }
    let password = parsed
        .get_password()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    Ok((config, password))
}

/// The URL without its `sslmode` parameter, and that parameter's meaning.
fn take_ssl_mode(url: &str) -> Result<(String, SslMode), DriverError> {
    let Some((base, query)) = url.split_once('?') else {
        return Ok((url.to_string(), SslMode::default()));
    };
    let mut ssl_mode = SslMode::default();
    let mut kept = Vec::new();
    for parameter in query.split('&').filter(|parameter| !parameter.is_empty()) {
        match parameter.split_once('=') {
            Some(("sslmode", value)) => ssl_mode = parse_ssl_mode(value)?,
            _ => kept.push(parameter),
        }
    }
    let url = if kept.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", kept.join("&"))
    };
    Ok((url, ssl_mode))
}

fn parse_ssl_mode(value: &str) -> Result<SslMode, DriverError> {
    match value {
        "disable" => Ok(SslMode::Disable),
        // sqlview has no plain-first mode; `allow` gets TLS when offered.
        "allow" | "prefer" => Ok(SslMode::Prefer),
        "require" => Ok(SslMode::Require),
        "verify-ca" => Ok(SslMode::VerifyCa),
        "verify-full" => Ok(SslMode::VerifyFull),
        other => Err(DriverError::new(format!("Unknown sslmode \"{other}\""))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_part() {
        let (config, password) =
            parse_url("postgres://ada:s%40cret@db.example.com:6543/shop?sslmode=verify-full&connect_timeout=5")
                .unwrap();
        assert_eq!(config.user, "ada");
        assert_eq!(password.as_deref(), Some("s@cret"));
        assert_eq!(config.host, "db.example.com");
        assert_eq!(config.port, 6543);
        assert_eq!(config.database, "shop");
        assert_eq!(config.ssl_mode, SslMode::VerifyFull);
        assert_eq!(config.connect_timeout_seconds, 5);
    }

    #[test]
    fn fills_in_psql_defaults() {
        let (config, password) = parse_url("postgresql://ada@localhost").unwrap();
        assert_eq!(config.port, 5432);
        assert_eq!(config.database, "ada");
        assert_eq!(config.ssl_mode, SslMode::Prefer);
        assert_eq!(password, None);
    }

    #[test]
    fn rejects_what_isnt_a_postgres_url() {
        assert!(parse_url("mysql://root@localhost/db").is_err());
        assert!(parse_url("postgres://ada@localhost/db?sslmode=sometimes").is_err());
    }
}
