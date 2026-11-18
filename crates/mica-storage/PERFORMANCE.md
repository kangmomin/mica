Storage cursor and leaf-edit performance
=======================================

All five requested storage targets passed on this shared host with Rust 1.92.0.
The original implementation was measured before production edits and preserved
under the job's target directory for subsequent matched measurements. The table
shows medians of three alternating before/after trials of the same ignored test,
compiled with opt-level=3, codegen-units=1 and thin LTO against each implementation.

[Assumption] Workloads reuse the existing benchmark's 50-byte table payload and
49-byte text index key (`key-{rowid:045}`). MemoryVfs, 4096-byte pages, 100,000
entries, shuffle seed 123, and one open write transaction per workload are used.
Insert timing includes only the table_insert loop; commit is not timed. Table
scans read rowid and payload; random seeks read payload; index scans read keys.

| Workload, 100,000 entries/operations | Before ms | After ms | Target ms |
| --- | ---: | ---: | ---: |
| Forward table scan | 11560.649 | 14.073 | 30 |
| Random seek_rowid + payload | 5818.652 | 98.945 | 150 |
| Sequential table_insert | 5747.414 | 346.178 | 400 |
| Random table_insert | 2891.738 | 334.066 | 700 |
| Forward index scan | 3376.374 | 20.374 | 60 |

The initial pre-edit measurement was respectively 10480.095, 4024.067,
5289.257, 2676.686 and 3361.783 ms. Shared-host timing varies; the same
benchmark also passes when built and run through Cargo's release profile:

```sh
export CARGO_TARGET_DIR="/workspace/best of opus 5.5-wt/job-s3/target"
export TMPDIR="$CARGO_TARGET_DIR/tmp"
CARGO_NET_OFFLINE=true cargo test --release -p mica-vfs-os --test performance -j 4 -- --ignored --nocapture --test-threads=1
```

The fixed engine snapshot was measured with the release mica-slt binary:

| Corpus file under .oracles/sqllogictest/test/ | Before seconds | After seconds | After result |
| --- | ---: | ---: | --- |
| index/commute/1000/slt_good_0.test | >600 (timeout) | 112.919 | 4741 passed, 0 failed/skipped |
| select3.test | 9.844 | 1.719 | 3351 passed, 0 failed/skipped |

Page validation fix (follow-up job)
-----------------------------------

