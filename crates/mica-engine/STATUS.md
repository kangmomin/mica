# Engine status — E3 foreign SQLite databases

## Storage review repairs — step 1

Write transactions now repair offset 28 only when it differs from the effective
page count; rollback preserves the original legacy header. Empty databases discard
nonempty stale journals with a directory sync and no playback. O2 retains zero-byte
journals, which the empty-file branch now also preserves. Nonempty-database recovery
and commit ordering are unchanged (zeroed/empty journals already preserve DB bytes).

- Tests first: stale-size and empty-database recovery tests both failed before fixes.
- `cargo test -p mica-storage`: 57 passed, 0 failed, 0 ignored.
- `stale-header-size`: observed = expected `500 / ok`, header page count 29.
- `stale-journal-empty-db`: observed = expected `tables=[]`, zero-byte DB, no journal.
- Independent plan review: conditional header dirtiness and failed-begin state
  preservation confirmed; reserved-page sector journaling requires exclusion in step 2.
- Remaining: lock-byte page, short records, statistics cleanup, shell REAL formatting,
  and full verification. Logs: `target/tmp/storage-fixes/`.

## Storage review repairs — step 2

Allocation skips the PENDING_BYTE page while counting its zero-filled gap. Pager
and B-tree reads reject references to it; freelist parsing rejects trunks/leaves
there. Integrity accounting reserves the page. Sector-neighbour journal records
exclude it, matching SQLite and preventing premature playback termination; journal
ordering is unchanged. A thread-local test-only pending-byte offset exercises all
eight page sizes, savepoint rollback, malformed references and journal recovery.

- Tests first: allocation and sector-journal regressions failed before fixes.
- `cargo test -p mica-storage`: 60 passed, 0 failed, 0 ignored.
- `lock-byte-page`: observed = expected page count 268821, O2 integrity `ok`,
  DELETE count 0, Mica integrity `ok` (real 1 GiB boundary).
- Remaining: short records, statistics cleanup, shell REAL formatting, final gates.

## Storage review repairs — step 3

`Table::record_values` is shared by scans, point lookups and row deletion. It fills
omitted columns via SQLite's literal-default/affinity rules, restores REAL from
stored integers only, and normalizes rowid aliases. UPDATE/REPLACE, trigger OLD,
index maintenance and REINDEX use these paths. Schema/sequence metadata decoding
remains separate; the existing integrity checker only walks physical trees, so
the regressions also run O2's logical index/table integrity check after each write.
Missing expected index entries now raise CORRUPT after partial predicates, with
statement rollback preserving previously deleted entries and outer transactions.

- Tests first: typed short-record matrix failed before repair; disabling the new
  missing-index guard reproduces the corrupt-delete test failure.
- `cargo test -p mica-cli --test storage_review`: 2 passed, 0 failed (step 3 tests).
- Matrix: 150 O2-created default/affinity fixtures × 8 read/write sequences,
  plus single-column UNIQUE REPLACE and existing REAL-column storage classes.
- `short-record-index-delete`: observed = expected integrity `ok`, indexed IDs
  `[1]` after DELETE and `[2]` after UPDATE.
- `short-record-default-affinity`: observed = expected integer/text/integer
  values, all three WHERE counts 3, rowid lookup `typeof(i)=integer`.
- Remaining: statistics cleanup, shell REAL formatting, full corpus/final gates.

## Storage review repairs — step 4

DROP TABLE/INDEX deletes matching rows in existing sqlite_stat1/2/3/4 tables in
the same statement transaction, using canonical names and column equality (case
sensitive for normal statistics tables). DROP VIEW leaves statistics alone.
Existing write guards apply to statistics too. O2 aborts DROP against a statistics
view and leaves all objects/statistics intact; Mica matches. O2 can clear a
generated-column statistics table, which Mica cannot write, so Mica refuses the
whole DROP atomically instead of leaving stale rows after a successful DROP.

- Tests first: the O2 statistics fixture exposed stale rows before the fix.
- `drop_clears_statistics_atomically`: passed (stat1..4, case, view, generated
  column refusal, implicit/explicit rollback, unchanged change counters).
- `stat1-stale-rows`: observed = expected `keep|kx|2 1`.
- Remaining: shell quote REAL and full verification.

## Storage review repairs — step 5

CLI quote-mode REAL rendering uses mica-types' existing SQLite printf `%!.20g`.
SQL `quote()` and list mode remain independent. Oracle conflict resolved by source
and both pinned 3.45.1 binaries: MODE_Quote (`shell.c:19580-19585`) uses `%!.20g`
for every REAL and prints `Inf`/`-Inf`. `%lld.0` and `9.0e+999` are MODE_Insert
rules (`shell.c:19487-19500`), contrary to the review's requested quote-mode rule.

- Tests first: the quote-mode differential sweep failed before the fix.
- `quote_mode_reals_match_sqlite_shell`: passed, including ±0, >2^53 integers,
  i64 boundaries, exponent switches, infinities, subnormals and seeded random f64s;
  SQL quote/list outputs also match O2.
- `shell-quote-real`: observed = expected
  `-497.971477720083896,375.350052288264578,-816.922276316576017,0.100000000000000005,2.5`.
- All seven fixes implemented. Full verification results follow.

## Storage review verification — complete

- Rust 1.92.0; `scripts/verify.sh`: all gates passed (format, Clippy,
  workspace tests, engine rules, wasm32, scenario checks).
- `cargo test --workspace`: 163 passed, 0 failed, 4 existing ignored.
- `tests/sql`: `difftest: 49 scripts, 49 passed, 0 failed`.
- `tests/holdout`: `difftest: 12 scripts, 12 passed, 0 failed`.
- `tests/holdout2`: `difftest: 8 scripts, 8 passed, 0 failed`.
- `tests/holdout3`: `difftest: 3 scripts, 3 passed, 0 failed`.
- `cargo test --release -p mica-cli --test foreign`: 2 passed, 0 failed
  (30 foreign fixtures and the lazy-open matrix).
- `scripts/slt.sh --engine mica --jobs 4`: `slt: 622 files (622 clean,
  0 crashed or timed out), 5939879 records run, 5939879 passed (100.00%),
  0 failed, 1480844 skipped, 184 s`.
- Damaged-file smoke: `seed 21: 0 failing cases of 300`.
- Final release-binary rerun of all seven `target/tmp/recheck/repro/<id>/run.sh`
  workloads: observed equals expected for every finding. Full results are in
  `target/tmp/storage-fixes/final-<id>.log`.

Final convention review: pager policy stays in storage; schema/default expansion
and atomic DDL/index maintenance stay in the engine; display formatting and O2
process fixtures stay in the CLI/test harness. The independent review's journal
membership and literal-default refinements were incorporated. No new dependencies,
unsafe, filesystem calls in engine code, frozen-trait edits or commits. The only
additional commit-path change is excluding the reserved page from sector-neighbour
journal membership; its record number otherwise stops recovery before later pages.
No journal ordering changes. No unresolved implementation assumptions.

Changed files:

- `mica-storage/src/txn_pager.rs`: header repair, empty-file recovery, reserved
  page allocation/reference/journal policy, and private test hook.
- `mica-storage/src/txn_pager/tests.rs`: six pager/B-tree regression tests.
- `mica-storage/src/paged_btree.rs`: shared reserved-page helper import.
- `mica-storage/src/paged_btree/cursor.rs`: reject reserved-page reads.
- `mica-storage/src/paged_btree/page.rs`: reserved-page integrity/freelist accounting.
- `mica-engine/src/catalog.rs`: shared record expansion and omitted-column defaults.
- `mica-engine/src/dml.rs`: shared expansion and corrupt missing-index detection.
- `mica-engine/src/query.rs`: scans use shared record expansion.
- `mica-engine/src/ddl.rs`: transactional statistics cleanup.
- `mica-cli/src/main.rs`: quote-mode REAL formatting.
- New `mica-cli/tests/storage_review.rs` and `tests/fixtures/storage_review.py`:
  four O2 differential integration tests.
- `mica-engine/STATUS.md`: incremental decisions, regressions and verification.

Source paths above are relative to `crates/`, except `tests/fixtures/`.
Temporary probe databases, negative-control backups and work files were removed;
repro scripts and verification logs remain. No tests were weakened or skipped.
Existing limitations (physical-only Mica integrity checking, unsupported statistics
table shapes, WAL, auto-vacuum writes and concurrent SQLite access) remain. Next
step is integrator review and commit; this job made no commits.

## E3 stage 1: foreign catalogs

Every raw schema row survives catalog loading. Unsupported definitions carry an
object-specific reason; name resolution refuses them at prepare. Unsupported
index/trigger dependencies make their owner read-only, including DROP of a
dependent and REINDEX. Stored-program dependencies propagate these restrictions.
Ordinary tables and sqlite_schema remain readable, with no file changes on reads
or refused writes. DROP reclaims ordinary rowid trees and their raw dependents;
virtual and WITHOUT ROWID table drops are refused before mutation because the
frozen storage API cannot guarantee their page reclamation.

