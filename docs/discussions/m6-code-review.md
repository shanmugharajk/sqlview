# M6 code review

*Date: 2026-11-28*

## Question

M6 made tabs savable as `.sql` files and added a workspace folder. An independent reviewer read it and probed the writer and the folder scan on real files (symlinks, read-only files, a large folder). What could lose someone's file, and what did we change?

## Findings and fixes

| Finding | Fix |
|---|---|
| **⌘S overwrote a file changed by another program** (`git checkout`, another editor), and after a restart a clean tab came back with the old text, marked as unsaved. | Each tab remembers a fingerprint of what it last read from or wrote to its file, saved with the tab. A save first re-reads the file and refuses if it changed, saying so in the status line ("Save As to keep both"). After a restart, a clean tab takes the file's current text; one with unsaved changes keeps them. |
| **Saving replaced the file instead of writing it:** a symlink became a plain file (its target kept the old text), permissions reset to the default, and a read-only file was overwritten. | Saves write through symlinks to the real file, give the new file the old one's permissions, and refuse a read-only file. |
| **Two tabs could hold the same file**, because paths were compared as typed. | Paths are made canonical everywhere, and saving onto a file another tab has open is refused. |
| **Failures were invisible**, printed only to the terminal. | They show in the tab's status line. |
| **Typing during a save cleared the dot** anyway; two quick saves could finish out of order. | The dot is recomputed against what was written, and a tab saves one file at a time. |
| **Restoring read and hashed every tab's file before the first frame.** | Nothing is read on the startup path: the files are checked in the background after the window shows. Opening a file reads it off the UI thread too. |
| **The folder scan was bounded by files found, not folders visited**: a home folder walked `~/Library`. Every save rescanned; `.SQL` was ignored; a cut-short list didn't say so. | It stops after 2,000 folders as well as 1,000 files, and says when the list was cut short. Only a save that adds a file rescans, and a late scan is ignored. `.SQL` counts. |

## Decisions

- **The fingerprint is FNV-1a**, written out in a few lines, not Rust's `DefaultHasher`, whose output isn't promised to stay the same across Rust versions. It's saved with the tab, so it must.

## Open questions

- **Hard links** to a saved file still keep the old text: a save writes a new file and renames it into place, which is what keeps a crash from leaving half a file. Writing in place would trade that safety away; editors differ on this, and we keep the rename.
- Files added or removed outside sqlview appear in the workspace after a save or a restart, not live. Watching the folder is for later.
