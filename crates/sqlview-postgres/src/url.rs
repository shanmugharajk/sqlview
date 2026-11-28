//! Reading a connection URL like `postgres://user:secret@host:5432/shop?sslmode=require`.

use std::path::PathBuf;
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
    // tokio-postgres doesn't know every TLS setting, or reads them differently
    // from libpq, so we read those ourselves.
    let (url, settings) = take_settings(url)?;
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
    config.ssl_mode = settings.ssl_mode;
    config.root_certificate = settings.root_certificate.map(PathBuf::from);
    if let Some(seconds) = settings.connect_timeout_seconds {
        // As in libpq, 0 means wait as long as it takes.
        config.connect_timeout_seconds = seconds;
    }
    let password = parsed
        .get_password()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    Ok((config, password))
}

/// The URL parameters we read ourselves rather than through tokio-postgres.
#[derive(Default)]
struct Settings {
    ssl_mode: SslMode,
    root_certificate: Option<String>,
    connect_timeout_seconds: Option<u64>,
}

/// The URL without the parameters in [`Settings`], and their values.
fn take_settings(url: &str) -> Result<(String, Settings), DriverError> {
    let mut settings = Settings::default();
    let Some((base, query)) = url.split_once('?') else {
        return Ok((url.to_string(), settings));
    };
    let mut kept = Vec::new();
    for parameter in query.split('&').filter(|parameter| !parameter.is_empty()) {
        match parameter.split_once('=') {
            Some(("sslmode", value)) => settings.ssl_mode = parse_ssl_mode(value)?,
            Some(("sslrootcert", path)) => {
                settings.root_certificate = Some(path.replace("%2F", "/"));
            }
            Some(("connect_timeout", seconds)) => {
                let seconds = seconds.parse().map_err(|_| {
                    DriverError::new(format!(
                        "connect_timeout \"{seconds}\" isn't a number of seconds"
                    ))
                })?;
                settings.connect_timeout_seconds = Some(seconds);
            }
            _ => kept.push(parameter),
        }
    }
    let url = if kept.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", kept.join("&"))
    };
    Ok((url, settings))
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
    fn reads_a_ca_certificate_and_an_unlimited_timeout() {
        let (config, _) = parse_url(
            "postgres://ada@db/shop?sslmode=verify-ca&sslrootcert=/etc/ssl/rds.pem&connect_timeout=0",
        )
        .unwrap();
        assert_eq!(config.ssl_mode, SslMode::VerifyCa);
        assert_eq!(
            config.root_certificate,
            Some(PathBuf::from("/etc/ssl/rds.pem"))
        );
        assert_eq!(config.connect_timeout_seconds, 0);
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