Tests-first O2 fixture integration: 14 feature databases pass, including schema
cookie/row preservation, read-only mutations and safe DROP integrity checks.
Independent plan review covered opaque autoindexes, raw trigger cleanup, delayed
opening and statement-wide AUTOINCREMENT snapshots.

- `cargo test --workspace`: 142 passed, 0 failed, 2 existing ignored benchmarks.
- `difftest: 44 scripts, 44 passed, 0 failed`.
- Latest targeted `cargo test -p mica-cli --test foreign`: 1 passed, 0 failed.
- Remaining E3 stages: AUTOINCREMENT, FK pragma, lazy opening, expanded matrix and final gates.

## E3 stage 2: AUTOINCREMENT

The parser retains AUTOINCREMENT on column and table primary keys; catalog
validation enforces SQLite's exact INTEGER alias rule. sqlite_sequence is created
after the table/autoindexes with O2's SQL, roots and schema cookie. Statement-wide
registers snapshot sequences before triggers, consume ignored candidates, share
state through trigger programs, and persist only at the successful epilogue.
Explicit IDs, duplicate/edited sequence rows, FAIL/ABORT/ROLLBACK, exhaustion,
DROP cleanup and TEMP sequences are covered against O2.

- `difftest: 46 scripts, 46 passed, 0 failed`.
- Engine/SQL/CLI targeted tests: all passed; O2 foreign fixtures now cover 15 databases.
- New regressions: `45_autoincrement.sql`, `46_autoincrement_triggers.sql`.
- Remaining E3 stages: FK pragma, lazy opening, expanded matrix and final gates.

## E3 stage 3: foreign-key declarations and pragma

Confirmed the existing parser retains column/table REFERENCES, DELETE/UPDATE
actions and DEFERRABLE/INITIALLY clauses. With enforcement off, unresolved parent
rows and parent deletions have SQLite's default behavior. foreign_keys queries
return 0; enabling enforcement is explicitly rejected (transaction-local setting
changes are ignored, like O2). No foreign-key parser rebuild was needed.

- `difftest: 47 scripts, 47 passed, 0 failed`.
- Engine/CLI tests passed, including explicit enforcement rejection.
- O2 fixture integration now covers 16 feature databases.
- Remaining E3 stages: lazy opening, expanded matrix and final gates.

## E3 stage 4: lazy opening

Connections reserve the VFS file but defer TxnPager/catalog initialization until
schema access. Constants, nested constant queries, connection pragmas and deferred
transaction controls still work after a schema error. Header rejection maps to
NOTADB/26 and structural corruption to CORRUPT/11. An engine-owned VFS adapter
matches SQLite's rounded page count and zero-filled partial final page; storage is
unchanged. The CLI prints numeric prepare errors and opens its connection on the
first SQL/database command, matching O2's empty-file creation timing.

- Lazy O2 matrix: 10 invalid/truncated files and 4 creation cases passed.
- Engine/CLI tests passed, including 2 new MemoryVfs API cases.
- `difftest: 47 scripts, 47 passed, 0 failed`.
- Remaining E3 stage: complete fixture matrix, review and final gates/corpus.

## E3 stage 5: fixture matrix and final review

The CLI integration builds 30 databases using the pinned O2 executable. It compares
every supported table in rowid order, including storage classes and complete
text/blob bytes, and checks schema rows/cookies, byte preservation, refused writes,
safe drops, overflow/freelist reuse, and O2 integrity after Mica writes. Unsupported
REGEXP and row-value expressions in stored programs are classified before execution.
The mixed application covers supported indexes/views/triggers, AUTOINCREMENT,
foreign keys, unsupported objects, overflow and freed pages in one file.

The pinned default O2 has no creatable virtual-table module. That fixture uses O2's
writable_schema writer for a virtual declaration and representative shadow table;
it tests isolation, not FTS execution. O2 rejects RETURNING in triggers, so its
rejection is pinned and the RETURNING fixture uses an ordinary INSERT RETURNING.

Remaining limitations are explicit: WITHOUT ROWID and virtual-table execution and
DROP are unsupported; auto-vacuum files allow reads but not writes; UTF-16 files
allow decoded schema metadata but not table execution. These guards protect formats
the frozen storage layer cannot maintain. Nonempty WAL remains unsupported and is
checked lazily. [Assumption] Without a virtual module's xShadowName callback, all
tables with its name prefix are conservatively read-only, including possible
unrelated tables sharing that prefix. Foreign-key enforcement remains off.

Final convention review: parser flags stay in the AST; catalog classification,
dependency guards, statement boundaries and sequence maintenance stay in the engine;
CLI error formatting and O2 subprocess tests stay outside it. Storage and harness
crates are unchanged, with no dependencies or unsafe code added. Independent plan
feedback was incorporated; no external reviewer CLI was used.

- `scripts/verify.sh`: all gates passed (fmt, Clippy, tests, engine rules, wasm32,
  and scenario checks).
- `cargo test --workspace`: 148 passed, 0 failed, 4 existing ignored tests/benchmarks.
- `tests/sql`: `difftest: 47 scripts, 47 passed, 0 failed`.
- `tests/holdout`: `difftest: 12 scripts, 12 passed, 0 failed`.
- `tests/holdout2`: `difftest: 8 scripts, 8 passed, 0 failed`.
- `fixtures: 30 databases passed`.
- `lazy: 10 corrupt/truncated files and 4 creation cases passed`.
- `slt: 622 files (622 clean, 0 crashed or timed out), 5939879 records run,
  5939879 passed (100.00%), 0 failed, 1480844 skipped, 216 s` (four workers).
- All E3 stages and final gates are complete. Investigation probes were removed;
  verification logs remain under `target/tmp`. No commits were made.

## Previous E2 status (historical)

## Stage 1: streaming joins complete

`query.rs` now uses a pull-based nested-loop cursor. Logical columns stay in FROM
order while loop scheduling starts with a constant-constrained table, then chooses
the table with the most connections to the bound set (ties use FROM position).
WHERE/INNER ON conjuncts run when their lexical dependencies are available.
CROSS/LEFT ordering constraints, LEFT ON match accounting before WHERE, USING
affinity/collation, correlated subqueries, and LIMIT termination are preserved.
Parenthesized join groups stream too. Safe local predicates cache filtered base
rows; `access.rs` retains rowid/index probes and accepts compatible bound operands.
Aggregate states consume join rows directly; DISTINCT and aggregate ordering keep
only their required inputs. No intermediate join product is materialized.

Independent plan review identified CROSS barriers, LEFT match/WHERE separation,
lexical subquery dependencies, and mixed-affinity probes; these were incorporated.
Regression: `tests/sql/28_streaming_joins.sql`. Before the change its first query
exhausted a 512 MiB cap; the new executor passes the script against O2.

Release measurements, Rust 1.92.0, separate processes with a 4 GiB address-space cap:

- select4: 3,857 records, 0 failed; **50.399 s, 20,056 KiB peak RSS**.
- select5: 1,436 records, 0 failed; **3.281 s, 8,400 KiB peak RSS**.
- `difftest: 28 scripts, 28 passed, 0 failed` (memory, files, cross-file reads).
- SELECT/evidence: `slt: 17 files (13 clean, 0 crashed or timed out), 11195 records run, 11167 passed (99.75%), 28 failed, 15 skipped, 53 s`.
  The 28 failures are the expected unsupported triggers (23), TEMP views (4), and
  REINDEX (1). All five SELECT files pass. A subsequent scheduler tie correction
  was verified by the differential script and both measured join files.
- Engine API: 9 tests passed; CLI: 4 tests passed.
- Engine/CLI clippy with `-D warnings`: passed. Engine/CLI rustfmt: applied.

## Stage 2: listed semantic differences complete

Fixed exact IN-table arity and GROUP BY aggregate diagnostics; CREATE and DROP
object namespaces, IF NOT EXISTS validation order, and quoted duplicate names;
`journal_mode` distinguishes a private in-memory connection from a file.
GROUP BY sort directions follow SQLite's equal-list-length rule
(sqlite3.c:149744-149755). Stable final sorts retain arrival order; compatible
ordering/grouping index scans retain their key and rowid order, including reverse
scans. Regressions: `29_diagnostics_and_ordering.sql`, `30_object_names.sql`.
Trigger namespace coexistence will be covered when triggers become executable.

- `difftest: 30 scripts, 30 passed, 0 failed`.
- `slt: 17 files (13 clean, 0 crashed or timed out), 11195 records run, 11167 passed (99.75%), 28 failed, 15 skipped, 51 s`.
- Engine/CLI clippy with `-D warnings`: passed.

## Stage 3: TEMP and REINDEX complete

The connection owns a separate MemoryVfs/TxnPager/PagedBtree and catalog for TEMP.
Names resolve TEMP before main unless qualified; fields retain database identity.
Persistent views bind to main, TEMP views resolve dynamically, and derived tables
have no database qualifier. TEMP metadata/schema aliases and existing PRAGMAs route
to the appropriate pager. Each written database has its own statement savepoint;
ROLLBACK restores both catalogs. When both databases were written, a validated TEMP
image is staged before committing main, so installing TEMP afterwards is infallible.
Main-pager commit errors retain the frozen storage API's existing limitations.
REINDEX supports every parsed form, keeps roots/schema records, and refills indexes
using the same expression, collation, partial predicate and uniqueness logic as CREATE.

