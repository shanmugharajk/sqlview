# Showing every Postgres type correctly

*Date: 2026-11-27*

Postgres has dozens of built-in types (money, intervals, ranges, network addresses, arrays, enums), and extensions add more. A database client that shows `numeric` as a float, mangles an interval, or hides a range behind "unsupported type" loses your trust fast. We wanted every type to show exactly as Postgres itself prints it, with no special code per type.

## The question

Postgres can send query results in two formats:

- **Binary:** compact, but the client needs a decoder for each type, and has to write its own text for each one. Most Rust drivers work this way, and you only get the types someone has written a decoder for.
- **Text:** every value arrives already written out by Postgres, exactly as `psql` would show it. No decoders needed, so every type works, including extension types sqlview has never heard of.

Text sounds right for a viewer, but the simple text protocol leaves out each column's type. We need the types to right-align numbers, show booleans as booleans, and later know how to edit a value.

## What we did

For every statement sqlview sends **two messages in the same network round trip**:

1. **Prepare** the statement. Postgres answers with each result column's exact type, and runs nothing.
2. **Run** it through the simple query protocol. Postgres answers with the rows, every value as text.

Since both go out together, this costs no extra waiting, even against a server on the other side of the world. If a statement can't be prepared but still runs (a few utility statements), its columns are simply shown as "other" type, still in Postgres's own text.

Then we built a table with one column of nearly every built-in type (`dev/postgres-sample.sql`, table `every_type`) and checked what arrives.

## What we found

All 35 columns came through intact:

| Type | Shown as |
|---|---|
| `bigint` | `9223372036854775807` (an integer: the largest one fits exactly) |
| `numeric` | `12345678901234567890.123456789` (every digit kept; never turned into a float) |
| `double precision` | `0.1` |
| `money` | `$1,234.56` |
| `bytea` | the bytes `de ad be ef` (decoded from Postgres's hex text) |
| `interval` | `1 year 2 mons 3 days 04:05:06` |
| `timestamptz` | `2026-11-27 13:45:00+00` |
| `int4range` | `[1,10)` |
| `integer[]` | `{1,2,3}` |
| an enum | `paid` |
| `inet`, `cidr`, `macaddr`, `point`, `xml`, `tsvector`, `bit(4)`, `uuid`, `json`, `jsonb` | exactly as `psql` prints them |
| `NULL` in any column | NULL, never the text "NULL" |

The test that checks this runs on every change: `cargo test -p sqlview-postgres` (with the dev Postgres running).

## What we learned

- **Let the database do the formatting.** Postgres already knows how to print its own types perfectly. Asking for text makes every type work on day one, and extension types we've never seen work too.
- **Types and values can come from different places.** Preparing a statement is a cheap way to learn its column types without running it twice.
- **Only interpret what you must.** We turn integers, floats, booleans and bytes into real values, because the grid aligns, formats and copies them. `numeric` and `money` stay text, because exact digits matter more than arithmetic in a viewer.

## Where we can still improve

- Booleans arrive as `t`/`f` and show as `true`/`false`. Some people prefer Postgres's own `t`/`f`; that could become a setting.
- Very large `bytea` values arrive as hex text, twice their real size, before we decode them. A per-value size limit would keep huge blobs from costing memory twice.
- Row editing (M7) needs to turn edited text back into values; with text in both directions that should be simple, and it's the next thing to prove.
