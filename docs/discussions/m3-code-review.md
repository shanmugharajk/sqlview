# M3 code review

*Date: 2026-11-28*

## Question

M3 (tabs that never lose work) was finished: the store, Untitled-N tabs, hot exit, query history, the destructive-statement confirmation, the transaction badge and export. An independent reviewer read it, probed the store with racing writers, and ran the danger check on awkward SQL. What did it find, and what did we change?

## Findings and fixes

| Finding | Fix |
|---|---|
| **Closing the window skipped the save on quit.** The window's view was released before the app quit, so the last half second of typing, the cursor and the active tab were lost. | The view saves when it's released, as well as on quit. A test closes the window right after typing and checks the text is on disk; it fails without the fix. |
| **Two saves could tear a file, and a torn manifest deleted every tab's text.** The timed save (on a background thread) and the quit save shared temporary file names, and a stale save finishing last could undo a newer one. An unreadable manifest then looked like "no tabs", and the next save deleted every text file. | Every write has a temporary file of its own. Saves are numbered snapshots, written one at a time, and one older than a snapshot already written is dropped. After an unreadable manifest no text is deleted that session, and new tabs never take the id of a text file left on disk. |
| **A cancelled or failed save marked edits as saved.** | Each tab remembers a fingerprint of the text last written, set only once a write lands. Anything else is written again by the next save. |
| **Work thrown away within a session:** ⌘N twice dropped the database Cancel goes back to; opening another database replaced the tab and its text; ⌘W had no undo. | The form keeps the database it returns to. A tab already on a database keeps it: the new one opens in a tab of its own. ⌘⇧T brings back the tabs closed this session, text and all. |
| **Destructive SQL that ran unconfirmed:** a `DELETE` inside a CTE, `EXPLAIN ANALYZE DELETE` (which runs it), and quoted names like `"where"` read as keywords. | Rewritten around where a statement can start: the start, after `;`, inside parentheses, after a CTE's body, or after `EXPLAIN ANALYZE`. Keywords match only unquoted words. |
| **Harmless SQL flagged, and the wrong names given:** `DROP NOT NULL`, `DROP DEFAULT`, `ADD COLUMN "drop"`; `public.orders` reported as "public", `DROP INDEX CONCURRENTLY` as "CONCURRENTLY", only the first of `DROP TABLE a, b`. | `ALTER … DROP` counts only for columns. Names are read whole, qualified and quoted as written, and every name in a list is reported. |
| **A double-tap of ⌘↩ confirmed** without the warning being read, and a warning outlived the run it was for. | ⌘↩ confirms only after the warning has shown for 600 ms; Run confirms at once. Any other run clears the warning. |
| **Export:** repeated column names (`a.id, b.id`) collapsed into one JSON key; `01`, `-.5` and `1.` passed as JSON numbers; a failed export left a `.partial` file. | Keys get suffixes (`id`, `id_2`). Numbers follow JSON's grammar exactly, or are written as strings. A failed export removes its partial file. |
| **Restoring from another folder failed:** `sqlview shop.db` saved a relative path. | SQLite paths are saved in full. |
| **Passwords in the history:** `ALTER ROLE … PASSWORD '…'` was recorded in plain text. | SQL that sets a password is never recorded. |
| **The restored path was never measured.** The budget script only started from an empty store. | It now also measures startup restoring a tab, alternated with the others. |

## Decisions

- **⌘W closes at once and ⌘⇧T undoes it,** as browsers do, rather than asking first. Closed tabs are kept for the session, not across restarts.
- **Not detected as destructive:** statements inside `DO $$ … $$` blocks and function bodies, and `MERGE … THEN DELETE`. Reading inside them needs a real parser; they're rare in a SQL client's editor and are documented in the code.
- **The history database opens on a background thread at launch,** not after the first frame. It's off the UI thread either way, and that way it's testable.

## Open questions

- **Startup when restoring a tab is over budget:** about 25 ms over the empty AppKit window in the budget script, against 4–6 ms from an empty store. Building the view costs 0.2 ms; the rest is GPUI drawing a full database screen (editor, sidebar, grid, the code font) instead of the light welcome screen. Run in pairs on a quiet machine, the difference is about 4 ms, so part of it is contention when many launches run back to back. Options: draw the window first and the restored tab on the next frame, preload the code font earlier, or set a separate budget for a restored window.