Tests-first regressions: `31_temp_schema.sql`, `32_reindex.sql`,
`33_temp_resolution.sql`, and engine `tests/temp.rs` (lifetime, reprepare and rollback).

- `difftest: 33 scripts, 33 passed, 0 failed`.
- `slt: 17 files (15 clean, 0 crashed or timed out), 11195 records run, 11172 passed (99.79%), 23 failed, 15 skipped, 44 s`.
  Only the 23 trigger records remain in this set.
- Engine API: 11 tests passed; CLI: 4 tests passed.
- Engine/CLI clippy with `-D warnings`: passed.
- Exploratory full-corpus run on the stage-2 snapshot was stopped after 72 completed
  files / 598,266 records (28 known semantic failures); one further file,
  `index/between/1000/slt_good_0.test`, reached the runner's 600 s timeout.
  Four in-progress files were cancelled. This is not a completed corpus result;
  the newly exposed performance defect remains to investigate after triggers.

## Stage 4: triggers complete

Triggers persist normalized SQL in the proper catalog and retain their target
schema. Programs run under the caller's statement savepoints with hidden OLD/NEW
bindings, BEFORE/AFTER/INSTEAD OF timing, WHEN and UPDATE OF filtering, and the
SQLite-default suppression of an already active trigger. INSTEAD OF programs make
matching view operations writable. DROP removes attached triggers across schemas.
TEMP trigger ordering reproduces SQLite's trigger hash insertion/rehash order.
RAISE IGNORE skips the current row; FAIL/ABORT/ROLLBACK preserve SQLite's conflict
boundaries. Explicit INSERT/UPDATE policies propagate through programs, DELETE
starts its own policy, and REPLACE implicit deletes do not fire DELETE triggers.
Per-DML counters and per-trigger restoration reproduce changes/total_changes and
last_insert_rowid. The CLI now recognizes multi-line trigger statement completion.

Independent O2 review corrected per-row IGNORE, pseudo-column affinity, input
snapshot/re-read rules, DELETE conflict boundaries and interrupted trigger counters.
Regressions: `34_triggers.sql` through `41_trigger_failure_boundaries.sql`.

- `difftest: 41 scripts, 41 passed, 0 failed`.
- `slt: 17 files (17 clean, 0 crashed or timed out), 11195 records run, 11195 passed (100.00%), 0 failed, 15 skipped, 61 s`.
- Engine/CLI clippy with `-D warnings`: passed.
- `cargo build -p mica-engine --target wasm32-unknown-unknown`: passed.
- Existing engine API (11) and CLI (4) tests passed before the final TEMP ordering
  change. Full workspace tests are now running.

## Additional corpus performance fix

The large-index timeout was repeated execution of uncorrelated IN subqueries:
one 1,000-row query took about 28 s because its RHS was rebuilt for each outer row.
Execution now lazily caches independent IN/scalar/EXISTS results.
Cache keys include SQL, source span, schema context and each view expansion site;
correlation is checked against every outer scope, including parenthesized groups.
RHS rows/metadata are shared without per-row copies. Simple IN expressions keep
usable rowid/index RHS data live during writes; other independent subqueries
retain their first result within each program invocation.
Regression `42_subquery_cache.sql` timed out in both memory and file runs before
this change; it now passes against O2. The plain and nested profile cases each
finish in about 0.6 s including their 1,021 setup statements.

- `difftest: 42 scripts, 42 passed, 0 failed`.
- `slt: 2 files (2 clean, 0 crashed or timed out), 8533 records run, 8533 passed (100.00%), 0 failed, 0 skipped, 85 s`.
  These are the full `index/between/1000/slt_good_0.test` and
  `index/commute/1000/slt_good_0.test` files, including the former timeout.
- Final workspace tests: 128 passed, 0 failed, 2 existing ignored benchmarks.
- Final workspace clippy (`--all-targets -- -D warnings`), workspace format check,
  and engine `wasm32-unknown-unknown` build: passed.
- WAL mode requests now return an explicit unsupported-feature error, pinned by
  `tests/unsupported.rs` (which failed before the correction).

## Final subquery correctness review

Independent review and O2 checks found that unindexed IN, scalar and EXISTS
subqueries inside writes also require lazy snapshots when triggers change their
source tables. Regression `43_write_subqueries.sql` failed before the correction.
Direct indexed IN now checks the actual source/projection, affinity, collation,
partial-index eligibility and SQLite's index-list ordering. It reproduces the
first-key NULL flag and current-key fallback, including descending indexes, and
bypasses runtime RHS ORDER BY. Correlated results remain uncached. Cache decisions
and NULL metadata are retained per site; trigger invocations reset their state.

- `difftest: 43 scripts, 43 passed, 0 failed`.
- Full corpus before this final correction:
  `slt: 622 files (622 clean, 0 crashed or timed out), 5939879 records run, 5939879 passed (100.00%), 0 failed, 1480844 skipped, 1144 s`.
- Final-build measurements, 4 GiB cap, timeout 120 s:
  - select4: 3,857 records, 0 failed; **61.381 s, 19,704 KiB peak RSS**.
  - select5: 1,436 records, 0 failed; **4.895 s, 7,720 KiB peak RSS**.
- Final workspace tests (128 passed, 2 existing ignored benchmarks), Clippy,
  rustfmt check, engine wasm build and all 43 differential scripts passed.
- The complete final-build corpus rerun is in progress.

## Remaining work

Complete the full-corpus run and final measurement/report. The trigger evaluator
protects the Rust stack at 64 simultaneously active programs; recursive_triggers
remains off. Deep distinct-trigger chains above this limit are not SQLite-compatible.

The frozen storage, harnesses, contracts, existing SQL scripts, workspace manifest
and lockfile remain untouched. The current lockfile works with `--offline --locked`;
no alternate lockfile is used. Scratch logs and profiling programs are under
`target/tmp`. Final full-workspace gates have passed.

Out-of-scope features remain explicit errors: WAL, windows, CTEs, ALTER/ATTACH,
UPSERT/RETURNING, EXPLAIN, generated columns, STRICT/WITHOUT ROWID and unsupported
function families. Foreign-key declarations retain the existing SQLite-default
disabled-enforcement behavior.

## SQL differential repair — group 1: row semantics

Independent fresh-context review completed before implementation. Comparison
collation preserves written operand order for join probes (including USING and
NATURAL). Explicit COLLATE propagates through function/CASE operands; only CAST
and unary + inherit an operand's ordinary collation. Rowid expressions and scalar
SELECT operands have no collation. Compound set comparisons, derived-column
metadata, and rightmost IN/scalar metadata are separate. Derived affinities use
sqlite3ExprDataType; ordered set operations retain the oracle's equal-row
representative. COLLATE on compound ORDER BY uses the conversion's derived
collations after the original compound ORDER BY resolution. HAVING moves eligible
BINARY GROUP BY conjuncts before aggregation. View trigger pseudo-columns apply
OP_RealAffinity to integers only.

- Baseline: 25/25 review differences confirmed; all eight excluded raw outputs saved.
- Before campaign: 250000 cases, 4718862 statements, 5557 mismatching cases;
  unknown 106. Full buckets: target/tmp/review-sql/results/before-clusters.log.
- First-group repros: 8 agree / 0 differ; excluded outputs unchanged (8/8).
- `difftest: 8 scripts, 8 passed, 0 failed` (new tests 50–57).
- Tests 58–60 fail before their rowid fixes, as expected.
- Harness copy has an unmatched `)` in common.py:21. Harness files remain
  unchanged; tests run with an import-only syntax repair from
  target/tmp/review-sql/notes/bootstrap and explicit local O2/MICA paths.
- Conservative IN probing retains a scan for collation-free operands with
  non-BINARY descending indexes, preserving the excluded NULL/index repro.
- Pending: rowid, parser, diagnostics, full gates/corpus and after campaign.

## SQL differential repair — group 2: rowids

INSERT now selects the last named rowid/IPK target, including NULL, and never
uses or evaluates an omitted IPK DEFAULT. Exact integer conversion delegates to
NUMERIC affinity's existing strict REAL narrowing, so rowids and LIMIT/OFFSET
reject REAL -2^63 while accepting the integer/text-integer boundary.

- `difftest: 3 scripts, 3 passed, 0 failed` (new tests 58–60).
- Group 1 extended regressions: `difftest: 8 scripts, 8 passed, 0 failed`.
- Tests 61–63 fail before their parser/binder fixes, as expected.
- Pending: parser, diagnostics, full gates/corpus and after campaign.

## SQL differential repair — group 3: parsing and term binding

Empty IN lists fold to unshadowable boolean literals before binding/evaluation,
including IS/IS NOT truth tests. GLOB ESCAPE is rejected at prepare by the arity
rule. ORDER/GROUP ordinals accept only signed 32-bit literal magnitudes through
unary signs; GROUP skips and preserves COLLATE. Positional aggregate diagnostics
match SQLite's COLLATE-wrapped expression path.

