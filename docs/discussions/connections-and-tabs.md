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

## Workspaces

*Added 2026-11-28, with M6.*

- **A workspace is a folder of `.sql` files**, plain files that work with git and any editor. Opening one lists its files in the sidebar; opening a file gives it a tab on the connection showing.
- **Connections stay global**, not per workspace: they're already saved and listed in the sidebar, and a second list per folder would mean choosing which one a tab's connection lives in. The architecture's earlier plan of a settings file per workspace is dropped.
- **A tab saved to a file still keeps its unsaved changes in the store**, so quitting never loses them, and the file changes only on ⌘S.

## Table tabs, and tabs that move

*Added 2026-12-01, after the [first-use audit](first-use-audit.md).*

- **Clicking a connection no longer makes a tab.** It connects and shows the schema. A query tab is asked for: ⌘T, the + on the connection's row, or the home screen.
- **A table opens in a tab of its own**, paged, filtered and sorted there, and edited there. It isn't kept across restarts.
- **A query tab's connection can be changed** from the pill in its toolbar. Its session closes and its results clear; its SQL stays.
- **With no tab open the home screen shows**, listing the saved connections.

## Open questions

- A `.sql` file can't be opened before a connection exists: every tab runs on one.
