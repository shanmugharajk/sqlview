# Completion code review

*Date: 2026-11-28*

## Question

In one night, completion grew from about 1,300 lines to several thousand, driven by three blind corpora. Passing a corpus says nothing about crashes, speed on big schemas or code quality. An independent reviewer (a separate model) read all of it, fuzzed it and timed it. What did it find, and what did we change?

## How it was checked

- **Fuzzing:** about 8.5 million calls over every corpus input, each mutated with multibyte characters, stray quotes, brackets and paragraph breaks, at every cursor position, in both dialects.
- **Timing:** release builds, on synthetic schemas up to 3,000 tables of 30 columns, long scripts and deep CTE chains.
- **Reading:** for wrong answers the corpus doesn't cover, and for structure.

## Findings and fixes

| Finding | Fix |
|---|---|
| **Four ways to crash**, on the UI thread: uppercasing text that changes length (`ı`, `ﬁ`) and reusing its offsets; slicing an unclosed quoted name or string; a cursor inside a multibyte character. | Offsets come only from ASCII uppercasing. One safe `unquote` and one `string_value` replace seven hand-rolled slices. The cursor steps back to a character boundary. A new test, `never_panics`, completes every corpus case with awkward text typed at the cursor. A wider fuzz (about 39 million calls) found nothing after the fixes. |
| **Stalls on big schemas.** Typing a column before `FROM` took 248 ms on 1,000 tables and 4.6 s on 3,000. | Filter by what's typed before building suggestions, and dedupe with a hash set: 0.38 ms. |
| **Exponential CTE chains.** A 5-deep chain of 39 columns took 2.5 s. | Each body's columns are read once per CTE, not once per column: 0.17 ms. |
| **A hub table referenced by thousands** made `JOIN |` take 60 ms on 3,000 tables. | The statement is normalised once per keystroke, not once per candidate, and sorting uses cached keys: 20 ms (4 ms on 1,000 tables). |
| **Text read as raw characters instead of tokens:** a `;` in a comment or a blank line in a string ended the statement; `E'…'` strings never counted as closed and `'it''` did; `s.` inside `sales.` made a subquery look correlated; the `BY` in `created_by` was taken for `GROUP BY`; only the first named window was found. | Each of these now reads tokens or whole words, with a regression case in the corpus. |
| **Script tables misread.** A short table name like `t` was found inside the words `create table`; commas inside defaults and comments split columns. | Read from tokens. |
| **`CHECK`s that forbid values were offered as allowed** (`NOT IN ('deleted', 'banned')`, `<>`, `LIKE`). | Only `IN (…)`, `= ANY (ARRAY[…])` and `= … OR = …` count. |
| **Keywords after a table read as its alias** (`DEFAULT VALUES`, `INDEXED BY`). | They never are. |

## Still open

- **Whole-document work per keystroke.** A 1 MB script still costs about 7.6 ms per keystroke. Caching the tables a script creates, and the analysed view definitions, belong to the optimization pass.
- **Hub-table joins** (4–58 ms on 1,000–3,000 tables) are unchanged by the refactor.

## The structural refactor

The engine had four parallel token readers, lexed a statement about a dozen times per keystroke, had six copies of "the word before the cursor", and ranked partly by parsing display labels. It now has one shared token list, built once per keystroke for the document and once for the statement; one place that reads `qualifier.`; and suggestions that carry what they name instead of having it parsed back out of their labels. Long functions were split into small named steps.

The corpus stayed at 992/995 through every commit, and `never_panics` passed. Only edge cases changed, such as a comment between `JOIN` and its table no longer hiding the `JOIN`. Measured in release builds:

| Case | Before | After |
|---|---|---|
| A keystroke, end to end (2,400-line script, 300 tables) | 0.65 ms | 0.40 ms |
| A 12,000-line script | 8.8 ms | 4.6 ms |
| A 5 MB script with a `CREATE TABLE` | 124 ms | 50 ms |
| `INSERT` with 5,000 rows | 7.2 ms | 3.1 ms |
| `WHERE` with 500 conditions | 957 µs | 324 µs |