- `difftest: 3 scripts, 3 passed, 0 failed` (new tests 61–63).
- Tests 64–66 fail before the diagnostic/constraint fixes, as expected.
- Pending: diagnostics, full gates/corpus and after campaign.

## SQL differential repair — group 4: diagnostics and constraints

GROUP ordinal diagnostics reuse the ORDER ordinal helper. Index construction
computes all keys/predicates before any uniqueness check. Catalog autoindexes
retain declaration-time order, including a repeated UNIQUE declaration upgrading
an earlier default policy to REPLACE; statement OR clauses only select actions.
Named indexes precede that list in reverse creation order.

- `difftest: 3 scripts, 3 passed, 0 failed` (new tests 64–66).
- All 17 targeted regression scripts passed in their implementation groups.
- Pending: all-repro/excluded snapshot verification, full gates, SQL/foreign
  suites, complete SLT corpus, and the exact after campaign.

## SQL differential repair — campaign audit

Campaign reductions exposed adjacent cases now covered in tests 51–53, 56, 61,
and 63: cached grouping scans must retain moved HAVING filters; SELECT-bearing
HAVING aliases stay in HAVING; unordered compound sets retain the last equal
key; derived columns clear explicit COLLATE provenance and restore REAL values;
empty-IN FALSE folds through AND; positional name/u16 checks precede result-width
errors. All fixes cite the corresponding SQLite source routines.

- Final release SQL suites: 66/66, 12/12, 8/8, 3/3 passed.
- Repros: 25 total, 17 agree, 8 intentionally differ; all eight excluded Mica
  stdout/stderr snapshots are byte-identical to the baseline.
- The first complete verification run passed every gate, including 153 workspace
  tests (4 existing ignored) and wasm. Final source gates and full SLT are pending.
- Campaign before the final audit: 5557 → 774 mismatching cases; unknown 106 → 49;
  no raw bucket grew. All 67 residual finding-labeled/new/changed cases reduced.
- NOT INDEXED controls eliminate all 13 residual compound ordering mismatches:
  they are equal-key ties affected by O2's covering-index scan order. Other broad
  finding labels include excluded pushdown/probe/partial-statement quirks,
  nondeterministic rowids and scan-order-dependent aggregates. Raw buckets and
  reduced SQL are preserved under target/tmp/review-sql/results.
- Exact campaign rerun with the last two audit fixes is in progress.

## SQL differential repair — final verification

All 17 requested findings now agree with local SQLite 3.45.1. Tests 50–66 cover
the repros and neighbouring cases, including the 27-way join column/index
collation matrix. The final compound audit also distinguishes LIKE/GLOB's
TK_FUNCTION datatype mask from their negated TK_NOT forms and applies the
converted ORDER BY wrapper's REAL read affinity.

- Repros: 25 total, 17 agree, 8 intentionally differ. All eight excluded Mica
  stdout/stderr snapshots remain byte-identical to the baseline.
- `scripts/verify.sh`: all gates passed; workspace tests 153 passed / 0 failed /
  4 existing ignored; rustfmt, Clippy, std-only/unsafe gates and wasm all passed.
- Final differential suites: `66 scripts, 66 passed, 0 failed`; `12 scripts,
  12 passed, 0 failed`; `8 scripts, 8 passed, 0 failed`; `3 scripts, 3 passed,
  0 failed`.
- Release foreign integration: 2 passed / 0 failed.
- Full SLT: 622 files (622 clean, 0 crashed or timed out), 5939879 records run,
  5939879 passed (100.00%), 0 failed, 1480844 skipped, 159 s.
- Exact before/after campaigns: each 250000 cases, 4718862 statements and 10000
  batches. Mismatches 5557 → 350; unknown 106 → 49. No bucket grew; all remaining
  unknown IDs were already unknown before the changes.
- Four newly mismatching cases and five changed first mismatches were reduced.
  All 55 audit reductions succeeded, covering every residual finding label.
  The unchanged heuristic classifier still assigns 51 cases to finding buckets;
  those reduce to excluded quirks, equal-key/bare-group choices, scan-order
  effects or nondeterministic rowids, not the repaired named roots. The literal
  zero-bucket requirement is therefore not met by this classifier. Raw counts
  and per-case evidence are retained in target/tmp/review-sql/results/campaign-audit.md.
- The copied harness's common.py:21 syntax error remains untouched. Source
  target/tmp/review-sql/notes/harness-env.sh to replay with the documented
  import-only one-character repair and the local Mica/O2 binaries.

No storage, table-record decoding, module registry, manifest, lockfile, existing
test, harness or repro source was changed. No commits were made.

## API differential repair — group 1: nested query descriptions

Independent fresh-context plan review completed. Binding now reuses successful
SELECT descriptions by SQL/site, schema/view path and ordered outer-field
metadata. Compound source/rightmost metadata and reader classification are kept;
execution values and correlation remain separate. Empty outer scopes need no
correlation scan. Existing known-metadata reuse in bind.rs is preserved.

- Baseline API repros: `verify-all: 16 confirmed, 0 not reproduced`.
- Baseline campaigns (equal/total): API 276/276; API-extra 451/456; gap 70/99;
  gap2 32/36; limits 38/56; DDL 70/73; followup 26/44. Original evidence and
  rerun results preserved under target/tmp/review-api/results.
- Journal-mode excluded output saved verbatim before changes.
- Tests-first debug scalar depth 12 exceeded a 20-second timeout before the fix.
- `tests/nesting.rs`: scalar/EXISTS/IN/FROM at O2's deepest accepted nesting and
  depth 40, plus 40 stored views: 2 passed in 0.04 s on the default test stack.
- Existing reset/rebind subquery-cache test: 1 passed.
- `difftest: 1 scripts, 1 passed, 0 failed` (67_nested_query_description.sql).
- The nesting repro still differs until the last parser-calibration group.
- CTE is already unsupported. ALTER ADD is also rejected by an existing parser
  test; the requested ALTER boundary conflicts with preserving that test.
- Pending: critical DDL/column checks, TEMP, INSERT/names, PRAGMAs, parameters,
  parser calibration and all final gates/campaigns.

## API differential repair — group 2: critical schema validation

CREATE TABLE/index keys, SELECT/VALUES widths (including stars), GROUP/ORDER
terms, UPDATE SET lists and resolved view column lists enforce O2's 2000 limit.
INSERT name lists keep SQLite's arity checks, including DEFAULT VALUES; a single
VALUES row uses sqlite3Insert's pList path and has no SELECT width check.
Foreign-key declarations validate column-level parent arity, table-level matching
arity and child-column existence, preserving quoted parent names in diagnostics.

- Both critical repros now print `RESULT: same output - NOT reproduced`.
- Tests-first engine tests failed before repair; 2 now pass, including 2000/2001,
  accepted-file reopen and byte-for-byte file stability on prepare errors.
- SQL 68 and 69 initially failed and then passed. Extended INSERT-list neighbours
  found the single-VALUES exception; the final extended SQL 68 rerun is pending.
- ALTER ADD remains unsupported by the existing parser contract; clarification
  about the conflicting requested boundary is pending. No test was weakened.
- TEMP drop/reload tests 70/71 failed before their repair; validation is running.

## API differential repair — group 3: TEMP trigger ownership

DROP TABLE/VIEW collects triggers by target schema and name. Both catalog reload
paths share a resolver that preserves surviving bindings and binds restored
unqualified TEMP triggers against only earlier TEMP table/view rowids.

- Extended column SQL 68: `difftest: 1 scripts, 1 passed, 0 failed`.
- SQL 70/71: each `difftest: 1 scripts, 1 passed, 0 failed` (failed before fix).
- Both TEMP repros: `RESULT: same output - NOT reproduced` (exit 1).
- Engine critical/API + existing TEMP tests: 4 passed / 0 failed.
- Pending: INSERT/names, PRAGMAs, parameters, parser calibration and final gates.

## API differential repair — group 4: INSERT sources and derived names

INSERT yields source rows into the existing row writer. INSERT-trigger and
resolved target-read dependencies retain materialization and Halloween protection;
sorters retain projection timing, while matching ordered scans yield directly.
Single-VALUES, counter snapshots and independent-subquery caches remain separate.
Derived names strip a numeric suffix on each collision and retain one counter
per column, with ASCII-insensitive lookup.

- SQL 72 and 73: each `difftest: 1 scripts, 1 passed, 0 failed` (failed before).
- INSERT-source and name-suffix repros: same output / exit 1.
- Existing core, reset/rebind cache and depth-40 tests pass; new API names test
  failed before repair and now passes.
- PRAGMA regressions 74–78 and API tests fail before their pending fixes.
- Pending: PRAGMAs, parameters, parser calibration and complete final validation.

## API differential repair — group 5: PRAGMA/API semantics

PRAGMA assignment forms share SQLite's token-text integer/boolean conversion.
Schema-cookie writes reload the catalog; recursive_triggers is connection state
and REPLACE fires DELETE programs in constraint order, with key-only rechecks.
Empty main/temp pagers accept valid page sizes without changing storage code.
Integrity arguments select limits or table/index scope; schema-table aliases
have five typed columns and REINDEX is a no-op. Only database-reading PRAGMAs
retain active-reader locks.