The first version of the borrowed page views rejected valid pages: it treated any
run of four or more bytes that no cell or freeblock covers as "unlinked free
space". SQLite allows such runs. `pageFindSlot` (sqlite3.c:71843-71855) turns the
1-3 byte remainder of a reused freeblock into fragment bytes, which can end up
next to existing fragments; `checkTreePage` (sqlite3.c:81011-81049) only requires
that the total of uncovered bytes equals the fragment count in header byte 7. The
corpus caught it: after many DROP/CREATE cycles `index/delete/10/slt_good_1..3`
failed with `fragment accounting mismatch (11)` / `unlinked free space (11)` on
pages that SQLite's `integrity_check` accepts. `view.rs` and `page.rs` now apply
SQLite's rule; header bounds, freeblock order, minimum size and overlaps are still
checked. Tests: `view.rs` unit tests (coalescing, defragmentation, the empty-page
sentinel for 512-65536-byte pages, page 1, corrupt variants that must still fail)
and `mica-vfs-os/tests/page_validation.rs` (the ten-statement reproduction, the
corpus DDL replay, and seeded histories in both directions: pages written by Mica
checked by O2's `integrity_check` after every operation, pages written by O2 read
and modified by Mica). All 14 files under `index/delete/` pass again, and the ignored release
sweep (`cargo test --release -p mica-vfs-os --test page_validation -- --ignored`: 8 seeds x 3 page
geometries, 800 Mica and 400 SQLite operations each, O2's `integrity_check` after every operation)
passes in 1,474 s. Benchmark
re-run on the merged tree (same test, release profile, shared host):

| Workload, 100,000 entries/operations | ms | Target ms |
| --- | ---: | ---: |
| Forward table scan | 14.136 | 30 |
| Random seek_rowid + payload | 101.136 | 150 |
| Sequential table_insert | 345.163 | 400 |
| Random table_insert | 335.969 | 700 |
| Forward index scan | 20.155 | 60 |

Cursor and page design
----------------------

PagedCursor keeps its logical bookmark and a root-to-current path of page numbers,
cell/child slots and immutable page images. Index positions may name interior
records. next/prev traverse that path, including interior index records, without
re-searching while the pager generation is unchanged. The current decoded index
key is also cached. Cursor clones share immutable images and have independent paths.

A private Pager wrapper replaces an Rc generation identity before writes,
allocations, frees, begin/commit/rollback and rollback_to, including failing calls.
This covers other trees, page-1 metadata, overflow changes, and failed edit rollback.
The Rc token cannot wrap or suffer address reuse while an old cursor retains it.
Savepoint creation/release do not change page contents. Every explicit successful
insert clears that cursor's physical position even if the payload was unchanged
and no page write occurred. Database, transaction and tree-instance checks remain.

A generation mismatch restores reads with an equality seek without changing the
logical bookmark. Missing keys remain between entries; next/prev seek strictly
past the bookmark. EOF remains sticky. Collation-equivalent replacements return
the currently stored key bytes. Public Btree/Pager/Diagnostics APIs are unchanged.

Page views hold headers and PageRefs. Searches decode only visited records and
borrow local payloads. Structural cell-boundary, overlap, freeblock, fragment,
child-pointer and table-order validation still runs for unrecognized page images;
weak image identities memoize that validation without caching whole decoded trees.
Expired image proofs are pruned during cold reads. Root record/overflow validation
still happens when a previously unknown tree is opened. Full Nodes are materialized
only for balancing. Leaf edits update bytes and pointers, reuse/coalesce freeblocks,
and defragment when necessary; minimum cell size, 65536-byte offset sentinel,
page-1 header and reserved bytes are handled. SQLite source references are inline.

Files and verification
----------------------

Modified:
- src/paged_btree.rs: cursor restoration, positioning and cached access.
- src/paged_btree/incremental.rs: lazy mutation descent, borrowed payloads and rebalance fallback.
- src/paged_btree/page.rs: publish serialized page layouts to the validation cache.
- src/txn_pager.rs: construct immutable write images without an intermediate Vec copy.
- ../mica-vfs-os/tests/storage.rs: keep temporary database files under JOB/target/tmp.

Created:
- src/paged_btree/cursor.rs: generation tracking and physical traversal.
- src/paged_btree/view.rs: borrowed page/cell parsing and validation.
- src/paged_btree/leaf.rs: in-place leaf insert/delete/free-space editing.
- ../mica-vfs-os/tests/cursor_cache.rs: structural, no-op insert, collation replacement,
  and seeded differential tests (four trees, persistent cursors, nested savepoints,
  insert/delete, rollback and transaction boundaries; observations after every step).
- ../mica-vfs-os/tests/performance.rs: ignored release benchmark for all five workloads.
- PERFORMANCE.md: this report.

The structural regression failed before optimization with 18003 reads for a
310-page, 1500-row table. It now passes the bound of pages + 2 for forward and
reverse table/index scans, including rowid/payload/key/is_valid access, and verifies
correct scans across interleaved inserts. The leaf-edit regression also failed
before implementation because inserting a middle cell relocated its neighbor.
Additional tests exercise direct pager invalidation, rollback after an edit fails
following overflow allocation and page writes, and bounded retention on cold scans.

Passed:
- cargo test -p mica-storage -p mica-vfs-os (51 storage unit tests, 3 cursor tests,
  6 existing OS/oracle integration tests; benchmarks remain intentionally ignored).
- Full storage suites after cursor caching, lazy parsing, and leaf editing separately.
- Existing randomized ModelBtree and SQLite integrity/dbstat comparisons.
- cargo test -p mica-engine -p mica-cli (13 integration tests).
- cargo fmt --all -- --check.
- cargo clippy -p mica-storage -p mica-vfs-os --all-targets -- -D warnings.
- cargo build -p mica-storage --target wasm32-unknown-unknown.

No engine, frozen contract/model/trait, dependency, workspace manifest, module
registry or journal-format files changed. No commits were made. Temporary review
and baseline build files were removed; measurement and verification logs remain
under JOB/target/tmp as result artifacts.

Remaining work
--------------

The conservative generation invalidates positions across all trees, so interleaved
writes still require bookmark restoration. Cold page validation, overflow payload
materialization and split/merge Node decoding remain costs. Re-profile the fixed
SQL engine before choosing further work: its 1000-row corpus now completes but
still takes about 113 seconds. Performance numbers are measurements, not hard
wall-clock assertions, because this machine is shared.
