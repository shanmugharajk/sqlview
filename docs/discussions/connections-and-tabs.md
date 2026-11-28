# Connections and tabs

*Date: 2026-11-28*

## Question

Through M3, a tab *was* a connection: opening a database made a tab with its own sidebar, editor and session, and hot exit reconnected every restored tab as it was shown. Is that the right model?

## Findings

- **Restoring tabs cost a connection each.** Launching meant connecting (and, for Postgres, possibly a Keychain prompt) just to show text the user typed yesterday. A production database could be connected without anyone asking.
- **It made startup heavier than it needed to be.** A restored tab drew a full database screen in the first frame, about 25 ms over the empty-window floor in the budget script against our 20 ms budget.
- **IDE-style tools separate the two.** Saved connections live in a tree; a query console is a file that names a data source, and connects when it's used.

## Decisions

- **The left sidebar lists the saved connections,** Postgres and SQLite, always. Clicking one connects it and expands it into its schema. Nothing connects on its own.
- **A tab is a SQL file** (Untitled-N for now; saved files come with workspaces). It's attached to a saved connection, never opens one by itself, and comes back after a restart instantly, as text.
- **Running a query in a tab whose connection isn't open:** SQLite opens silently (a local file, instant, no credentials). Postgres asks first, in an inline bar like the destructive-statement one: Connect, or ⌘↩ again to connect and run.
- **One session per tab,** opened on its first run, so a `BEGIN` or a long query in one tab never affects another. The schema tree is per connection, shared by its tabs.
- **Connections are saved as they're made:** a Postgres connection from the ⌘N form (its password stays in the Keychain) and every SQLite file opened. A context menu removes one.
- **The welcome screen shows only when there are no saved connections.**
- **Completion works before connecting,** from the schema cached on disk the last time the connection was open.

## Open questions

- A tab's connection can be changed from its toolbar; whether a tab may also have no connection at all (a scratch file) is left to the workspaces milestone.
