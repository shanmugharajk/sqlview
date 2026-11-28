# M4 code review

*Date: 2026-11-28*

## Question

M4 changed the model: saved connections in a sidebar, tabs that are files and connect only when run, schemas cached on disk, and a schema browser with functions, indexes, triggers, sequences and definitions. An independent reviewer read it and probed both drivers against real databases (3,000 tables, partitions, identity columns). What did it find, and what did we change?

## Findings and fixes

| Finding | Fix |
|---|---|
| **Removing a connection could lose SQL.** It closed every tab on it into the ⌘⇧T list, which keeps 20; more tabs than that were gone, and none survived a quit. | A connection with tabs open can't be removed: its menu says "Close its tabs to remove it". Closed tabs keep the connection as saved, not the live one, so a closed tab never keeps a removed connection connected. Removing a Postgres connection forgets its saved password. |
| **The saved list could be wiped:** any read error looked like "no connections", and every launch wrote the list back; a removal just before quitting could come back. | A list that exists but can't be read is never written over that session. The list is written only when it changes, and synchronously on quit. |
| **Re-entering a saved connection ignored its new options** (read-only, TLS mode, timeout), and ⌘⇧T could cancel a pending "remember the password". | What the user enters (⌘N, ⌘O, a URL) reconfigures the connection: new options, a newly typed password, and a reconnect if anything changed. Restoring and reopening tabs never touch an existing connection. |
| **A failed connect was labelled "Couldn't read the tables"**, and running in a tab while its connection was opening asked to connect anyway. | A schema error counts only on an open connection. A connection that's opening is the user's say-so already. |
| **Every `BEGIN`, `SAVEPOINT` and `RELEASE` reloaded the whole schema**; with 3,000 tables that's up to 460 ms and a 2.8 MB cache rewrite. | Only DDL, or SQL that ends a transaction (which may undo DDL), reloads it. |
| **Memory:** the cached schema stayed in memory beside the live one, and every saved connection's cache was read at launch. | The live schema replaces the cached one. Only connections with tabs read their cache at launch. |
| **The sidebar copied every definition on every render** (each keystroke in the filter, each connection change). | Groups count their members; rows are built only for open groups. A table's definition is worked out when its menu opens. |
| **Postgres catalog details:** a schema holding only sequences was missing; each partition repeated its parent's indexes and triggers; primary-key and `UNIQUE` indexes showed as `CREATE UNIQUE INDEX`; identity columns' sequences were listed. | All fixed in the query, with tests against a real server. |
| **A double click on a tab's close button** could close by a stale position and panic. | A position past the end is ignored. |

## Decisions

- **A connection is removed only when it has no tabs.** That's simpler and safer than closing them for the user.
- **Function definitions are loaded with the schema**, in the same round trip. Fetching them on click instead is the next step if a database with thousands of large functions makes the load slow.

## Open questions

- **Tab-local objects aren't in the tree or completion.** A temporary table, or an `ATTACH`ed SQLite database, exists only in the session that made it, and the tree reads the connection's own session. Completion still learns tables the script itself creates. Loading the schema on the tab's session after its DDL, and merging what only that session sees, would cover the rest.
- The sidebar isn't virtualised. Groups are closed by default, which keeps it light, but a schema with tens of thousands of tables would want a virtual list.
