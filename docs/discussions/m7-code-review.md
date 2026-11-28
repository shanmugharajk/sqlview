# M7 code review

*Date: 2026-11-28*

## Question

M7 lets people edit a table in its grid and commit the changes. That's the first code in sqlview that writes users' data, so an independent reviewer went looking, on real SQLite files and a real Postgres server, for any way it could change rows nobody meant to change, or claim success when it hadn't. What did it find, and what did we change?

## Findings and fixes

| Finding | Fix |
|---|---|
| **Every value was written as quoted text.** In a SQLite column with no declared type, `1` and `'1'` are different values: deleting the integer row deleted the text row with the same digits, and reported success. Edits turned numbers into text, and their guards never matched. | Values keep their type: integers, numbers, booleans and bytes are written as such (`x'…'`, `decode('…', 'hex')`), text as text. Typing `5` over an integer stays an integer. A test runs the exact case above. |
| **Binary and JSON cells couldn't be committed:** bytes became hex text, and Postgres has no `=` for `json`, `xml` or the geometric types. | Bytes are written as bytes; binary cells aren't edited in the grid. Types without equality are compared as text. Tested against Postgres. |
| **A backslash could break out of a Postgres string** when the server has `standard_conforming_strings` off. | Text with a backslash is written as `E'…'`, which reads the same either way. Tested with the setting off. |
| **"Set to NULL" took the row from the menu and the column from the selection**, so it could null a different cell. | It acts on the cell that was right-clicked. A staged NULL is tinted like any edit. |
| **Opening a cell's editor staged a change by itself:** NULL became `''`, a new row's DEFAULT became `''`, and multi-line text was flattened to one line. | Only text that differs from what the field opened with is staged. Values with line breaks or tabs aren't edited in the grid yet, and say so. |
| **A new row could land on an existing row** if added while a large table was still loading. | Editing starts only once the rows have all arrived, and never during a commit. |
| **Staged edits were dropped silently** by running a query, opening another table or closing the tab. | Each of those waits until the edits are committed or discarded, and says so. |
| **No lock timeout inside the user's transaction**, so a locked row hung the commit there. A failing setup step left a transaction open; a failed `COMMIT` claimed "nothing was changed". | The timeout is set in the savepoint too, and the user's own put back afterwards (tested). A failed setup rolls back. A failed `COMMIT` says the outcome is unknown and to reload. |
| **Tables in the default schema were unqualified**, so a temporary table or the search path could catch the change. | Edits always name the schema. |
| **A read-only connection showed an editable grid**; a column named `rowid` was taken for SQLite's rowid. | Read-only connections show read-only grids and say why. The rowid is selected by whichever of its three names (`rowid`, `_rowid_`, `oid`) the table doesn't use. |
| **⌘S might not commit after ↩**, with focus left nowhere. | ↩ returns focus to the grid. |

## Decisions

- **Deletes match the key only**, as the architecture says. A row someone else changed is still deleted. Guarding deletes on every shown value would catch that, at the cost of failing on any column whose text form doesn't round-trip; it's noted for later.
- **Editing stays on the table data view.** Editing arbitrary query results needs to know which table each column came from.

## Open questions

- A commit can't be cancelled while it waits; the lock timeout bounds that wait at 5 seconds.
- Multi-line values, and `NULL` versus empty text in a new row's cell, want a proper cell editor: a multi-line field, and a way back to DEFAULT.
