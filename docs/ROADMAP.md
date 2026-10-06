# Roadmap

Mica's definition of done is a set of frozen gates (A: SQL semantics, B: storage and durability,
C: performance, D: engineering quality, E: demos), each judged by an external oracle — the pinned
sqllogictest corpus (O1) or SQLite 3.45.1 (O2). The core milestone implements the SQL engine, the
storage layer with the rollback journal, and the shell. This file lists what is done and what remains,
in the order it will be done. Every package is accepted only by oracle comparison; existing tests,
scripts and holdout cases are never edited to make a change pass.

| # | Package | Gates | Status | Remaining scope | Accepted when |
|---|---|---|---|---|---|
| 1 | Corpus conformance | A1 | **done** — 622/622 files, 5,939,879 records, no crash or timeout | keep it clean | `scripts/slt.sh` clean on all 622 files |
| 2 | Robustness | D7 | in progress — smoke runs: 1,500 batches of mutated SQL and 2,050 damaged database files, no panic; an independent review (79,800 damaged files, 11,358 writes on mutated files, 939,043 SQL inputs) found no panic, hang or memory exhaustion, and none of its 14 findings reproduces any more (schema loading as `sqlite3InitCallback` does it, SQLite's record length limit, header version/format/encoding checks, an evaluator linear in IN-list and CASE size, the shell's non-UTF-8 input, SQLite's logical `integrity_check`); three only in part: statements with non-UTF-8 bytes are refused (also when the bytes are inside a comment) where SQLite runs them, and large values use about four times their size in memory | SQL byte-string and database-file mutation campaigns, process-isolated | no panic and no timeout over 10 seeds × (100k SQL inputs + 10k files) |
| 3 | SQL surface (frozen scope) | §5 In | mostly done — triggers (also recursive), TEMP schema, REINDEX, `IN ()`, `PRAGMA index_xinfo`/`table_xinfo`, `AUTOINCREMENT`, foreign-key declarations checked as SQLite checks them, writable `user_version`/`schema_version`/`page_size`/`recursive_triggers`, `integrity_check`/`quick_check` arguments, SQLite's column limits; three independent differential reviews (SQL, API/PRAGMA/TEMP, robustness) triaged and fixed | `PRAGMA optimizer`, `EXPLAIN QUERY PLAN` | the corpus's trigger/view/reindex records (done), conflict-resolution matrix with triggers |
| 4 | Durability | B1–B5 | started — DELETE journal with FULL sync, hot-journal recovery both ways, page images checked by O2 after every operation, SQLite-compatible file locks (SQLite and Mica refuse a database the other has open); an independent review re-ran 80,363 crash points (process kill, torn writes, three power-loss models, crashes during recovery) on the fixed tree with no defect | SQLite's lock levels (SHARED for readers, RESERVED/PENDING/EXCLUSIVE only while writing) and a busy timeout — Mica holds the writer's lock for a connection's lifetime; crash-point harness in the repository (the independent review's harness is not part of the repository); the TRUNCATE, PERSIST, MEMORY and OFF journal modes (today a request to change the mode returns the unchanged mode, which is SQLite's answer when it cannot change it); WAL (frames, checksums, salts, checkpoints, recovery, reading SQLite's `-wal`); schema formats 1–4; independent format checker; OS syscall trace check | Mica's and SQLite's recoveries of every crash image agree with the model; WAL golden vectors |
| 5 | Optimizer | A6, A7, E1 | baseline only — deterministic join scheduler, rowid/index lookups, cached uncorrelated subqueries | index access paths (prefix equality + range, IN multi-seek, OR, covering), join ordering, sort elimination, `EXPLAIN QUERY PLAN` | on/off equivalence over the corpus; each `select5` query ≤ 100 ms |
| 6 | Generated differential testing | A2–A5 | started — 4,000,000 random constant expressions against O2 | statement-history and expression generators through the engine, with oracle-side admission and triage; harness mutation probes; semantic matrices | 1,000,000 statements and 1,000,000 expressions without a mismatch; every probe detected |
| 7 | Performance | C1, C2 | storage targets met; corpus ≈ 4× SQLite's time; the catalog is no longer reloaded after DML and keywords are found by binary search (100k-`INSERT` transaction 3.3 s → 0.7–1.4 s, SQLite 0.11–0.19 s); deleting a row finds each of its index entries by the whole key and rowid, as SQLite's `OP_IdxDelete` does, instead of walking every entry with the same key (100,000 rows, about 1,000 rows per key value, five indexes: `UPDATE` 40–63 s → 9–11 s, deleting every other row 19.0 s → 2.6 s; SQLite 0.03–0.07 s and 0.43 s) | cursor-driven scans and row-at-a-time results (memory ∝ table size today, see below), planner (package 5) for the 1000-row `index/*` files (10–13×), executor hot paths (per-row LIKE/GLOB pattern compilation), an `UPDATE` still computes the key of every index for each row (SQLite skips indexes whose columns it does not change; entries that stay identical are no longer rewritten — `UPDATE t SET f = f + 1` over 100k rows with five other indexes 9.3 s → 2.6 s, SQLite 0.05 s), SQLite's `balance_quick` for appends (files written by ordered appends are ≈1.9× larger than SQLite's, though valid), skipping commits that change no byte, frozen benchmarks W1–W5 | within 5× of SQLite on the corpus and on workloads W1–W5 |
| 8 | Demos | E1–E3 | shell: batch, interactive prompt, SQL arguments, the common options and dot-commands | more dot-commands and `.dump` golden outputs, `.open`, WASM playground, page visualizer checked against `dbstat` | golden outputs; browser demos with no console error |
| 9 | Documentation | D6 | README, ARCHITECTURE, this file | testing, compatibility (proven scope only), failure model, Korean README | — |

