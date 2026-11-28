//! Connecting: the runtime, TLS, and the connection task.

use std::future::poll_fn;
use std::sync::mpsc;
use std::time::Duration;

use native_tls::{Certificate, TlsConnector};
use postgres_native_tls::MakeTlsConnector;
use sqlview_driver::{DriverError, PostgresConfig, SslMode};
use tokio_postgres::AsyncMessage;

use crate::PostgresSession;

/// Connects to the server `config` describes. Blocks until connected, failed,
/// or the connect timeout passed.
pub fn open(
    config: &PostgresConfig,
    password: Option<&str>,
) -> Result<PostgresSession, DriverError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            DriverError::new(format!("Couldn't start the Postgres runtime: {error}"))
        })?;
    let tls = tls_connector(config)?;
    let timeout = Duration::from_secs(config.connect_timeout_seconds);

    let (client, mut connection) = runtime.block_on(async {
        tokio::time::timeout(
            timeout,
            server_config(config, password).connect(tls.clone()),
        )
        .await
        .map_err(|_| DriverError::new(format!("Timed out connecting to {}.", config.host)))?
        .map_err(|error| DriverError::new(describe_connect_error(&error, config)))
    })?;

    // The connection does the actual I/O. It runs whenever the session blocks
    // on the runtime, and hands us any notices the server sends.
    let (notice_sender, notices) = mpsc::channel();
    runtime.spawn(async move {
        while let Some(message) = poll_fn(|cx| connection.poll_message(cx)).await {
            match message {
                Ok(AsyncMessage::Notice(notice)) => {
                    let _ =
                        notice_sender.send(format!("{}: {}", notice.severity(), notice.message()));
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });

    Ok(PostgresSession {
        runtime,
        client,
        tls,
        notices,
        in_transaction: false,
        cancels_in_flight: Default::default(),
    })
}

fn server_config(config: &PostgresConfig, password: Option<&str>) -> tokio_postgres::Config {
    let mut server = tokio_postgres::Config::new();
    server
        .host(&config.host)
        .port(config.port)
        .user(&config.user)
        .dbname(&config.database)
        .application_name("sqlview")
        .ssl_mode(match config.ssl_mode {
            SslMode::Disable => tokio_postgres::config::SslMode::Disable,
            SslMode::Prefer => tokio_postgres::config::SslMode::Prefer,
            SslMode::Require | SslMode::VerifyCa | SslMode::VerifyFull => {
                tokio_postgres::config::SslMode::Require
            }
        });
    if let Some(password) = password {
        server.password(password);
    }
    if config.read_only {
        server.options("-c default_transaction_read_only=on");
    }
    server
}

/// TLS through macOS's Security.framework, checking as much as `sslmode` asks.
///
/// As in libpq, `require` with a CA certificate given also checks the server's
/// certificate against that CA.
fn tls_connector(config: &PostgresConfig) -> Result<MakeTlsConnector, DriverError> {
    let mut builder = TlsConnector::builder();
    let has_ca = config.root_certificate.is_some();
    match config.ssl_mode {
        SslMode::Disable | SslMode::VerifyFull => {}
        SslMode::Require if has_ca => {
            builder.danger_accept_invalid_hostnames(true);
        }
        SslMode::Prefer | SslMode::Require => {
            builder
                .danger_accept_invalid_certs(true)
                .danger_accept_invalid_hostnames(true);
        }
        SslMode::VerifyCa => {
            builder.danger_accept_invalid_hostnames(true);
        }
    }
    if let Some(path) = &config.root_certificate {
        let pem = std::fs::read(path).map_err(|error| {
            DriverError::new(format!("Couldn't read {}: {error}", path.display()))
        })?;
        let certificate = Certificate::from_pem(&pem).map_err(|error| {
            DriverError::new(format!(
                "{} isn't a PEM certificate: {error}",
                path.display()
            ))
        })?;
        builder.add_root_certificate(certificate);
    }
    let connector = builder
        .build()
        .map_err(|error| DriverError::new(format!("Couldn't set up TLS: {error}")))?;
    Ok(MakeTlsConnector::new(connector))
}

/// A connect error in words a person can act on.
fn describe_connect_error(error: &tokio_postgres::Error, config: &PostgresConfig) -> String {
    if let Some(db_error) = error.as_db_error() {
        return db_error.message().to_string();
    }
    let detail = std::error::Error::source(error)
        .map(ToString::to_string)
        .unwrap_or_else(|| error.to_string());
    format!(
        "Couldn't connect to {}:{}: {detail}",
        config.host, config.port
    )
}