- All seven in-scope PRAGMA/schema-table repros agree (exit 1).
- Current overall repro summary: `verify-all: 3 confirmed, 13 not reproduced`
  (parameters, parser depth, and the excluded journal-mode finding remain).
- Seven new API tests pass in debug, including reopen/header bytes, unfinished
  readers, retained statements, partial integrity checks and trigger stack safety.
- SQL 74–79 each pass difftest; tests were observed failing before their fixes.
- C-API header-token matrix: exact agreement. SQLite's CLI enables defensive
  mode and ignores schema_version assignments, so that write matrix is API-only.
- Known divergence retained by request: trigger recursion limit 64, versus O2's
  1000; the message stays `too many levels of trigger recursion`.
- Pending: parameters, parser calibration, final campaigns and all gates.

## API differential repair — group 6: parameter syntax

The expression parser rejects `#` followed by an ASCII digit with parse.y's
`near "<token>": syntax error`; Unicode/non-digit hash names remain bindable.

- New API parameter test and SQL 80 failed before repair and now pass.
- Hash-parameter repro: same output / exit 1.
- Pending: parser calibration and complete final validation.

## API differential repair — group 7: parser boundary audit

Exact LALR stack accounting was not established across surrounding statement,
list and expression productions. O2 permits 93 nested parentheses after SELECT,
95 under VALUES, 92 in WHERE and 90 in INSERT VALUES. Applying only standalone
SELECT weights would reject valid O2 statements. Per the requested fallback,
the existing permissive guard remains; the nesting-depth repro still differs.
Details and measured boundaries: target/tmp/review-api/results/parser-calibration.md.

- Debug nesting tests: 3 passed in 0.10 s, including every deepest accepted Mica
  shape (98 parentheses/CASE/functions, 49 scalar/EXISTS/IN/FROM subqueries),
  the next rejected depth, hostile depth 1200, depth-40 performance and views.
- No trigger-depth increase or parser-test weakening.
- Final INSERT neighbour audit found matching GROUP/ORDER and NOT INDEXED rowid
  scans must yield before the next projection; regression tests added to SQL 72.
- Pending: final case-level campaigns and all required verification gates.

## API differential repair — final audit follow-ups

The campaign found unopened TEMP must adopt the latest page-size request, even
when main already has pages. TEMP now records its first use like
sqlite3OpenTempDatabase; explicit TEMP PRAGMAs, schema reads and TEMP DDL freeze
that choice. Schema metadata alone follows O2's distinct opening behaviour.
The new API matrix covers invalid requests and first-use neighbours; SQL 81
covers the visible main/TEMP sequence.

The debug gate caught excessive stack use after adding grouped INSERT ordering.
Moving the expression comparison to a helper removed that extra recursive-frame
cost. The unchanged deepest-boundary tests again pass on the default test stack.

- API PRAGMA tests: 8 passed; nesting tests: 3 passed in 0.05 s.
- Extended SQL 72 passes; the 30-case INSERT neighbour matrix is being rechecked.
- Initial after-campaign run: no formerly equal case became unequal. Two remaining
  page-size inheritance cases prompted the TEMP follow-up above.
- All final gates/campaigns are being rerun after these follow-ups.

## API differential repair — final verification

TEMP rollback also checks catalog-rowid identity before preserving an old
trigger binding: a dropped/recreated trigger with identical name and SQL is not
the surviving entry. The extended SQL 71 failed before this check and now passes.

- Repros: `verify-all: 2 confirmed, 14 not reproduced`. Only the excluded journal
  mode and retained exact-parser-stack finding remain. Journal repro output is
  byte-identical to its before snapshot.
- `scripts/verify.sh`: all gates passed. Workspace tests: 179 passed, 0 failed,
  4 existing ignored. rustfmt, Clippy, std-only/unsafe checks, wasm and static
  scenario checks all passed on the final source.
- Differential suites: `81 scripts, 81 passed, 0 failed`; `12 scripts, 12 passed,
  0 failed`; `8 scripts, 8 passed, 0 failed`; `3 scripts, 3 passed, 0 failed`.
- Release foreign tests: 2 passed; release storage_review: 5 passed, including
  the recovered-page-size regression. The existing bind metadata reuse remains.
- Full SLT: 622 files (622 clean, 0 crashed or timed out), 5939879 records run,
  5939879 passed (100.00%), 0 failed, 1480844 skipped, 201 s.
- Campaign equal/total before → after: API 276/276 → 276/276; API-extra 451/456
  → 456/456; gap 70/99 → 85/99; gap2 32/36 → 34/36; limits 38/56 → 49/56;
  DDL 70/73 → 72/73; followup 26/44 → 43/44. Total 963/1040 → 1015/1040.
  No normalized or exact-match regression. All 25 remaining cases are explained
  individually in target/tmp/review-api/results/campaign-audit.md.
- Additional INSERT timing matrix: 30/30 exact matches. Deepest accepted debug
  nesting remains safe, without changing thread stack sizes or parser limits.

Known limits: exact LALR stack accounting remains deferred under the requested
fallback; trigger depth stays 64; journal modes remain excluded. ALTER ADD and
CTE remain unsupported. Implementing the requested ALTER boundary conflicts
with the unchanged parser exclusion test (front_end.rs:61), so no ALTER support
or contract/test weakening was introduced. Other residual cases cover existing
unsupported PRAGMAs/generated columns, ordered partial-error timing and
unordered INSERT source rowid permutations; their Mica outputs are unchanged.

Final review: parser/API diagnostics, evaluator/catalog state and VFS-backed
pager responsibilities remain separated; no storage interface or dependency
changes. All changes stay within the assigned project scope. Temporary repro
databases were cleaned by the harness; reproducible evidence and build outputs
are retained. No commits were made.

## Robustness repair — group 1: schema loading

Independent fresh-context plan review completed. Catalog loading now follows
sqlite3InitCallback/corruptSchema and sqlite3CheckObjectName: CREATE SQL defines
object kind, names are checked case-insensitively, automatic indexes resolve by
constraint name regardless of their raw type/table columns, and invalid roots,
orphans, syntax and initialization errors poison the entire schema. Raw schema
rows remain unchanged. A schema-only parser validates unsupported clauses while
retaining opaque catalog entries; normal parser exclusions remain unchanged.
Structure checks precede capability checks. No storage changes in this group.

- Baseline repros: `verify-all: 14 confirmed, 0 not reproduced`; exact excluded
  outputs saved under target/tmp/review-robust/results/before-*.txt.
- Tests-first schema suite: six initial failures; added malformed-opaque and
  trigger-owner tests also failed before their fixes. Final schema tests: 10/10.
- Engine tests: 42 passed / 0 failed. Existing SQL parser tests pass.
- Three schema repros: `RESULT: NOT REPRODUCED` (exit 1), with O2 messages/codes.
- Release foreign suite: 2 passed, including the unchanged 30 fixture cases.
- Smoke baseline: 800 damaged files, 6000 SQL inputs; 0 engine panics, aborts,
  timeouts or read-only file changes. Exact file matches 270/800 -> 526/800 after
  schema fixes, with no formerly equal case becoming unequal. SQL outcome-class
  differences remain 194/6000 at this stage. Raw results retained in results/.
- Confirmed valid parser rejection kept opaque: stored VIEW/TRIGGER and DEFAULT
  expressions containing 0x10000000000000000 (O2 defers bytecode validation).
- Oracle clarification: sqlite3GetUInt32 accepts exactly 4294967296 as root 0;
  tests preserve that boundary, unlike the review prompt's strict-u32 shorthand.
- Pending: record size, root kind, evaluator complexity, headers, final gates.

## Robustness repair — group 2: record length

OP_MakeRecord's preflight computes payload, serial-type varints and self-sized
header without encoding a record. INSERT/UPDATE, schema rows and index keys
(including rowid, CREATE INDEX and REINDEX backfill) reject totals above
1,000,000,000 bytes with SQLITE_TOOBIG. The storage codec remains unchanged.

- Tests-first shared-value INSERT/UPDATE and repeated-index tests aborted during
  oversized allocation before the fix; both now return code 18 without encoding.
- Record integration: 3 passed, including failed CREATE INDEX schema rollback.
  Two unit tests cover integer/header widths, exact length and rowid boundaries.
- Original large-record repro: `RESULT: NOT REPRODUCED` (exit 1). Under the 4 GB
  cap Mica returns `string or blob too big (18)`, peak RSS 1910 MB (O2 7 MB).
  The accepted 300 MB value still succeeds; Mica's existing copy overhead remains.
- Release CLI and API driver rebuilt. No storage/type changes in this group.
- Pending: root kind, evaluator complexity, headers and final gates.

## Robustness repair — group 3: root b-tree kind

The engine translates storage's cursor-kind, index-KeySpec and index-max-rowid
Misuse errors to SQLITE_CORRUPT / `database disk image is malformed`, matching
moveToRoot/moveToChild. The storage API and its Misuse contract are unchanged.