Also implemented: `date time datetime julianday unixepoch strftime timediff`, SQLite 3.45.1 modifiers
(including `'localtime'`, `'utc'`, `'subsec'` and `'auto'`), and
`CURRENT_DATE`, `CURRENT_TIME`, `CURRENT_TIMESTAMP` (also column `DEFAULT`s). Time comes through the
`Vfs` clock/local-time hooks, supplied by callbacks or the OS clock and Linux `TZ` rules (see the
[README](../README.md#what-works)). Existing INSERT/UPDATE and CHECK/index evaluation differences remain,
including evaluating `DEFAULT`s for supplied columns; compound ORDER BY expression matching
and constant ORDER BY with LIMIT also differ from SQLite (see the [date/time
cases](../tests/pending/datetime_eval_paths.sql) and [expression identity
cases](../tests/pending/expression_identity.sql)).

Order: 2 next (it protects everything after it); the crash harness before WAL, so that WAL is developed
against it; the optimizer after the corpus is clean (it is); performance, demos and documentation last.

## Known limitations of the current engine

- Memory: a single-table `SELECT` or subquery without `GROUP BY`/`DISTINCT` reads its table through a
  cursor, filtering and aggregating while it reads (`SELECT count(*)` over a 1,000,000-row, 43 MB file:
  14 MB peak, 0.30 s; SQLite 11 MB, 0.02 s). Joins, grouping and `DISTINCT` still read each table into
  memory once per statement (lookups by rowid or index read only the matching rows), and a statement
  runs to completion on its first `step` and buffers its result rows (a 10-million-row result takes
  1.5 GB). Row-at-a-time results through the API remain the first item of package 7. A bulk `UPDATE`
  keeps an in-memory copy of each page it changes, once per page, for statement rollback (1,000,000
  rows: 204 MB, 10 s; SQLite: 19 MB, 0.25 s).
- Triggers nest at most 64 programs deep (a guard for the Rust stack: the executor runs trigger
  programs recursively, about 2.3 KB of stack per level), where SQLite allows 1000; a chain of more than
  64 different triggers is refused when the statement is prepared, where SQLite fails only at run time
  after 1000 levels. Running trigger programs on an explicit frame stack would lift both.
- SQLite's parser rejects deeply nested statements with "parser stack overflow" (for example 94
  parentheses, or 15–19 nested subqueries depending on the construct); Mica's limit is per nesting level
  (98 parentheses, 49 subqueries), so it accepts some statements SQLite rejects. Preparing nested
  subqueries is linear in the depth.
- The shell prints the "error here" context line under every parse error at the start of the statement;
  SQLite prints it only for errors that carry a token position, and points at that token (the engine's
  errors carry no source offset yet).
- `PRAGMA foreign_keys = ON` is refused rather than silently ignored, since constraints are not enforced.
- I/O errors (an independent run injected 22,740 EIO/ENOSPC failures into commits and hot-journal
  recovery: the file was always exactly the state before or after the transaction, with no panic or
  hang) differ from SQLite in two ways: after an error during `COMMIT` or recovery the connection
  must be closed and reopened (SQLite rolls back or retries on the next statement); a failing directory
  sync fails the `COMMIT` (SQLite ignores it), so Mica rolls back a transaction SQLite commits, or
  reports an error for one that is already durable. Result codes and messages are SQLite's.
- `PRAGMA integrity_check` runs SQLite's structural and logical checks (records, `NOT NULL`/`CHECK`,
  every index entry against its table) and accepts pointer-map pages, `WITHOUT ROWID` roots and UTF-16
  keys; on 800 damaged files from the robustness review it prints exactly SQLite's report for 726. When an
  index entry points at a row the table does not have (a damaged index or table b-tree), a query
  through that index returns no row where SQLite reports corruption (`sqlite3VdbeFinishMoveto`).
