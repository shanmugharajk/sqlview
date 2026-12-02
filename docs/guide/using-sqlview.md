# Using sqlview

Everything you can do in sqlview, in the order you're likely to need it. Each section stands on its own, so jump to the one you want.

- [Open a database](#open-a-database)
- [The sidebar](#the-sidebar)
- [Write and run queries](#write-and-run-queries)
- [Suggestions as you type](#suggestions-as-you-type)
- [Browse a table](#browse-a-table)
- [Edit rows](#edit-rows)
- [Tabs, files and folders](#tabs-files-and-folders)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [What sqlview keeps on your Mac](#what-sqlview-keeps-on-your-mac)

## Open a database

| To open | Do this |
|---|---|
| A SQLite file | **File › Open…** (⌘O), or drag the file onto the window |
| A Postgres database | **File › New Postgres Connection…** (⌘N), fill in the form, **Connect** |

Every database you open is saved as a **connection**. Saved connections are listed on the home screen and in the sidebar, so next time one click reopens it.

Two things worth knowing about Postgres connections:

- **Passwords go in the macOS Keychain**, never in a file. Tick *Remember the password in the Keychain*, or leave the password empty to use the Keychain or `~/.pgpass`.
- **Read-only** is a tick box on the form. A read-only connection can't change anything by accident.

A saved connection connects only when you click it or run a query on it. Opening sqlview never connects to anything by itself.

## The sidebar

The sidebar lists your connections. Click one to connect and see what's inside: tables, views, functions, indexes, triggers and sequences, grouped by schema when a database has more than one.

| You want to | Do this |
|---|---|
| See a table's rows | Click the table |
| See an object's definition | Click a view, function, index or trigger |
| Find something by name | Type in **Filter** at the top |
| Start a query on a connection | Hover the connection and click **New query** |
| Add a connection | Click **+** |
| Rename, edit, disconnect or remove a connection | Right-click it |
| Hide or show the sidebar | **View › Toggle Sidebar** (⌘B) |

A note under a connection says when it is not connected, connecting, or why connecting failed.

## Write and run queries

A query tab is an editor on top and results below.

| You want to | Do this |
|---|---|
| Run the statement the cursor is in | ⌘↩ |
| Run everything in the tab | ⇧⌘↩ |
| Stop a running query | ⌘. |
| Tidy the SQL's layout | ⇧⌥F |
| Find a query you ran before | ⌘Y opens the history; click an entry to put it back in the editor |
| Run this tab on another database | Click the connection's name in the tab's toolbar and pick one |

**You don't need to select a statement to run it.** With several statements in a tab, ⌘↩ runs the one the cursor is in.

**Statements that destroy data ask first.** A `DELETE` or `UPDATE` with no `WHERE`, a `DROP`, a `TRUNCATE`: sqlview shows what it's about to run and waits for **Run anyway**.

**Transactions stay open until you close them.** After `BEGIN`, the toolbar shows **Commit** and **Rollback** until you use one. Each tab has its own session, so one tab's open transaction never affects another's.

**Results:** click a column header to sort the rows shown. Press Space on a row to see it as a form, which is the easy way to read long values. **Export CSV** and **Export JSON** write the whole result to a file.

**History** keeps every query you run, per connection. In the history, the × on an entry forgets that query, and **Clear** forgets them all.

## Suggestions as you type

sqlview suggests what can come next: tables after `FROM`, a table's columns after its alias and a dot, keywords where the grammar expects them. The arrow keys move through the menu, Return or Tab accepts the highlighted suggestion, and Escape closes it. With no menu open, Tab indents as usual.

The suggestions come from the database's structure, which sqlview reads once when you connect and remembers. So they cover every table, not just the ones you've opened, and they work before a reopened tab has connected.

### What the menu can write for you

| You've typed | sqlview offers | Why it helps |
|---|---|---|
| `FROM orders o JOIN ` | `customers c ON c.id = o.customer_id` | The whole join, from the key between the tables |
| `… JOIN customers c ON ` | `c.id = o.customer_id` | The condition alone |
| `… ON c.id = o.customer_id AND ` | `c.tenant_id = o.tenant_id` | A further condition, on a column both tables have |
| `WHERE o.status = ` | `'paid'`, `'pending'`, `'shipped'` | The only values the column allows |
| `WHERE o.customer_id = ` | `c.id` | The other end of the key |
| `SELECT * FROM orders`, cursor after the `*`, then **Control-Space** | `id, customer_id, status, total` | The star written out as its columns |
| `date_tr` | `date_trunc()` with `(unit, timestamp [, time_zone])` beside it | The arguments, without leaving the editor |

### Reading the note beside a suggestion

| Note | Meaning |
|---|---|
| A type, like `integer` or `text` | A column, and its type |
| `FK` | A join along a foreign key the database declares |
| `by name` | A join sqlview worked out from a column's name, because the database declares no key there. `customer_id` is taken to point at the table `customers`. Check it before relying on it. |
| `same name` | A condition on a column both tables have, such as `tenant_id`. It usually belongs beside the real join, not in place of it, so it is never offered as a whole join. |
| `(unit, timestamp [, time_zone])` | A function's arguments; brackets mark optional ones |

The order is always the same: `FK` first, then `by name`, then `same name`. The further down, the more it is a guess.

### It learns what you use

Among suggestions that fit equally well, the names you actually run queries with come first. If you query `orders` every day and `orders_archive` never, typing `ord` puts `orders` on top.

- It learns only from queries that **ran without an error**, on that connection.
- What it learns stays on your Mac, as part of the history.
- **Clearing the history clears what was learned from it.**
- Lists that follow a table's own order, such as the columns of an `INSERT`, keep that order whatever you use most.

### Opening the menu yourself

The menu opens as you type a name, after a dot, and after words like `FROM` and `JOIN`. To open it anywhere else, press **Control-Space** or **Option-Escape**, or choose **Edit › Show Suggestions**. (Option-Escape is there because some Macs use Control-Space to switch keyboards.)

Writing out a `*` is only ever offered this way, and only once the query names its tables, since that is where the columns come from. Typing a star never opens the menu, so pressing Return after `SELECT *` can't insert a column list you didn't ask for.

## Browse a table

Clicking a table in the sidebar opens it in a tab of its own.

| You want to | Do this |
|---|---|
| See only some rows | Type a condition in the filter, such as `status = 'paid' and total > 100`, and press Return |
| Sort | Click a column header |
| Move through the table | The previous and next buttons |
| Know how many rows there are | **Count** |
| Read the rows again | ⌘R |
| See one row as a form | Select it and press Space |

**A table of any size opens quickly**, because sqlview reads it a page of 1,000 rows at a time. For the same reason the total is counted only when you ask: counting a very large table can take a while.

The filter is the part of a query that follows `WHERE`, written in the database's own SQL.

## Edit rows

You edit rows in a table's tab. Nothing is written to the database until you commit.

1. **Change something.**
   - Double-click a cell to edit it in place. Return keeps the change, Escape drops it.
   - Or press Space on a row and edit it as a form. Use this for long or multi-line values.
   - **Add row** adds a new one. Right-click a row for **Delete Row** or **Set to NULL**.
2. **Look at what's staged.** Changed cells are tinted, and new and deleted rows are marked.
3. **Commit** (⌘S). sqlview shows the SQL it will run, then runs all of it or none of it. **Discard** throws the staged changes away.

How a commit keeps your data safe:

- **All or nothing.** Every change runs in one transaction. If one fails, none are kept.
- **It notices someone else's change.** If a row changed in the database after you read it, the commit stops and names the row, without overwriting their change.
- **A table needs a key to be edited.** Without a primary key (or SQLite's `rowid`), sqlview can't tell one row from another, so the table is read-only and says why.

## Tabs, files and folders

- **Query tabs come back.** Quit with unsaved queries and they are there, text and cursor, the next time you open sqlview. Nothing reconnects until you run something.
- **Save a query as a file** with ⌘S. It is a plain `.sql` file you can open in any editor or keep in git.
- **Open a folder** (⇧⌘O) to see its `.sql` files in the sidebar and open them with a click.
- **Reopen a tab you closed** with ⇧⌘T.

## Keyboard shortcuts

| Where | Shortcut | Does |
|---|---|---|
| Anywhere | ⌘O | Open a SQLite file |
| | ⌘N | New Postgres connection |
| | ⌘T | New query tab |
| | ⌘W | Close tab |
| | ⇧⌘T | Reopen closed tab |
| | ⌃Tab or ⇧⌘] | Next tab |
| | ⌃⇧Tab or ⇧⌘[ | Previous tab |
| | ⌘B | Hide or show the sidebar |
| | ⇧⌘O | Open a folder |
| Query tab | ⌘↩ | Run the statement under the cursor |
| | ⇧⌘↩ | Run the whole tab |
| | ⌘. | Stop |
| | ⇧⌥F | Format |
| | ⌘Y | History |
| | ⌃Space or ⌥Escape | Show suggestions |
| | ↩ or Tab | Accept the highlighted suggestion |
| | ⌘S | Save as a `.sql` file |
| | ⇧⌘S | Save as… |
| Results and tables | Space | Show the selected row as a form |
| | ⌘C | Copy the selection |
| Table tab | ⌘R | Read the rows again |
| | ⌘S | Commit staged changes |
| | Escape | Leave a cell without keeping the change |

## What sqlview keeps on your Mac

Everything sqlview remembers is in `~/Library/Application Support/sqlview/`, and nothing is sent anywhere.

| Kept | Where | How to remove it |
|---|---|---|
| Saved connections (never passwords) | That folder | Right-click a connection › Remove |
| Passwords | The macOS Keychain | Keychain Access |
| Open query tabs | That folder | Close the tab |
| Query history, and the names learned from it | That folder | **Clear** in the history |
| Each database's structure, for suggestions | That folder | Refreshed whenever you connect |

sqlview is early software. What has been tested, and what hasn't, is listed in [How sqlview is verified](../design/verification.md). Keep backups of databases you edit with it.
