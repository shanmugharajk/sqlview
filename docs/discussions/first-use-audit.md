# First-use audit

*Date: 2026-12-01*

## Question

Every milestone was done and reviewed, yet a first few minutes of real use raised questions the reviews hadn't: how do I delete the history, where do I add a second connection, why is there an Untitled tab before I've picked anything. What does sqlview feel like to someone who didn't build it, and what has to change before a public beta?

## How it was done

The real app was driven offscreen ([how sqlview is verified](../design/verification.md)) through the things a person does in their first hour: open a database, look around, run a query, edit a row, open a second database, quit and come back. Every screen was looked at, and every point where the next step wasn't obvious was written down. Completion got its own pass: about 1,300 cursor positions in long, nested, real-shaped SQL in both dialects, read by hand.

## Findings

**The model fought the user.**

- A tab was welded to its connection, and clicking a connection made an Untitled tab whether or not one was wanted. Nothing let a tab move to another database.
- A table's rows opened *inside the current query tab*, replacing that query's results. Browsing two tables meant losing one.
- Opening a table read all of it, up to the 256 MB result cap. On a large table that is seconds and memory spent to show a screenful.
- Once one connection was saved, nothing on screen offered to add another: the two ways in lived only on the first-launch screen and behind ⌘O and ⌘N.
- With no tab open, the window said "pick a connection on the left" and nothing else.

**Things a person looks for and didn't find.**

- Removing a query from the history, or clearing it.
- Disconnecting; refreshing a schema; changing a saved Postgres connection (a wrong password meant filling in the whole form again).
- An Edit menu. The menu bar held Quit and File.
- Running a whole script; ending an open transaction without typing `COMMIT`.
- Sorting or filtering a table.
- A value too long for its cell, or with line breaks: the grid cut it short and refused to edit it.
- Two databases named `shop.db` looked identical everywhere.

**Things that would not scale.**

- The sidebar built an element for every table, function and index of every open connection on each redraw, and listed several schemas as one flat run of headings.
- The sidebar had a fixed width; the tab strip ran off the window with enough tabs.
- A message with no tab to show it in went to standard error, where nobody reads it.

**Completion** held up well on aliases, CTE chains, correlated subqueries, joins from keys and allowed values. It was weak around the edges of the grammar: definitions (`ALTER TABLE` on Postgres, column definitions, constraints), `MERGE`, `COPY`, what follows a finished predicate or a window frame, statements behind `WITH` or `EXPLAIN`, and two statements separated by a blank line and no semicolon, which were read as one.

## Decisions

- **Two kinds of tab.** A *query tab* is a SQL file on a connection, as before. A *table tab* shows one table: a page of 1,000 rows at a time, a filter written as a `WHERE` condition, a click on a column to order by it, and the grid's editing. Clicking a table opens its tab, or shows the one already open. Editing lives only there; a query's results are never editable.
- **Both kinds share one results pane**, which owns the session, the run and the grid. The query tab is an editor over it; the table tab is a toolbar over it. This replaced a query tab that did everything.
- **A table's query is ours, so it may carry `LIMIT`.** The user's SQL is still never rewritten. Pages are ordered by the key, so they don't shuffle between requests.
- **Clicking a connection connects it and shows its schema; it makes no tab.** A tab comes from ⌘T, the + on the connection's row, its menu, or the home screen.
- **A tab's connection is a menu.** The pill in the toolbar lists the saved connections; picking one moves the tab, closes its session, and switches highlighting and completion to the new dialect.
- **The home screen** shows whenever no tab is open: the two ways to add a database, and the saved connections to pick up from. The same screen is the first-launch screen.
- **An empty Untitled tab isn't kept across a restart**, nor is a table tab: one is noise, the other is a click away.
- **The row panel, not a modal.** Space (or the grid's menu) shows a row as a form beside the grid, a field per column, each as tall as its value. In a table tab its fields stage edits with the grid's own, so both ways of editing commit together and the rows stay in view. A modal would have covered the data being edited and added a second save step. Double-clicking a value with line breaks opens the panel instead of refusing.
- **The sidebar is a list of rows worked out as plain data, drawn a screenful at a time.** A database with several schemas gets a row per schema; with more than four, only the default one starts open. Its edge drags, and ⌘B hides it.
- **Same-named connections say where they are**: the folder for a SQLite file, the user and port for Postgres.
- **Window-level messages are notices over the window.**
- **Completion:** a statement's verb is found once, behind `WITH` and `EXPLAIN`, and shared by everything that asks; a blank line ends a statement only where the next word can't continue it; definitions got a grammar of their own. A key's partner leads in `a.x = |` whenever a key is declared, not only when the column is named `…_id`. `LIMIT |` and `OFFSET |` offer nothing: no column belongs there.

## What changed, measured

- The completion corpus went from 995 cases (992 passing) to 1,344 (1,340 passing), the new ones from this audit's probing. A keystroke on the 2,400-line script is unchanged within noise.
- The offscreen run covers 33 screens per theme, up from 29, and asserts the new flows: a row-panel edit reaching the database, a filter, a second connection.

## Follow-up, the same day

The open questions this audit first left were closed rather than carried:

- **A table pages by key.** While rows are in the key's order, the next page is `WHERE key > the last key shown`, answered from the key's index however deep. In another order, or with no key, it falls back to `OFFSET`.
- **The row count is asked for, not assumed.** A first page that isn't full is the whole table and says so ("1–61 of 61"). Otherwise a Count button asks the database, beside the grid; the next page cancels a count still running rather than wait behind it.
- **A query's results sort by a click**, in the grid, off the UI thread: the grid holds all of them. A table's tab still asks the database, since it holds one page. One setting in the grid says which of the two is in force, so edits (named by row position) never meet a reordered grid.
- **A connection can be given a name** (Rename… in its menu); an empty name goes back to the database's own.
- **"Already selected" in completion** now means selected by the query the cursor is in (each side of a `UNION` separately), and after `alias.` only what was selected bare or from that alias. That closed the recorded gap without changing the two pinned recursive-CTE cases.

## The engine, rebuilt where hindsight said so

The completion engine had grown rule by rule through three rounds of review. Read end to end afterwards, three things made it harder to follow than its behaviour warranted, and all three were changed:

- **Every rule reads the statement through its tokens.** About fifteen rules had searched the raw text, where a keyword inside a string or a comment could fool them.
- **One model of where the cursor is** (`Place`), read by both the grammar and the scope, which used to work it out separately and disagree at the edges. What the menu is made of is then decided once, as data (`Want`), and the generators hold no position logic.
- **One sort key**, built from named reasons tagged as suggestions are gathered, in place of five layers of ordering. Why one suggestion beats another is answerable from one place, and the probe prints it.

The corpus was the contract throughout: every existing case still holds, and a check of about 20,000 cursor positions against the previous build found the final stage changed no menu. [How completion works](../design/completion.md) is the guide to the result.

## Open questions

- An export writes a result in the order it arrived, not the order a click sorted it into.
- Paging by key needs the key's order; a table sorted by another column still pages with `OFFSET`.