- Hot-journal recovery follows SQLite's rules, with three differences that need a wider VFS interface
  (raw byte file names, read-only opening, the physical file size): a super-journal that is a directory
  or cannot be read stops recovery before playback (SQLite plays back, then fails), a super-journal whose
  name is not UTF-8 is treated as absent even when such a file exists, and after a crash that changed
  the page size a file shorter than its last page by less than a page is extended (SQLite keeps the
  length; the database content is the same). The first case leaves the database unusable until the
  journal is removed by hand, where SQLite rolls back and reports one I/O error.
- Query planning gaps measured by the independent performance review (each with a reproduction):
  range, `BETWEEN` and `LIKE`-prefix predicates do not use indexes (only one rowid bound is used); joins
  on unindexed columns run as nested loops where SQLite builds an automatic index; every
  `CREATE`/`DROP` re-reads the whole schema and name lookups are linear in the schema size; scans decode
  whole records, overflow pages included. These belong to packages 5 and 7.
- Text is UTF-8 throughout the engine API: a file name that is not UTF-8 cannot be opened, and a value
  of several hundred megabytes is copied a few times on its way into a record (a 300 MB value peaks at
  about 1.16 GB, SQLite at 0.31 GB). Writes to auto-vacuum databases are refused rather than performed.
- File locks: a connection holds SQLite's writer lock (PENDING, RESERVED and all SHARED bytes) from
  open to close, so other connections — SQLite's or Mica's, readers included — get `database is
  locked` until it closes, and Mica fails at once instead of waiting (no busy timeout). Outside Linux,
  Android and Apple platforms the lock is the standard library's, which SQLite does not see (see the
  README).

## Beyond the frozen scope

Not part of the gates above; each currently gives a clear error. In the order of their value for real
applications: `SAVEPOINT`/`RELEASE`/`ROLLBACK TO` statements (the pager already has nested savepoints),
`ALTER TABLE` (`RENAME`, `ADD COLUMN`, `DROP COLUMN`), CTEs (`WITH`, `WITH RECURSIVE`), UPSERT and
`RETURNING`, window functions, `RIGHT`/`FULL JOIN`, JSON functions, `ATTACH`, generated columns,
`STRICT` and `WITHOUT ROWID` tables, foreign-key enforcement, `VACUUM`, `ANALYZE`. Databases written by
SQLite that use these features already open: the unsupported objects stay in the catalog as opaque
entries, and everything else works.