- Root-kind regression failed with code 21 before the fix, now passes for table
  roots on indexes, index roots on tables, and conflicting shared-index layouts.
  The shared-layout O2 comparison uses UPDATE (OP_IdxDelete detects the damage;
  some plain covering reads can still return rows from the wrong index in O2).
- Root-kind repro: `RESULT: NOT REPRODUCED` (exit 1); both API drivers return 11.
- Release CLI and API driver rebuilt.
- Pending: evaluator complexity, header/format/encoding/one-byte rules, final gates.

## Robustness repair — group 4: evaluator complexity

Heap frames retain each node's dependency list and advance a child/CASE cursor;
node results use a hash map. CASE, COALESCE and IIF evaluate only the selected
path. sqlite3FindInIndex's small/nonconstant list path now short-circuits matches,
while larger constant lists evaluate their RHS before their LHS.

- Tests-first 100000-value IN exceeded a 10-second debug timeout; SQL 82 failed
  before repair on IN short-circuit/error ordering. Both now pass.
- Complexity tests: 2 passed. Release IN 210.5 ms; 10000-branch CASE 34.5 ms
  (simple), 26.7 ms (searched). Debug: 1.53 s / 265 ms / 198 ms respectively.
- Existing deepest accepted nesting: 3 passed, unchanged stack/parser limits.
- `difftest: 1 scripts, 1 passed, 0 failed` (82_evaluator_order.sql).
- In-list repro: `RESULT: NOT REPRODUCED` (exit 1). 4000/8000/16000 constants:
  0.01/0.02/0.03 s; 1500/3000 rows: 0.08/0.28 s. CASE 4000/8000: 0.01/0.03 s.
- Release CLI and API driver rebuilt. Pending: final header group and all gates.

## Robustness repair — group 5: headers and empty files

