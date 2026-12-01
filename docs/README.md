# sqlview's documentation

Start with the question you have.

| You want to | Read |
|---|---|
| Use sqlview | [Using sqlview](guide/using-sqlview.md) |
| Know what's been tested before trusting it | [How sqlview is verified](design/verification.md) |
| Understand how the code is put together | [Architecture](design/architecture.md) |
| Understand or change the suggestions | [How completion works](design/completion.md) |
| See what's built and what's next | [Milestones](roadmap/milestones.md) |
| Cut a release | [Releasing](design/releasing.md) |

## New to the code? Read in this order

1. **[Architecture](design/architecture.md).** The crates, what each one owns, and one thread to follow first: what happens when you run a query. About fifteen minutes.
2. **[How completion works](design/completion.md).** Only if you'll touch suggestions. It teaches the vocabulary first, then follows one keystroke from the editor to the menu.
3. **The module you're changing.** Every module opens with a `//!` comment saying what it holds and where to look next.
4. **[How sqlview is verified](design/verification.md).** What must pass before a change is committed, and how to run it.

You don't need the rest to make a change. It's there for when you ask "why is it like this?"

## The folders

| Folder | Holds | Read it when |
|---|---|---|
| [`guide/`](guide/) | How to use sqlview | You're using the app |
| [`design/`](design/) | How sqlview is built and how it should behave. Kept current. | You're changing the code |
| [`roadmap/`](roadmap/) | Milestones and their status | You want to know what's done |
| [`discussions/`](discussions/) | The decision log: a question, what we found, what we decided. Each is dated and left as written. | You want the reason behind a choice |
| [`experiments/`](experiments/) | Measurements behind our claims about speed, memory and size, each written as a short story: why, what we did, what we found | You doubt a number, or want to measure something the same way |
| [`discovery/`](discovery/) | Research into the platform and libraries we build on | You're working near the edges of GPUI |

`design/` describes sqlview as it is today. `discussions/` and `experiments/` record a point in time, so a detail in an old one may have changed since; the date is under each title.

## Words used throughout

| Word | Meaning |
|---|---|
| **Connection** | A saved database: a SQLite file or a Postgres server. Listed in the sidebar. |
| **Session** | One live conversation with a database. Each tab has its own, so its transaction is its own. |
| **Driver** | The code that speaks to one kind of database. The rest of the app talks to drivers through one shared interface and never names SQLite or Postgres. |
| **Dialect** | What differs between databases in the SQL text itself: quoting, keywords, how a script splits into statements. |
| **Schema** | A snapshot of a database's structure (tables, columns, keys, functions), read once on connecting and cached. |
| **Query tab, table tab** | A tab for writing SQL, and a tab showing one table's rows. Both show results in the same pane. |
| **Staged edit** | A change to a row that is shown but not yet written. Committing writes all staged edits together. |
| **Hot exit** | Quitting without losing unsaved query tabs: they are saved as you type and restored at launch. |
| **Workspace** | A folder of `.sql` files opened in the sidebar. |
| **Budget** | A limit on speed, memory or size that every change must stay within. [The list, and how each is measured.](design/architecture.md#budgets-and-how-theyre-measured) |
| **Corpus** | The collection of completion test cases: a piece of SQL, a cursor position, and what the menu must show. [More in the completion guide.](design/completion.md) |
