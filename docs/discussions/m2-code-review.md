# M2 code review

*Date: 2026-11-28*

## Question

M2 (Postgres) was finished. An independent reviewer read the Postgres driver, the session worker and the connection form. What did it find, and what did we change?

## Findings and fixes

| Finding | Fix |
|---|---|
| The prepare was polled once and then left alone, so a large prepare reply could stall the connection for good. | The prepare is driven alongside every read of the query's messages until it finishes. |
| Statements without a result set never closed their server-side prepared statement, so a long script left thousands behind. | Statements that can't return rows skip the prepare, and every prepare that starts runs to completion. A test checks that nothing is left on the server. |
| A cancel could arrive after its statement finished and interrupt the next one. | When we stop a result ourselves, we wait for the cancel to be delivered. A cancel from the UI is counted, and the next statement waits for it. |
| A drop discovered while reloading the schema hid a lost transaction, and the next statement ran on a new connection. | The lost transaction is remembered, and the next run reports the rollback instead of running. The check uses the transaction state at the moment of the drop. A cancel during a reconnect now counts. |
| The password was saved to the Keychain before the connection was proven, with no way to opt out. | It's saved only after connecting, behind a "Remember the password in the Keychain" checkbox. Unticking it forgets a saved one; a password given on the command line leaves the Keychain alone. |
| A pasted URL left its password readable in the URL field, kept an old password for a new host, and reset the TLS choice. | The password is moved out of the visible URL. The password field always follows the URL. TLS changes only when the URL names a mode. |
| Hitting the result size limit inside a transaction cancelled the query, which aborts the transaction. | Inside a transaction, the rest of the rows are read and dropped instead. |
| Large results with a custom-type column stayed untyped every time. | The type lookup always finishes, so it's cached for the next query. |
| Test proved something different from Connect: it skipped the Keychain and `.pgpass`, and its green result outlived edits. | Both find the password the same way, and the result clears when any field changes. |
| ⌘N threw away the open database. | Cancel returns to it. |
| TLS and URL details differed from libpq: `sslrootcert`, `require` with a CA, `connect_timeout=0`, `COMMIT AND CHAIN`, `.pgpass` passwords containing `:`, sockets matching `localhost`. | All follow libpq now, with tests. |
| The schema loader could panic on an unexpected reply. | It returns an error. |

## Decisions

- **Prepared statements are verified on the server,** not trusted. tokio-postgres keeps its own type-lookup statements on purpose, and the test allows exactly those.
- **"Require" means encrypted but not verified,** as in libpq. The form says so in a tooltip on each TLS choice.

## Open questions

- Server notices (`RAISE NOTICE`) are collected but not shown yet. They belong in the results area, and come with the design pass.
- Passwords live in ordinary strings for the session's lifetime. Zeroizing them is a candidate for the security pass before release.
