//! Postgres passwords live in the macOS Keychain, never in sqlview's own files.

use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use sqlview_driver::PostgresConfig;

/// The Keychain service sqlview's passwords are filed under.
const SERVICE: &str = "sqlview";

/// The password saved for this connection, if any. Blocks while macOS asks the
/// user for permission, so call it from a session's worker thread.
pub fn password_for(config: &PostgresConfig) -> Option<String> {
    let bytes = get_generic_password(SERVICE, &account(config)).ok()?;
    String::from_utf8(bytes).ok()
}

pub fn save_password(config: &PostgresConfig, password: &str) -> Result<(), String> {
    set_generic_password(SERVICE, &account(config), password.as_bytes())
        .map_err(|error| format!("Couldn't save the password in the Keychain: {error}"))
}

pub fn forget_password(config: &PostgresConfig) {
    // Nothing saved is fine too.
    let _ = delete_generic_password(SERVICE, &account(config));
}

/// One Keychain entry per user, server and database.
fn account(config: &PostgresConfig) -> String {
    format!(
        "{}@{}:{}/{}",
        config.user, config.host, config.port, config.database
    )
}
