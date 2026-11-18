# Architecture

Mica is layered like SQLite — values, SQL front end, storage, engine, shell — but each layer is a
separate crate with a narrow interface, and every layer below the shell is free of I/O, `unsafe` code and
third-party dependencies.

```
                 mica-cli (shell)          mica-slt, mica-oracle (harnesses)
                        \                        /
                         mica-engine  (Connection / Statement)
                        /     |      \
                 mica-sql  mica-types  mica-storage ── Vfs ── MemoryVfs (in crate) / OsVfs (mica-vfs-os)
```

## mica-types — values and their semantics

`Value`/`ValueRef` (NULL, INTEGER, REAL, TEXT, BLOB), affinities, collations (BINARY, NOCASE, RTRIM), and
everything SQLite defines about them: text↔number conversions in each of SQLite's contexts (affinity,
CAST, arithmetic, comparison), operators with SQLite's overflow and NULL rules, comparison with
affinity selection (datatype3 §4.2), LIKE/GLOB, the scalar functions, the aggregates (with Kahan–Babuška
summation for `sum`/`total`/`avg`), and `printf` with SQLite's own floating-point formatting (16
significant digits, `%!.15g` for REAL→TEXT). Each rule cites the line of `sqlite3.c` it reproduces.

## mica-sql — lexer, parser, schema SQL

A hand-written recursive-descent parser for SQLite's grammar, producing an AST with source spans
(`parse_one` returns the statement and the bytes it consumed, which is how the shell and the API walk a
multi-statement string). Parsing never consults a catalog. Keywords are looked up by binary search in
sorted tables, and lookahead tests borrow tokens instead of copying them. `schema_sql` reproduces how SQLite normalizes
the `CREATE` text it stores in `sqlite_schema`, so files written by Mica carry the same schema text.

## mica-storage — pages, journal, B-trees

- **`Vfs`** — files and directories as a trait (`MemoryVfs` in the crate, `OsVfs` in `mica-vfs-os`).
  The storage and engine crates never touch `std::fs`, so they build for `wasm32-unknown-unknown`.
