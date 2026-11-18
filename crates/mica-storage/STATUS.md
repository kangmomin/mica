# Hot-journal recovery review (job-j)

Scope: `TxnPager::recover` and its helpers, MemoryVfs regressions, and O2 storage-review fixtures. SQLite 3.45.1 is the oracle. No VFS/engine/header-validation changes.

Baseline (before changes): release CLI built; `verify-all: 7 confirmed, 0 not reproduced` (`target/tmp/review-journal/baseline-repros.log`).

## Group 1 — short journal sector

Removed the premature first-header sector-length rejection, retained the initial 512-byte header availability check, saturated EOF record counts, and checked header alignment/record bounds. Mirrors `readJournalHdr` / `pager_playback` (sqlite3.c:58363–58380,59579–59584).

Tests first: the new MemoryVfs test and differential fixture both failed before the fix. After the fix: unit 1 passed; `recovery short sector: 216 O2 byte comparisons passed`; `short-journal-sector` NOT REPRODUCED (exit 1). Release CLI rebuilt. Logs: `target/tmp/review-journal/group1-*.log`.

## Remaining work

Existence rules; super-journal cleanup; partial-page truncation; full verification and >=2,000-pair smoke campaign.

Independent review confirmed ordering and identified frozen-VFS limits to measure: directory/read-only super-journals cannot be opened read-only, and physical partial-page EOF is hidden when crashed/recovered page sizes differ. The one-byte main-file fix belongs to the separate engine job: `recover` uses the main `SqliteFile::size` wrapper, so that fix covers recovery too.

## Group 2 — existence and unrepresentable names

Zero-byte journals return before the empty-database test; the first-byte-zero test follows it. Super-journal access uses exists plus a noncreating size lookup. Valid non-UTF-8 names count absent; invalid trailers/checksums and NUL-leading names still roll back. Shared trailer parsing preserves signed-byte checksums. Hot-journal sync now precedes super lookup; skipped playback still syncs the DB before child deletion.

Tests first: all three new unit and differential cases failed before the fixes. O2 fixtures now pass (2 missing/empty-super, 8 non-hot/empty-DB, 5 raw-name/checksum/NUL cases); all new recovery unit tests pass. Release CLI rebuilt. Repros now show 3 confirmed (one-byte, super cleanup, partial page), 4 not reproduced. Logs: `target/tmp/review-journal/group2-*.log`.

Existing-test conflict: txn_pager `every_commit_io_failure_recovers_an_atomic_image` line 495 demands that even a non-hot zero-header journal disappear. This contradicts SQLite and the requested non-hot fix; DB atomicity assertions pass. Current txn_pager result: 19 passed / 1 failed. Existing assertion left unchanged pending the user's requested scope exception (only new tests were authorized).

## Group 3 — super-journal cleanup

Added shared child-pointer parsing and `pager_delsuper` cleanup after DB sync and child delete/directory sync. Missing or zero-length children are skipped; matching raw back-pointers retain the super; malformed/different pointers do not. Unterminated final names are read; allocation is fallible; I/O errors propagate. One-byte super contents mirror unixFileSize (this does not implement the separately assigned one-byte MAIN-file fix).

Tests first: all 3 new unit tests failed before the fix. Current focused unit result: 8 passed. Release rebuilt; `super-journal-not-deleted` NOT REPRODUCED (normal and actual O2 self-reference variants now delete correctly). Ten child-list differential cases pass. The synthetic self-reference case additionally exposes a frozen OsVfs mismatch: a 512-byte child-name component causes `exists` to return IoErr, while SQLite unixAccess treats stat failures as absent. The new differential assertion is retained and currently fails; do not hide this by weakening it. Directory-pointer variant also still reports CantOpen before playback instead of O2's post-playback IoErr because the frozen VFS has no read-only open.

Logs: `target/tmp/review-journal/group3-*.log`. Partial-page fix and full verification remain.

## Group 4 — partial-page length

`pager_truncate` now shrinks only above the target, extends with a zero page only for a deficit of at least one page, and preserves shorter deficits. Record playback may still extend the final page. Target multiplication uses u64; aligned offsets and EOF subtraction remain overflow-safe.

Tests first: partial-page unit and O2 fixture failed at 513 -> 1024 bytes before the fix. Afterward: focused unit 10 passed; `recovery partial page: 72 shrink/extend/partial/final-page cases match O2`; huge u32 original-size test returns FULL without deleting the journal. Release CLI rebuilt. Logs: `target/tmp/review-journal/group4-*.log`.

All six assigned repros now do not reproduce; final verification in progress. Known unresolved checks remain the stale existing assertion (scope exception requested) and the added overlong-child self-reference comparison (frozen VFS access semantics).

## Final review refinements

The independent reviewer confirmed no storage-only solution for directory opens, failed stat lookups, or hidden physical EOF through the frozen interfaces. Added local short journal reads returning IoErr (new regression failed with Corrupt before correction), and SQLite's `sqlite3Malloc` ceiling for super-journal buffers (size + 519 <= 2,147,483,391). O2 sparse-file probes at 2,147,482,873 and 1,099,511,627,776 bytes return NOMEM after child deletion; metadata-injected unit tests cover these without allocating huge files. The unsafe pre-fix multi-gigabyte allocation was not executed. Current focused units: 12 passed. Release rebuilt after the refinements.

The smoke campaign completed 2,612 pairs with no panics, signals/aborts, or timeouts. Full class counts and every pair are in `target/tmp/review-journal/smoke-summary.json` and `smoke-results.jsonl`. Verification is being repeated on the final source after these two review corrections.

## Final verification checkpoint

