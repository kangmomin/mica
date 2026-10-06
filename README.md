# Mica

**Mica is a SQLite-compatible SQL database engine written from scratch in safe Rust.** It reads and writes
real SQLite 3 database files, reproduces SQLite 3.45.1's SQL semantics, and is checked against SQLite
itself rather than against its own opinion: every behaviour claim below is backed by a differential test
against the reference build (O2) or the sqllogictest corpus (O1).

The engine crates depend on `std` only, contain no `unsafe` code (`#![forbid(unsafe_code)]`), and build
for `wasm32-unknown-unknown` — all I/O goes through a `Vfs` trait.

> Status: **core milestone** (2026-10-05). The SQL engine, the storage engine (rollback journal) and the
> shell work, and Mica passes **the entire sqllogictest corpus: 622 files, 5,939,879 records, 0 failures**.
> It opens databases written by SQLite even when they contain objects it does not support yet: those
> objects give a clear error, everything else works. WAL mode, crash-point testing, streaming scans, the
> cost-based optimizer, CTEs and window functions, and the WASM playground are planned — see
> [docs/ROADMAP.md](docs/ROADMAP.md).

## Quick start

```bash
cargo build --release -p mica-cli
target/release/mica app.db                    # interactive shell on a terminal (".help" lists the commands)
target/release/mica app.db < script.sql       # batch: no prompts, errors as "Parse error near line N: ..."
target/release/mica app.db "SELECT count(*) FROM t"   # SQL arguments instead of standard input
```
Without a file name (or with `:memory:`) the database is a transient in-memory one.

> **One engine at a time.** While a Mica connection has a database open it holds the lock SQLite
> takes to write it (the PENDING, RESERVED and SHARED bytes), so a SQLite process gets `database is
> locked`, and Mica gets the same error when it opens a database a SQLite process has locked —
> before it looks at a journal that may belong to that process. Unlike SQLite, Mica holds the lock
> for the connection's whole lifetime instead of per transaction, so readers exclude each other too,
> and it never waits for a lock: a Mica connection opened second fails at once. The locks are open
> file description locks on Linux (3.15 or later) and Android and SQLite's own POSIX record locks on
> Apple platforms; elsewhere Mica falls back to the standard library's file lock, which SQLite does
> not see, so there the two engines must take turns. As with SQLite, a database must not be opened
> under another name (a hard link or a bind mount), nor by SQLite and Mica in the same process.

```bash
$ target/release/mica app.db <<'SQL'
CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT UNIQUE, score REAL);
INSERT INTO t(name, score) VALUES ('ada', 9.5), ('bob', 7);
SELECT name, score FROM t ORDER BY score DESC;
SQL
ada|9.5
bob|7.0
$ sqlite3 app.db 'PRAGMA integrity_check'
ok
```

The file is an ordinary SQLite database, and Mica opens files that SQLite wrote. The shell behaves like
the `sqlite3` shell: piped input runs statement by statement with the same output and error lines as
`sqlite3 -batch` (the context line under a parse error is simplified); on a terminal it shows a
`mica> ` prompt and reports errors without line numbers; SQL arguments after the file name run in turn
and stop at the first error with its result code as exit status. Options: `-bail`, `-batch`, `-cmd`,
`-[no]header`, `-interactive`, `-list`, `-nullvalue`, `-quote`, `-version`; dot-commands: `.bail`,
`.exit`, `.headers`, `.help`, `.mode list|quote`, `.nullvalue`, `.quit`, `.schema`, `.tables`. SQL text
is UTF-8 inside the engine, so non-UTF-8 statements in arguments or input are rejected with an error
while later statements continue (the `sqlite3` shell stores the raw bytes), and a file name that is not UTF-8 cannot be opened.

## What works

**SQL** (SQLite 3.45.1 semantics, including its error messages and result codes):

