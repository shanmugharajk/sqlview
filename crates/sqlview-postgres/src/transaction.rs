//! Following whether a transaction is open.
//!
//! tokio-postgres doesn't expose the server's transaction status, so we
//! follow the statements that open and close transactions.

/// Whether a transaction is open after `statement` ran successfully.
pub fn transaction_state_after(statement: &str, was_in_transaction: bool) -> bool {
    let words: Vec<String> = statement
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_uppercase)
        .collect();
    // `COMMIT AND CHAIN` and `ROLLBACK AND CHAIN` start a new transaction at once.
    let chains = words.ends_with(&["AND".to_string(), "CHAIN".to_string()]);
    let mut words = words.into_iter();
    match (words.next().as_deref(), words.next().as_deref()) {
        (Some("COMMIT" | "END" | "ROLLBACK" | "ABORT"), _) if chains => true,
        (Some("BEGIN" | "START"), _) => true,
        (Some("COMMIT" | "END" | "ABORT"), _) => false,
        (Some("ROLLBACK"), Some("TO")) => was_in_transaction,
        (Some("ROLLBACK"), _) => false,
        (Some("PREPARE"), Some("TRANSACTION")) => false,
        _ => was_in_transaction,
    }
}

#[cfg(test)]
mod tests {
    use super::transaction_state_after;

    #[test]
    fn follows_statements_that_open_and_close_transactions() {
        assert!(transaction_state_after("BEGIN", false));
        assert!(transaction_state_after(
            "start transaction read only",
            false
        ));
        assert!(!transaction_state_after("COMMIT", true));
        assert!(!transaction_state_after("rollback", true));
        assert!(transaction_state_after("ROLLBACK TO SAVEPOINT a", true));
        assert!(transaction_state_after("SELECT 1", true));
        assert!(!transaction_state_after("SELECT 1", false));
        assert!(transaction_state_after("COMMIT AND CHAIN", true));
        assert!(transaction_state_after("rollback and chain", true));
    }
}