Final source: repro suite 1 confirmed / 6 not reproduced (only separate one-byte case); rustfmt and clippy passed; all four existing engine crates built for wasm32 (mica-wasm is absent); D4/D5/T0c checks passed. Workspace: 195 passed / 2 failed / 4 ignored. Release foreign: 2 passed. Release storage_review: 10 passed / 1 failed. Difftest: 81/81, 12/12, 8/8, 3/3. The two retained test failures are described above and in `target/tmp/review-journal/remaining-divergences.md`.

Final smoke rerun: 2,612 pairs, 2,523 fully agree, 47 reader-only differences with identical files, 42 recovery differences all attributed to documented scope limits; 0 panics, 0 signals/aborts, 0 timeouts. Full report: `target/tmp/review-journal/RESULTS.md`. Full SLT corpus is running with four jobs; no further source edits planned.

## Completed verification

Full corpus: `slt: 622 files (622 clean, 0 crashed or timed out), 5939879 records run, 5939879 passed (100.00%), 0 failed, 1480844 skipped, 174 s`. The supplied runner and all corpus files were used unchanged, with four jobs.

All requested verification commands have now run on the final source. Summary: `target/tmp/review-journal/verification-summary.txt`; full report: `RESULTS.md` in the same directory. Acceptance is **not green** because the two documented test/scope conflicts remain. No existing tests were edited or skipped; no VFS, engine, header-validation, registry, manifest, lockfile or script edits; no commits. Per-pair/sparse temporary directories removed, evidence retained, all job processes completed. The requested exception for the stale assertion has not been granted, so it remains unchanged.

## Integration (2026-10-05, after merging with the robustness job)

Both open items above are resolved in the integration tree. The existing atomic-commit test now
asserts SQLite's `hasHotJournal` rule instead of "no journal after recovery": a hot journal is played
back and deleted, a journal that is empty or starts with a zero byte stays byte-for-byte as it was.
`journal_exists` (names read from journal content: the super-journal and its children) treats a lookup
error as absence, as `unixAccess` does (it never fails), so the self-referencing super-journal case
matches O2; the fault-injection test no longer counts those lookups as error paths, and
`recovery_treats_failed_lookups_of_journal_named_files_as_absent` asserts their outcome instead (a failed
super-journal lookup: no playback, journal deleted, super-journal kept; a failed child lookup: playback,
then the super-journal is deleted). The engine's
one-byte rule (`SqliteFile` size) covers `one-byte-db-hot-journal`. Final tree: journal review
`verify-all: 0 confirmed, 7 not reproduced`; `scripts/verify.sh` all gates passed, 221 passed /
0 failed / 4 ignored; release `storage_review` 11 passed. Remaining differences need a wider VFS
interface (raw byte names, read-only opening, physical size): directory or unreadable super-journals,
existing non-UTF-8 super-journal names, the sub-page physical EOF after a page-size-changing crash.

## Job M — statement undo and dirty-page reuse

Savepoints record only the first dirty pre-image of each page (including a clean
page's absence from the dirty map), following `subjRequiresPage` and
`subjournalPageIfRequired` (sqlite3.c:57765,61253). RELEASE folds the released
suffix into the parent, retaining only its earliest required images; ROLLBACK TO
resets the surviving frame's membership. Dirty writes use Rc copy-on-write after
dropping the temporary read handle, preserving readers and pager-owned bytes.
Recovery and header validation are unchanged.

- Independent review: applied first-image, release-merge, temporary-Rc and repeated
  rollback refinements; no external reviewer CLI was used.
- Tests first: 10,000 writes to eight pages retained 10,000 undo records before;
  the new bound, unshared-image reuse and released-image dedup tests all failed.
- After: `cargo test -p mica-storage --locked`: 76 passed, 0 failed, including
  pager/B-tree contracts, recovery, nested savepoints and free/reallocate tests.
- Before release repro: 300k UPDATE 2397.9 MiB / 4.0545 s; 1M UPDATE aborted
  at 4091.1 MiB / 7.0732 s under 4 GiB (O2 18.8 MiB / 0.2417 s).
  After repro and final whole-workspace verification follow in the final report.
- Evidence: `target/tmp/job-m/logs/A-*`; local review paths documented in
  `target/tmp/review-perf/ADAPTED.md`. No contract or existing test was weakened.

Final audit added a fourth regression for page-1 writes that change only protected
bytes: they remain a no-op and create no undo image. The new test first caught a
COW-path regression; the original normalized-page equality check was restored.
All 77 storage tests now pass. A's first after-run: 300k 73.3 MiB / 2.7374 s;
1M 204.2 MiB / 9.5834 s, all three repetitions completed with O2-identical output
under the same 4 GiB cap. The composite reproduction exits 1 (not reproduced).

Final A repro on the final release source: 30k **13.4 MiB / 0.2433 s**, 100k
**25.0 MiB / 0.8396 s**, 300k **72.9 MiB / 2.8622 s**, 1M **204.2 MiB /
10.0910 s**. All outputs match O2, all runs exit 0, no abort under 4 GiB; the
unchanged composite run.sh exits 1. A also does not reproduce in review verify-all.
Workspace: 229 passed, 0 failed, 4 existing ignored; all verify.sh gates pass.

Final corpus: **622 files clean, 5,939,879/5,939,879 records passed, 0 failed,
0 crashes/timeouts, 1,480,844 existing skipped, 188 s** (`--jobs 4`).
All requested checks are complete; final report and command summaries are in
`target/tmp/job-m/RESULTS.md` and `verification-summary.txt`. Temporary review
spec/source snapshots/baseline executable removed; reproducible evidence retained.