sqlite3InitOne's effective schema format (low byte, zero -> 1) rejects formats
above 4 before loading the catalog; encoding uses its low two bits with zero
as UTF-8. Raw user/schema cookie PRAGMAs keep their independent header access.
lockBtree's read version accepts 0..2 and rejects newer formats; writes check
the recovered page's write version before any mutation, including BEGIN modes.
The only storage source change is that read-version check. The engine wrapper
maps one-byte main databases to empty files (unixFileSize, ticket #3260).

- Tests-first: four engine header tests and one storage test failed before fixes.
- After: header 4 passed, storage version 1 passed, API PRAGMA 8 passed, TEMP 2
  passed. Cookie writes on unsupported formats agree with the non-defensive O2 API.
- Release shell and API driver rebuilt. All four header repros no longer reproduce.
- `verify-all: 4 confirmed, 10 not reproduced`; only the four excluded findings
  remain. Final gates and exact excluded-output comparison are pending.
- Same smoke inputs: 800 damaged files and 6000 SQL inputs, no panic/abort/timeout
  or read-only file changes. File-level matches 270 -> 536, SQL differences remain
  the same 194. Statement-level audit found one early index-kind validation
  regression (three otherwise-readable SELECTs); follow-up and recheck pending.

## Robustness repair — final regression audit

The statement-level smoke audit caught eager physical index-kind validation
blocking schema/table reads which O2 permits. Diagnostic KeySpec priming now
defers kind/layout errors until actual access; INDEXED BY opens its requested
root at execution even when the conservative candidate path falls back to a
scan. The extended root-kind test failed before this correction and now passes.
Existing SQL 44 also caught normal-parser WINDOW error precedence changing;
the added grammar path is now limited to schema parsing, restoring that test.

- Robust schema: 11 passed. Final release shell, SLT and API driver rebuilt.
- `verify-all: 4 confirmed, 10 not reproduced`. All four excluded outputs are
  unchanged (only the OS process IDs vary in the non-UTF-8 argument panic).
- `scripts/verify.sh`: all gates passed; 202 passed, 0 failed, 4 existing ignored.
  Final run uses RUST_TEST_THREADS=1 after two runs hit the unchanged CLI test
  helper's BrokenPipe while writing stdin to an already-exited child. No CLI
  code/test modification or skipped check; the isolated test and full rerun pass.
- Differential: 82/82 SQL, 12/12 holdout, 8/8 holdout2, 3/3 holdout3 passed.
- Release foreign: 2 passed (30 fixtures unchanged); storage_review: 5 passed.
- Final fixed-input smoke: 800 damaged files / 4000 statements plus 6000 SQL
  inputs; 0 engine panics, aborts, timeouts or read-only file changes before/after.
  Exact file matches 270/800 -> 536/800; 1312 additional statement matches,
  no formerly equal file or statement became unequal. SQL outcome differences
  remain the identical 194 (193 accept/reject, 1 error class), with no events.
- Damaged-file Mica classes before -> after: OK 1981 -> 1346, CORRUPT 1445 ->
  2421, NOTADB 230 -> 195, MISUSE 202 -> 8, ERROR 142 -> 30. Remaining MISUSE
  cases are unchanged `no such tree` diagnostics, outside the kind-mismatch fix.
- Pending only the full 622-file SLT run; final evidence is in
  target/tmp/review-robust/results. No git/network, dependencies or commits.

## Robustness repair — complete

- Full SLT: `622 files (622 clean, 0 crashed or timed out), 5939879 records run,
  5939879 passed (100.00%), 0 failed, 1480844 skipped, 155 s`.
- All requested final checks passed on the final source. The 23 additional Rust
  tests and SQL 82 preserve the original tests/contracts/oracles unchanged.
- Final review: parser syntax/capability handling, catalog/evaluator behaviour,
  and VFS/pager boundaries remain separate. Engine code stays safe, std-only and
  wasm-buildable; storage source changes are limited to the authorized header
  version check. There are no new unverified semantic assumptions.
- Evidence and fixed smoke inputs remain under target/tmp/review-robust/results;
  ad-hoc probe databases and campaign working directories are cleaned. No active
  test processes remain, and no commits were made.

Remaining divergences are the four explicitly excluded CLI/integrity findings,
the unchanged 194 SQL smoke differences (mostly unsupported syntax/features),
and other pre-existing damaged-file differences, including eight `no such tree`
MISUSE outcomes. Exact damaged-file parity is 536/800, not complete parity.
Large-value copying still peaks at about 1.9 GB in the one-billion-byte repro,
although it now returns TOOBIG under the required 4 GB cap. Follow-up work should
retain the separate CLI/logical-integrity ownership and address unsupported SQL,
missing-tree diagnostics and large-value copying independently.

## Job L single-table scans — step 1: tests and baseline

Plan: add a pull-based record cursor, keep collecting `read_records` and DML
snapshots intact, and feed the existing SELECT filter/projection/aggregate pipeline
for one-table cores without GROUP BY/DISTINCT/ordered or DISTINCT aggregates.
Indexed candidates and order caches remain on their existing paths. The B-tree
contract permits independent cursors on the same tree, including nested subqueries.
Windows are already rejected by the parser. Task difficulty: baseline/tests medium,
record cursor medium, executor integration high, verification medium.

Added SQL regressions 90–92 and an isolated-process engine memory bound covering
count, filtered aggregates, sparse full rows and narrow projection (32,768 wide
rows). Tests are being run against the unchanged release engine first.
Release baseline and million-row O2 fixture are in `target/tmp/scan/`.
`/usr/bin/time` is absent; Linux wait4 ru_maxrss plus monotonic elapsed time is the
available measurement substitute (no network/install or writes outside JOB).
Independent plan review pending. Remaining: red test, implementation, all gates,
RSS/time comparison, corpus and 25 SQL-review repros. No commits or scope exceptions.

## Job L single-table scans — step 2: cursor integration

Tests-first results: all four isolated memory cases failed on the old engine
(52,800–54,464 KiB extra peak RSS, limit 24 MiB). A second-leaf corruption test
also failed on `LIMIT 1`; short-record/default expansion passed. SQL aggregate
and subquery/fallback scripts passed; the new sorted-LIMIT projection-error case
exposed a pre-existing O2 mismatch, under investigation without dropping the test.
Baseline corpus: 622 clean, 5,939,879 passed, 0 failed, 1,480,844 skipped;
166.591 s wall, 615.568 s user, 4.225 s system.
Baseline million-row queries (three runs, median wall / max RSS KiB):
count 0.422165 / 240640; filtered aggregates 0.839096 / 240640;
selective full rows 0.830002 / 240640. Outputs agree with O2.

Independent fresh-context review accepted the plan. Incorporated value-owned
cursor/encoding/payload/EOF state, no next-row prefetch, real-table lookup,
access/cache precedence and safe-local-before-lazy-filter ordering. Added main/temp
correlations and short-record/late-page corruption tests. Existing broad rowid
ranges and index equality candidates can still materialize O(N) rows; this boundary
is explicit rather than claiming every single-table access path is bounded.

Implemented `catalog::RecordCursor` with the original `read_records` collecting
wrapper and SELECT-only `SourceRows::Table`. Plain aggregates reuse existing states;
rows are projected before retention. DML and its subqueries remain excluded through
`read_only`. Focused tests running; full final validation still pending.

## Job L single-table scans — step 3: focused verification

- New memory and cursor tests now pass (3 engine tests); the second-leaf fixture
  independently matches O2: LIMIT 0 yields nothing, LIMIT 1 yields row 1, a full
  scan yields row 1 then CORRUPT. This corrects the old eager-read error boundary.
- `difftest -k 9 tests/sql`: 12 scripts passed, including new 90–93.
- Baseline SQL review: 17 agree / 8 differ, logs preserved under `target/tmp/scan`.
- The new regression exposed an existing projection-error mismatch with a complete
  ORDER BY/LIMIT sorter. Independent review confirmed SQLite skips projection for
  noncompetitive entries before insertion (`sqlite3.c:142530–142556`). Added a
  separate immutable LIMIT+OFFSET capacity and stable bounded heap, conservatively
  limited to top-level simple read-only ungrouped queries, unindexed/NOT INDEXED
  actual tables, and plain local-column keys excluding rowid/IPK. Indexed/partial
  sorts, compounds, derived queries and fallible keys keep their original path.
  Every admitted row still evaluates immediately; ties, OFFSET, overflow and
  early errors are tested. SQL 93 failed against the baseline before this fix.
- Full `scripts/verify.sh` is running; remaining: final independent audit,
  complete difftests, release foreign/storage_review, RSS/time and full corpus.

Final independent audit found that a WHERE equality/IS NULL can satisfy a sort
prefix even without an index. Added both reproductions to SQL 93 first (current
Mica incorrectly returned a row; O2 errored), then excluded WHERE from the optional
deferred-projection sorter. The scan/filter optimization itself is unchanged.
No other cursor/DML/evaluation-order findings were reported. Final builds/gates
must use this additional conservative guard.

The first full gates run caught a default-stack overflow in the existing 49-level
nested IN test. A debugger localized it to recursive projection evaluation through
iterator adapter frames. Replaced that projection map/collect with an equivalent
ordered loop (same values/errors), avoiding those frames. No test or stack limit
was changed. The unchanged nesting suite is being rerun before full gates resume.

The unchanged nesting suite passes after the projection loop fix (3/3, 0.05 s).
A subsequent full gates run passed engine tests but hit a transient `Busy` opening
an OS-VFS recovery fixture in the unrelated `mica-vfs-os --test storage` suite.
That suite exercises storage directly, without the engine. Its files and code are
unchanged; rerunning it intact before repeating all gates. Final runs use at most
four build/test workers and all original tests, including the existing ignored set.

## Job L single-table scans — step 4: final differential results

- Full difftests: SQL 86/86 (82 existing + 4 new), holdout 12/12,
  holdout2 8/8, holdout3 3/3. No failures.
- Release `mica-cli --test foreign`: 2 passed; `--test storage_review`:
  11 passed. Neither test suite was changed.
- The complete OS-VFS storage suite passed unchanged on retry: 6 passed,
  0 failed, 2 existing ignored. A complete verify.sh rerun is still required.
- Final release built; million-row measurements and full corpus are running.
  Remaining: measurement totals, verify.sh all gates and final SQL-review audit.

Million-row O2 fixture (41,308,160 bytes), three release processes per query;
median elapsed seconds and maximum RSS KiB from Linux wait4:

| Query | Before seconds | After seconds | Before KiB | After KiB |
| --- | ---: | ---: | ---: | ---: |
| `SELECT count(*) FROM t` | 0.422165 | 0.302919 | 240640 | 14336 |
| `SELECT sum(b), max(c) FROM t WHERE b<10` | 0.839096 | 0.704063 | 240640 | 14336 |
| `SELECT * FROM t WHERE b=7` | 0.830002 | 0.704828 | 240640 | 14336 |

Every measured output exactly equals pinned O2, including all 1,000 selected rows.
Peak memory is 14 MiB versus 235 MiB. No measured query slowed down. `/usr/bin/time`
is not installed, so its literal `-v` invocation could not be completed under the
no-network/no-outside-JOB-write constraint; wait4 measures the same kernel peak-RSS
counter, with monotonic wall time and user/system CPU recorded in JSON.

Final corpus: `slt: 622 files (622 clean, 0 crashed or timed out), 5939879
records run, 5939879 passed (100.00%), 0 failed, 1480844 skipped, 152 s`.
Measured wall time improved 166.591 → 152.034 s; user CPU 615.568 → 564.428 s.
Final SQL-review loop: 17 agree / 8 differ. All eight excluded Mica stdout,
stderr and exit statuses are byte-for-byte unchanged from baseline:
limit-evaluates-rows-past-limit; minmax-scans-all-rows;
o2-quirk-index-probe-affinity-leak; o2-quirk-not-in-desc-index-null;
o2-quirk-orderby-equality-term-dropped; o2-quirk-partial-statement-effects;
o2-quirk-pushdown-compound-affinity; o2-quirk-replace-empty-pattern.

Remaining limitation: existing rowid/index candidate vectors and index-order
caches still materialize. Joins, GROUP BY, DISTINCT, ordered/DISTINCT aggregates,
schema/derived sources and all write-statement sources keep their prior paths;
an eligible SELECT inside a subquery/view can stream independently. Query results
remain buffered by the Statement API; sorts and group_concat retain necessary
output/state. Windows remain unsupported. No arbitrary memory bound is claimed
for those cases. The optional deferred sorter handles only its proven complete-sort
subset; all other ordering/error behavior retains the existing path.

Final convention review: table record decoding stays in catalog; predicate,
projection and aggregation stay in the existing executor; no storage/API/parser
or DML implementation changed. The two independent-review refinements and the
unchanged nesting test's stack fix are incorporated. No unresolved assumptions,
new dependencies, unsafe, network, git or commits. Nine changed files are within
the assigned write scope. Integrator follow-up: review the change and update the
executor description in the integrator-owned `docs/ARCHITECTURE.md`.
Final all-gates result and cleanup are pending below.

## Job L single-table scans — complete

- `scripts/verify.sh`: all gates passed, including rustfmt, Clippy, engine rules,
  wasm32-unknown-unknown and scenario checks. The final run used
  `RUST_TEST_THREADS=1` after the unrelated OS-VFS lock flake; no tests were
  weakened, filtered, skipped or changed to make that rerun pass.
- `cargo test --workspace --locked` (inside verify): 224 passed, 0 failed,
  4 existing ignored (baseline 221 + 3 new engine tests).
- Difftest: SQL 86/86; holdout 12/12; holdout2 8/8; holdout3 3/3.
- Release foreign: 2 passed. Release storage_review: 11 passed.
- Full corpus: 622 clean, 5,939,879 passed, 0 failed; 152.034 s versus
  166.591 s baseline. All three million-row queries use 14 MiB peak RSS and
  run faster than baseline, with exact O2 output (table above).
- SQL review: 17 agree / 8 differ; all eight expected differences unchanged.

Modified: `src/query.rs`, `src/catalog.rs` (streaming read_records only), this file.
Created: `tests/scan_cursor.rs`, `tests/scan_memory.rs`, and repository SQL scripts
`tests/sql/90_scan_aggregates.sql`, `91_scan_errors_limits.sql`,
`92_scan_subqueries_fallbacks.sql`, `93_scan_sort_limit.sql`.
Paths beginning `src/` or naming Rust tests are relative to `crates/mica-engine`.

Cleanup complete: temporary benchmark databases, baseline binary copies, and
standalone diagnostic probes were deleted. Measurement scripts/JSON, negative
controls, corpus summaries and final verification logs remain in `target/tmp/scan`.
All test processes have finished. No commits. Only the documented unavailable
`/usr/bin/time -v` command was substituted, using the same kernel RSS counter.
## Job M — UPDATE/DELETE candidate access paths

Real-table UPDATE/DELETE now pass their WHERE predicate, alias and index directive
to the existing `join_candidates` path, following `sqlite3WhereBegin` in
`sqlite3DeleteFrom`/`sqlite3Update` (sqlite3.c:127339,152750). Rowid equality/ranges
and index equality narrow candidates before the unchanged complete predicate
check and two-pass writer. Candidate order remains ascending rowid; views retain
their materialized INSTEAD OF trigger path. No access/query/evaluator/binder files
were modified, and probes that do not apply retain the table-scan fallback.

- Tests first: the counted-VFS regression failed at 1,100 reads for a single-row
  UPDATE; all 20 rowid/range/index/missing-key UPDATE/DELETE cases now stay below
  150 reads with the clean-page cache disabled.
- SQL 95 covers aliases, main/temp qualification, rowid shadowing, numeric/text/
  NULL/blob bounds, collations and partial/expression-index fallback. SQL 96 covers
  descending/composite-index order, trigger counters, later-row deletion/mutation,
  inserted candidates, rowid/key updates and view triggers. Both preserve O2 output.
- SQL 97 failed before the change on unnecessary integer overflow in unselected
  rows. It now agrees with O2 on probe/residual errors, ABORT/FAIL writes, trigger
  rollback and transaction rollback. All three scripts pass file/in-memory/O2
  integrity/cross-read difftests. The initial SQL fixtures used unsupported SQL
  SAVEPOINT syntax; corrected to supported BEGIN/ROLLBACK before implementation
  (pager savepoint behavior is independently covered by storage tests).
- Independent review confirmed two-pass ordering and reuse of existing functions.
  Explicit index names are validated before invoking the probe helper so a missing
  name does not manufacture CORRUPT; prepare-time directive validation remains in
  the separately owned statement layer's scope.
- Evidence: target/tmp/job-m/logs/C-*; full final checks and repro timings follow.

## Job M — final verification checkpoint

- `scripts/verify.sh`: all gates passed in 228.322 s; workspace **229 passed /
  0 failed / 4 existing ignored**, including wasm32, format and Clippy gates.
- Difftests: **85/85**, **12/12**, **8/8**, **3/3**, zero differences.
- Release CLI: foreign **2**, storage_review **11**, shell **11**, all passed.
- Individual A/B/C repros all exit 1 (not reproduced). C's 40k-row workload:
  9.7523 s / 14.0 MiB before → 0.0596 s / 12.9 MiB after; O2 0.0182 s.
- Review `harness/verify-all.sh`: **6 confirmed, 2 not reproduced**. A and C
  are fixed. The archive has eight performance findings; B is a separate CLI
  issue, hence six remaining performance findings rather than the prompt's five.
- Remaining directive limitation: an unknown DML INDEXED BY name now returns
  ERROR and preserves rows, but at execution rather than O2's prepare phase.
  Exact phase validation requires the frozen statement.rs owner; scope evidence
  is retained in `target/tmp/job-m/logs/index-directive-scope.txt`.
- Full 622-file corpus is running with four jobs; all protected file hashes match
  the starting tree. Detailed results: `target/tmp/job-m/RESULTS.md`.

Final corpus: **622 files clean, 5,939,879/5,939,879 records passed, 0 failed,
0 crashes/timeouts, 1,480,844 existing skipped, 188 s** (`--jobs 4`).
All requested checks are complete; final report and command summaries are in
`target/tmp/job-m/RESULTS.md` and `verification-summary.txt`. Temporary review
spec/source snapshots/baseline executable removed; reproducible evidence retained.
## Job K — logical integrity checks

The new pragma-local checker streams row records, evaluates NOT NULL, affinity,
STRICT and CHECK rules, and probes complete index keys (including automatic,
partial and expression indexes). It checks exact collated values, uniqueness,
rowid placement and entry counts, preserving SQLite's row ordinals, table hash
order, index order and error budget. Main/TEMP and named-table checks share the
same implementation. Existing engine query/evaluation modules are unchanged.

- Tests first: three logical regression tests returned `ok` before the changes;
  they now pass. The malformed-record diagnostic also passes.
- Pinned O2 conflict resolved: quick_check DOES check CHECK constraints in 3.45.1
  (sqlite3.c:139699-139721). The new test pins both pragmas to that behavior.
- Independent fresh-context review incorporated full-key probes, opaque physical
  index records, partial-check streaming, multiline structural error budgeting,
  preservation of earlier rows on errors, and SQLite hash/index traversal order.
- Initial foreign/damage differential: 32/140 matching outcomes before, 135/140
  after. The five remaining outcomes all stem from eager freelist rejection in
  TxnPager::open, outside the assigned write scope. A concrete scope-extension
  proposal is in target/tmp/review-robust/job-k/freelist-scope-proposal.patch.

## Job K — physical false positives

Physical integrity now walks pages without materializing a table or decoding
index payloads as rowid-index records. It accounts for auto-vacuum pointer maps,
checks their references, and checks header/freelist counts in SQLite order.
The logical layer handles WITHOUT ROWID primary/secondary layouts and UTF-16
collations. Eager diagnostic KeySpec priming is no longer needed during catalog
loading. Partial checks use the same streaming walk and exclude unrelated pages.

- O2-built FULL/INCREMENTAL auto-vacuum fixtures at 512/4096/65536-byte pages,
  WITHOUT ROWID including overflow and secondary indexes, and UTF-8/UTF-16le/
  UTF-16be index fixtures all return O2's `ok` in full/quick/partial checks.
- Storage test suite passes. Working evidence: job-k/integrity-progress.log.
- Record memory is bounded by current records and cursor paths; the physical
  checker additionally keeps SQLite's page-reference bitmap.
- Full verification, damaged smoke rerun and timing are pending.

## Job K — missing-tree errors

The engine maps only storage MISUSE `no such tree` to CORRUPT with SQLite's
`database disk image is malformed` message (moveToRoot). Storage's misuse
contract and other cursor-lifetime errors remain unchanged.

- Tests first: the damaged missing-autoindex fixture failed with MISUSE/21 before
  this mapping, then passed with CORRUPT/11. Malformed row payloads separately
  return OP_Column's terminal integrity diagnostic, as measured against O2.
- The corresponding regression passes; the full fixed-file smoke is pending.

## Job K — neighbouring rules and first smoke audit

New fixtures pin short/extra records, ignored IPK-only payloads, reserved NULL
serials, NaN type tags, STRICT/virtual/stored generated columns, duplicate keys,
rowid trailers, table hash reordering and combined structural/logical budgets.
Logical cursors now perform SQLite's header-only page initialization separately
from physical coverage checking, so a reported content-offset defect does not
itself create a second cursor error. Ordinary storage cursors stay unchanged.

- Extended differential before the cursor refinements: 217/222 exact outcomes;
  all five remaining were the pending freelist constructor scope extension.
- Three new MemoryVfs format tests pass across UTF encodings, WITHOUT ROWID,
  auto-vacuum modes and page sizes; storage suite: 73 passed.
- First fixed-file smoke: exact integrity outcomes 582/800 -> 662/800,
  full file transcripts 536/800 -> 643/800; MISUSE 8 -> 0; no panics, timeouts,
  aborts or read-only modifications. Further per-statement audit is in progress.
- 100000 rows / two indexes: integrity 0.986 s, quick 0.169 s; duplicate-heavy
  integrity 0.493 s, quick 0.087 s. RSS recorded 11264 KiB at 25000, 50000 and
  100000 rows. Timings will be repeated on final sources.
- An existing api_pragmas partial-check test contradicts O2: a malformed selected
  root emits a physical diagnostic then CORRUPT. The test expects successful
  completion. Exact O2 evidence and a stronger assertion proposal are under
  job-k/partial-test-oracle-*. Scope approval for that correction is pending.

## Job K — final validation; acceptance blocked by write scope

The two requested integrity repros no longer reproduce, and verify-all reports
0 confirmed / 14 not reproduced. A new O2-pinned TEMP regression also fixes
schema hash ordering after rehashing (sqlite_temp_master participates).

- Final SQL difftest: 83/83, 12/12, 8/8, 3/3; release foreign 2/2 and
  storage_review 11/11. Full SLT: 622 clean files, 5939879 records passed,
  zero failures/crashes/timeouts, 1480844 skipped, 154 seconds.
- rustfmt/clippy, wasm32 engine builds, dependency/unsafe checks and scenario
  checks pass. scripts/verify.sh stops at the existing partial-check test.
  Full workspace --no-fail-fast: 231 passed, 2 failed, 4 ignored.
- The failures are (1) a new freelist-count regression blocked by eager
  TxnPager::open validation, and (2) an existing partial-check test expecting
  success where O2 returns a diagnostic followed by CORRUPT. Exact evidence and
  concrete unapplied patches are in job-k. Both changes require exceptions to
  the task's explicit write scope; approval remains pending. No tests were
  weakened, skipped or removed.
- Final focused differential: 217/222 exact (all five remaining are freelist
  opening). Additional multiple-pointer-map / valid 150-page freelist fixtures
  match O2 in 8/8 checks without modifying files.
- Fixed 800-file smoke: integrity exact 582 -> 726, full transcripts 536 -> 669,
  MISUSE outcomes 8 -> 0. All eight former MISUSE results exactly match O2.
  No panics, timeouts, aborts or read-only file modifications.
- One ordinary-query regression is explicitly recorded: case 438 statement 4,
  SELECT * FROM t WHERE a=1, now returns zero rows instead of O2's CORRUPT after
  eager index priming was removed. The ordinary query path is excluded from this
  job. Another 74 integrity outcomes still differ; this is not complete parity.
- Final 100000-row/two-index timing: integrity 0.5104 s, quick 0.0852 s;
  duplicate-heavy integrity 0.4914 s, quick 0.0884 s. Reported RSS 12288 KiB at
  25000/50000/100000 rows. Full-key probes are O(N log N), as in SQLite, with
  near-linear measured scaling; quick scans are linear. Record working storage
  is bounded, but physical accounting also needs one bit per database page.
  Literal O(N) full checking / record-only total memory are not claimed.

Detailed final report, source hashes, all command outcomes, smoke audits and
unapplied scope patches: target/tmp/review-robust/job-k/final-report.md.
Ad-hoc database copies were cleaned; original review inputs, baseline binaries
and evidence were retained. All validation processes finished. No git/network,
commits, dependencies, frozen-trait changes or excluded source edits were used.