- `CREATE TABLE` (type affinity, `INTEGER PRIMARY KEY` rowid alias, `PRIMARY KEY`, `UNIQUE`, `NOT NULL`,
  `DEFAULT`, `CHECK`, `COLLATE`, `REFERENCES`/`FOREIGN KEY` clauses checked as SQLite checks them,
  `CREATE TABLE … AS SELECT`, SQLite's 2,000-column limit), `CREATE [UNIQUE]
  INDEX` (multi-column, `ASC`/`DESC`, `COLLATE`, partial `WHERE` and expression indexes), views, `DROP`,
  `IF [NOT] EXISTS`, `REINDEX`; the schema text stored in `sqlite_schema` is normalized exactly as SQLite
  does, including the `sqlite_autoindex_*` indexes.
- `CREATE TEMP` tables, views, indexes and triggers (a separate in-memory `temp` database, `temp.`/`main.`
  qualification, SQLite's name resolution).
- Triggers: `BEFORE`/`AFTER`/`INSTEAD OF`, `INSERT`/`DELETE`/`UPDATE [OF …]`, `WHEN`, `NEW.`/`OLD.`,
  `RAISE(IGNORE|ROLLBACK|ABORT|FAIL, …)`, writable views through `INSTEAD OF`, recursive triggers
  (`PRAGMA recursive_triggers`, including the DELETE triggers of `REPLACE`), nested up to 64 levels.
- `INSERT` (`VALUES`, `SELECT`, `DEFAULT VALUES`), `REPLACE`, `UPDATE`, `DELETE`, with the five conflict
  resolutions (`OR ROLLBACK|ABORT|FAIL|IGNORE|REPLACE`) and SQLite's constraint-check order.
- `AUTOINCREMENT`, with `sqlite_sequence` maintained as SQLite does (creation order, explicit ids,
  `OR IGNORE`, triggers, rollback, cleanup on `DROP TABLE`, `database or disk is full` at the limit).
- Foreign keys are parsed, stored and listed in the schema; enforcement is off as in SQLite's default
  build (`PRAGMA foreign_keys` reads 0), and turning it on gives an explicit error.
- `SELECT`: `DISTINCT`, comma/`CROSS`/`INNER`/`LEFT`/`NATURAL` joins with `ON`/`USING`, subqueries in
  `FROM`, scalar/`IN`/`EXISTS`/correlated subqueries, `x IN table`, `GROUP BY`/`HAVING`, `ORDER BY`
  (expressions, positions, aliases, `COLLATE`, `NULLS FIRST|LAST`), `LIMIT`/`OFFSET`, `UNION [ALL]`,
  `INTERSECT`, `EXCEPT`, `VALUES`.
- Expressions: all operators with SQLite's precedence, affinity and overflow rules, `CASE`, `CAST`,
  `BETWEEN`, `IS [NOT] [DISTINCT FROM]`, `LIKE`/`GLOB` with `ESCAPE`, `COLLATE` (`BINARY`, `NOCASE`,
  `RTRIM`), parameters (`?`, `?NNN`, `:name`, `@name`, `$name`); the scalar functions `abs char coalesce
  format glob hex ifnull iif instr length like lower ltrim max min nullif printf quote replace round
  rtrim sign substr substring trim typeof unicode upper zeroblob changes total_changes
  last_insert_rowid` and the aggregates `avg count group_concat max min sum total` (with `DISTINCT`).
- Date/time: `date time datetime julianday unixepoch strftime timediff`, SQLite 3.45.1 modifiers
  (including `'localtime'`, `'utc'`, `'subsec'` and `'auto'`), and `CURRENT_DATE`, `CURRENT_TIME`,
  `CURRENT_TIMESTAMP` (also column `DEFAULT`s). `'now'` shares one successful nonzero clock read per
  statement.
- Transactions: autocommit, `BEGIN [DEFERRED|IMMEDIATE|EXCLUSIVE]`, `COMMIT`/`END`, `ROLLBACK`, and a
  statement savepoint around every statement, so that a failing statement undoes exactly what SQLite
  undoes.
- `PRAGMA` `table_info`, `table_xinfo`, `index_list`, `index_info`, `index_xinfo`, `integrity_check` and
  `quick_check` (with an error limit or a table name), `page_size` (settable until the first table
  exists), `page_count`, `freelist_count`, `schema_version` and `user_version` (read and write, values
  converted as SQLite converts them), `journal_mode`, `foreign_keys` and `recursive_triggers`. The
  rollback journal is the only journal mode, so a request for another one returns the unchanged mode —
  SQLite's documented answer when a mode cannot be changed.

Time comes through `Vfs::current_time` (Julian milliseconds) and `Vfs::local_time` (both unavailable by
default); `MemoryVfs` accepts `with_clock`/`with_local_time` callbacks, and the OS VFS reads the system
clock. On Linux, unset `TZ` uses `/etc/localtime`, and zone names use `$TZDIR` (default
`/usr/share/zoneinfo`); TZif files (including leap seconds) and POSIX TZ strings are evaluated directly,
with UTC fallback for unreadable POSIX names or offsets. TZ/TZif inputs that need glibc's repairs or
implicit DST rules give `local time unavailable`; zone files are not re-read for an unchanged TZ key.
Buffered rows share one `'now'`, while SQLite can refresh row-dependent time between steps; injected
clocks that recover after failed or zero reads can differ from SQLite's constant-expression caching.

**Files**: the SQLite 3 format (page sizes 512–65536, reserved bytes, overflow pages, the freelist, the
header fields of page 1), written through SQLite's DELETE-journal protocol with FULL-sync ordering. A hot
journal left by an interrupted transaction is played back on open — either engine recovers the other's,
including a SQLite `VACUUM` that was changing the page size. SQLite's `integrity_check` accepts every
file Mica writes, and Mica reads every file SQLite writes in the tests. A database file Mica creates
advertises WAL support in its header (bytes 18/19 = 2) although Mica itself commits through the rollback
journal, so SQLite opens Mica's files in WAL mode; a non-empty `-wal` file left by a SQLite process that
crashed is refused until SQLite checkpoints it (Mica does not read WAL files yet). Like SQLite, Mica
reads the schema on first use: a file that is not a database gives `file is not a database` (26) and
damaged pages `database disk image is malformed` (11) when a statement touches them, while constant
queries still run. The schema is loaded the way SQLite's `sqlite3InitCallback` loads it: each row is
classified by its SQL rather than its `type` column, and a row whose SQL names another object, cannot be
prepared or has an invalid root page makes every statement fail with `malformed database schema (NAME)`
(11); a schema format above 4 gives `unsupported file format`. Schema objects Mica cannot execute yet
(`WITHOUT ROWID` and `STRICT` tables, generated columns, virtual tables, views using CTEs or window
functions) are kept as opaque catalog entries: the
schema lists them, the rest of the database works, a statement that uses one fails with an error naming
it, and writes that would leave them stale (to a table carrying such an index or trigger) are refused.
Auto-vacuum databases and files whose header write version (byte 18) is above 2 are read-only, UTF-16
databases expose their schema only. A record above SQLite's 1,000,000,000-byte limit fails with
`string or blob too big` (18) before it is built.

**API**: `Connection` / `Statement` (`prepare`, `bind`, `step`, `column`, `reset`), `changes`,
`total_changes`, `last_insert_rowid`, automatic re-preparation after a schema change.

**Not yet** (each gives a clear error): WAL mode, CTEs, window functions, `SAVEPOINT`/`RELEASE` statements,
`ALTER TABLE`, `ATTACH`, UPSERT and `RETURNING`, `EXPLAIN`, `RIGHT`/`FULL JOIN`, JSON
functions, generated columns, `STRICT` and `WITHOUT ROWID` tables, foreign-key enforcement.
[docs/ROADMAP.md](docs/ROADMAP.md) lists the order in which they come.

## Architecture

```
crates/
  mica-types     values, affinity, collation, conversions, operators, scalar and aggregate functions, printf
  mica-sql       lexer, parser (SQLite's full grammar surface, with source spans), schema-SQL normalization
  mica-storage   Vfs + MemoryVfs, TxnPager (rollback journal, savepoints, freelist), record codec, B-tree
  mica-engine    catalog, binder, executor, DDL/DML, triggers, transactions, the Connection/Statement API
  mica-vfs-os    OsVfs: files and directory fsync through std::fs                       (native only)
  mica-cli       the `mica` shell                                                          (native only)
  mica-slt       sqllogictest runner (upstream verify-mode semantics)                      (harness)
  mica-oracle    FFI to O2 — the only crate with `unsafe`; o2-slt, o2-valuediff            (harness)
```

Engine crates (`mica-types`, `mica-sql`, `mica-storage`, `mica-engine`) never touch the file system,
clock, threads or environment. Harness crates link O2 for comparison; a Mica process never does.
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) describes each layer.

## Verification

Correctness is decided by two pinned oracles (`scripts/fetch-oracles.sh`, `scripts/build-oracle.sh`):
**O1**, the sqllogictest corpus (622 files, 5,939,879 executed records), and **O2**, SQLite 3.45.1 built from
the official amalgamation with default options.

| Check | What it compares | Result |
|---|---|---|
| `scripts/slt.sh` (`mica-slt`) | the whole sqllogictest corpus on Mica, one process per file (4 GiB and 600 s limits) | **622 files clean, 5,939,879 records passed, 0 failed, 0 crashes or timeouts** |
| `o2-slt` | the same runner on O2 — validates the runner itself | 622 files, 5,939,879 records, 0 failures (= the upstream runner's baseline) |
| `scripts/difftest.py` | each `tests/sql/*.sql` through the `mica` and `sqlite3` shells: rows and types, error lines, in memory and on files; O2's `integrity_check` of Mica's file; both engines reading each other's files | 91 scripts, 0 differences |
| `scripts/difftest.py tests/holdout`, `tests/holdout2`, `tests/holdout3` | 23 scripts in three sets, each written separately and never shown to the implementer of the engine version it measured | 12/12, 8/8 and 3/3 (first blind runs: 8/12, then 12/12 on the next version; 7/8 — a parser message, since fixed; 3/3) |
| `tests/fixtures` (`cargo test -p mica-cli`) | 30 databases written by SQLite (indexes, views, triggers, `AUTOINCREMENT`, foreign keys, `STRICT`, generated and `WITHOUT ROWID` tables, overflow pages, a freelist), read and modified by Mica; 10 damaged or truncated files and 4 creation cases | the same rows, messages and codes as SQLite; O2's `integrity_check` passes after each modification; refused writes leave the file unchanged; storage-review fixtures (short records, statistics tables, crash images of a page-size-changing `VACUUM`, hot journals cut short, journals that are not hot, super-journals of multi-database transactions, files a page or less short) match SQLite |
| `o2-valuediff` | 4,000,000 random constant expressions (operators, CAST, comparisons, LIKE/GLOB, 26 functions) evaluated by `mica-types` and by O2 | 0 mismatches |
| storage suites | frozen `Pager`/`Btree` contracts with mutants they must reject, a reference model, randomized histories against the model, page images checked by O2's `integrity_check` after every operation in both directions (release sweep: 8 seeds × 3 page geometries), hot-journal recovery both ways | all pass |
| fuzzing smoke | 1,500 batches (≈60,000) of mutated statements from the test scripts; 2,050 database files written by O2 and then damaged (bytes, bits, truncation, pages, header fields), each read completely, checked and written | no panic, no timeout |
| independent reviews | a separate Claude session with its own harnesses and the same oracle: **storage** — file format at 8 page sizes, cross-reading and alternating writers, 44 SQLite hot journals, 80,363 crash points (process kill, torn writes, three power-loss models, crashes during recovery); **SQL** — 520,400 generated cases (9.8 M statements, 20 lanes); **API/PRAGMA/TEMP** — 1,570 driver cases through the Rust and C APIs; **robustness** — 79,800 damaged files, 11,358 writes on mutated files, 939,043 SQL inputs; **journal recovery** — database + hot-journal pairs with damaged lengths, headers, record counts and super-journal pointers; **overflow and performance** — an overflow-checked build over 400,000 SQL cases, 79,500 damaged files and 50,000 journal pairs, and timing/memory probes against O2 | no crash point loses or corrupts data; no panic, hang or memory exhaustion on damaged files. Every finding was reproduced on the current tree and either fixed with a regression test or recorded in [docs/ROADMAP.md](docs/ROADMAP.md): storage 11 of 13 fixed (two low-severity layout differences remain), SQL 17 of 25 (2 depend on optimizer rewrites, 6 are SQLite inconsistencies Mica does not copy), API 14 of 16, robustness 14 of 14 no longer reproduce (3 only in part: statements with non-UTF-8 bytes are refused where SQLite runs them, and a very large value still takes about four times its size in memory), journal recovery 7 of 7; no overflow or assertion failure; of 8 performance root causes, the two that could exhaust memory or scan whole tables for keyed `UPDATE`/`DELETE` and the linear search for duplicate rows (`DISTINCT`, `GROUP BY`, compound `SELECT`s) are fixed and 5 planner items are in the roadmap |
| `scripts/verify.sh` | rustfmt, clippy `-D warnings`, 267 tests, no `unsafe` and no third-party dependencies in engine crates, wasm32 build | pass |

## Performance

Release build on a shared 8-core host, so the numbers are indicative (the same run can vary by up to 2×
between measurements; each row was measured back to back):

| Workload | Mica | SQLite 3.45.1 |
|---|---:|---:|
| whole sqllogictest corpus, same runner, 5 processes | 130 s | 30 s |
| `select4.test` (3,857 records, joins) | 13.9 s, 19.7 MB peak | 1.7 s |
| `select5.test` (1,436 records, up to 64-way joins) | 1.2 s, 11.3 MB peak | 0.27 s |
| 1,000 single-row `INSERT`s, each its own durable transaction (file) | 0.52 s | 0.63 s |
| 100,000 single-row `INSERT` statements in one transaction (file, no index), CPU time | 1.35 s | 0.18 s |
| the same with an index on the inserted column, CPU time | 1.30 s | 0.16 s |
| `SELECT count(*)` over a 1,000,000-row, 43 MB file | 0.78 s, 240 MB peak | 0.02 s, 12 MB |

Storage alone (`MemoryVfs`, 4096-byte pages, 100,000 operations in one transaction): forward table scan
14 ms, random `seek_rowid` + payload 101 ms, sequential inserts 345 ms, random inserts 336 ms, index
scan 20 ms ([crates/mica-storage/PERFORMANCE.md](crates/mica-storage/PERFORMANCE.md)). The remaining gaps
are in the executor and planner: a query reads each table it scans into memory and buffers its result
rows (rowid and index lookups read only the matching rows), so full scans of large tables cost time and
memory in proportion to the table; joins use a fixed baseline scheduler with simple rowid and index
lookups, so the 1000-row `index/*` corpus files take 10–13× SQLite's time. Cursor-driven scans and the
cost-based optimizer come next on the roadmap.

## Development

```bash
scripts/fetch-oracles.sh && scripts/build-oracle.sh     # O1 and O2 into .oracles/
scripts/verify.sh                                       # the engineering gates
cargo build --release -p mica-cli -p mica-slt -p mica-oracle
python3 scripts/difftest.py                             # differential SQL scripts
scripts/slt.sh --engine mica                            # the corpus (one process per file)
```

`AGENTS.md` is the working agreement for coding agents (scope, no `unsafe`, SQLite is the specification).

## License

MIT OR Apache-2.0