- **`TxnPager`** — the database file as numbered pages with transactions and nested savepoints. Clean
  pages have a bounded cache; dirty pages and savepoint images stay in memory until the transaction
  ends. Commit is SQLite's DELETE-journal protocol with FULL-sync ordering: original pages (and their
  sector neighbours) go to `<db>-journal` with checksums, the journal is synced, its header is
  published and synced, the directory is synced, the database pages are written and synced, and the
  journal is deleted. Opening a database plays back a hot journal first — the same recovery SQLite
  performs, so either engine can recover the other's interrupted transaction, with SQLite's rules for
  which journal is hot (`hasHotJournal`: an empty journal or one whose first byte is zero is left alone,
  a journal next to an empty database is discarded), how far a damaged journal is read
  (`readJournalHdr`/`pager_playback`), how the file length is restored (`pager_truncate`) and what a
  super-journal of a multi-database transaction means (`pager_playback`, `pager_delsuper`, with
  `unixAccess`'s rule that a 0-byte file does not exist); the page that holds the lock bytes at 1 GiB
  is never used. The engine reaches the file through a thin wrapper that rounds a
  partial last page up, as SQLite does, with the page size page 1 records — re-read whenever page 1 is
  written, so a journal that restores another page size is counted correctly. The file header marks
  the database as WAL-capable (bytes 18/19 = 2), which SQLite accepts after replaying a rollback
  journal.
- **`PagedBtree`** — SQLite table and index B-trees in the on-disk format: cells, overflow chains,
  freelist, the header fields of page 1. Inserts and deletes descend once and split, redistribute or
  merge only the pages on the path; leaf edits update the cell area in place (free blocks,
  fragmentation, defragmentation as in `insertCell`/`dropCell`). Every page image read from a file is
  validated with SQLite's own rules (`btreeInitPage`, `btreeComputeFreeSpace`, `checkTreePage`: cell and
  freeblock bounds and overlaps, freeblock order, uncovered bytes equal to the header's fragment count),
  so corrupt files give `SQLITE_CORRUPT` and valid ones are never rejected. Cursors are values that hold a logical
  bookmark (the rowid, or the full index key) plus a cached physical path; a generation token, renewed by
  every pager mutation and transaction boundary, tells a cursor whether its cached path is still valid —
  if not, it re-seeks from its bookmark. Reading a row is therefore O(1) amortized while nothing changes,
  and correct after any change.
- **Contracts** — the `Pager` and `Btree` traits are frozen; `contract/` holds executable suites (and
  `mutants.rs`, deliberately broken implementations the suites must reject) that both the reference
  models in `model/` and the real implementations pass.

## mica-engine — catalog, binder, executor

- **Catalog** — like SQLite's `sqlite3ReadSchema`, the schema is read from `sqlite_schema` by the first
  statement that needs it (constant queries and connection-local pragmas never touch the file, so a
  damaged file reports `SQLITE_NOTADB`/`SQLITE_CORRUPT` there, with SQLite's messages), parsed with
  `mica-sql` and kept in memory. DDL updates both and bumps the schema cookie as SQLite does; the
  in-memory catalog is reloaded only after DDL or a rollback of the whole transaction (SQLite reloads
  when the cookie changes, which DML never does — or after `PRAGMA schema_version = N`, which writes the
  cookie as SQLite does), and prepared statements are re-validated against schema changes. The catalog is
  loaded as `sqlite3InitCallback` loads it: a row's kind comes from its SQL, `sqlite3CheckObjectName`'s
  checks apply, and a row that does not match its SQL, cannot be prepared or has an invalid root page
  is `malformed database schema`. The parser has a schema mode that validates syntax Mica cannot
  execute; objects using it (`WITHOUT ROWID`/`STRICT` tables, generated columns, virtual tables and
  their shadow tables, views or triggers with unsupported syntax) are kept as opaque entries: they are listed, a statement that uses one fails at prepare with the object's name and the
  reason, and writes that would leave one stale are refused. `AUTOINCREMENT` follows
  `sqlite3AutoincrementBegin`/`End`: `sqlite_sequence` is read before the statement runs and written
  after it succeeds. A connection has two databases: `main` and a private `temp` database (its own
  in-memory pager and B-tree, created on first use with the main database's page size), with SQLite's
  name resolution (temp first unless qualified); when the temp schema is reloaded, an unqualified TEMP
  trigger binds to the table that existed when SQLite's re-parse reaches it (rowid order), as SQLite
  does. Until a database has its first page, `PRAGMA page_size` re-creates its pager with the new size. DDL writes
  `sqlite_schema` rows exactly as SQLite does — including the `sqlite_autoindex_<table>_<n>` indexes
  behind PRIMARY KEY and UNIQUE constraints — and is rolled back with the transaction.
- **Binder** — names, collations (`sqlite3ExprCollSeq`, and `multiSelectCollSeq` for compound
  columns), affinities (including `sqlite3SubqueryColumnTypes` for subquery and view columns), aggregate
  placement, SQLite's limits (2,000 columns, terms and result columns), foreign-key clause checks, and
  the many prepare-time errors SQLite reports (with its exact messages). A subquery is described once per
  statement and reused, so preparing nested subqueries is linear in the nesting depth.
- **Executor** — a pull-based tree of operators. FROM clauses run as nested loops scheduled by a
  deterministic baseline planner: a table with a constant condition first, then the table most
  connected to the tables already bound; each WHERE/ON conjunct is evaluated at the outermost loop
  where all its tables are bound; LEFT JOINs keep SQLite's null-extension semantics. Rowid and index
  lookups replace scans where they are equivalent. Joins never materialize a cross product; sorting,
  grouping, DISTINCT and compound operators buffer only their own inputs. Uncorrelated `IN`, scalar
  and `EXISTS` subqueries are evaluated once per execution and cached, as SQLite's `OP_Once` does
  (trigger programs get fresh caches; an `IN` over a usable index stays live during writes, as in
  SQLite). HAVING terms that SQLite's `havingToWhere` moves are filtered before grouping, and a join uses
  an index only when the comparison's collation matches the index column's. A statement executes completely on its first
  `step` and hands out the buffered rows. A single-table SELECT or subquery without grouping or
  `DISTINCT` reads its table through a storage cursor and filters, projects and aggregates while it reads
  (a subquery on the same table opens its own cursor); joins and grouping still read each table they
  scan into memory once per statement — the main remaining difference from SQLite's cursor-at-a-time
  VDBE (docs/ROADMAP.md, package 7). UPDATE and DELETE find their rows through the same rowid and index
  probes as SELECT. `PRAGMA integrity_check` is SQLite's: the storage layer's structural walk
  (`sqlite3BtreeIntegrityCheck`) and the engine's logical pass (records, `NOT NULL`/`CHECK`, each index
  entry against its table row, as `sqlite3Pragma` generates it).
- **DML** — INSERT (VALUES, SELECT, DEFAULT VALUES), UPDATE and DELETE with SQLite's two-pass rowid
  order, constraint checks in SQLite's order, the five conflict-resolution modes, index maintenance
  (including partial and expression indexes), REINDEX, and triggers (BEFORE/AFTER/INSTEAD OF, WHEN,
  UPDATE OF, `RAISE`, recursion with `PRAGMA recursive_triggers`, including the DELETE triggers of
  `REPLACE`) with SQLite's counter and conflict semantics. As in `sqlite3Insert`, an INSERT's source
  rows are produced one at a time between the inserts (so `last_insert_rowid()` in the source sees the
  previous row) unless the target has triggers or the source reads the target, which materializes the
  source first.
- **Transactions** — autocommit, BEGIN/COMMIT/ROLLBACK, and a statement savepoint around every
  statement so that a failing statement undoes exactly what SQLite would undo.

## mica-cli — the shell

`mica [OPTIONS] [FILENAME [SQL...]]` follows `shell.c`. Piped input runs statement by statement (the
same splitting rules, including `CREATE TRIGGER … END;`) with list and quote output modes, the common
dot-commands and the same error lines (`Parse error near line N: …`, `Runtime error near line N: …
(code)`), so its output can be compared line by line with SQLite's. On a terminal (or with
`-interactive`) it prints a banner and `mica> ` / ` ...> ` prompts and reports errors without line
numbers; SQL arguments replace standard input and end at the first error with its result code; `-cmd`
errors end the shell only with `-bail`, as in `shell.c`.

## Harnesses

- `mica-slt` — a sqllogictest runner with the upstream runner's verify-mode semantics; `mica-oracle`
  links SQLite 3.45.1 (the only crate with `unsafe`) and runs the same runner on it (`o2-slt`), which
  is how the runner itself is validated, and compares random expressions (`o2-valuediff`).
- `scripts/difftest.py` — SQL scripts through both shells, in memory and on files, plus SQLite's
  `integrity_check` of Mica's files and cross-reading of each engine's files.
- `scripts/slt.sh` — the corpus, one process per file, with time and memory limits.
- `scripts/verify.sh` — formatting, clippy, tests, the no-`unsafe`/no-dependency rules for engine
  crates, and the wasm32 build.
