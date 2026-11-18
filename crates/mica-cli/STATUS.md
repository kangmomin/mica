# Task #39 — SQLite 3.45.1 shell parity, stages A and B

Approved source: `/workspace/mica-opus/cli/review/plan-v6.1.md` and the pinned
`sqlite-amalgamation-3450100/shell.c`. No commits or engine-source changes by the
CLI implementer. The integrator exposes the shared float conversion helper.

## Pre-review and implementation

Stage A was transferred from the existing implementation. Its cr2 regressions
were reproduced before fixes: an initial exact 4096-byte bulk write delayed
EPIPE and allowed trailing INSERT; terminal `.output` and `.once` output followed
the runtime error; X1 plus `.exit 256` returned observable success. Corrections
track glibc's allocated put area and direct complete-block writes, detect each
opened target's terminal status, retain standard streams without duplicated
file descriptors, reserve stdout/stderr slots, and check the observable low
eight exit-status bits. Existing retained exact-fill buffering still matches O2.

Stage B implements `.dump` and `.import` through public engine APIs. Dump
selection follows B5's separate warning, sorted table, and streaming object
predicates; its modes, SQL quoting, rowid choice, writable-schema text and
transaction ownership follow shell.c. Unsupported metadata and non-UTF-8
schema/identifiers use approved X9/X10 paths. Import ports the CSV/ASCII byte
reader, B22 duplicate-name algorithm, prepared INSERT/reset loop, warnings,
verbosity, skip/schema options and transaction ownership. Imported text remains
raw bytes through binding, truncated only at the first NUL as shell.c specifies.

The initial stage-B fixture run failed 75 of 76 cases before implementation
(`/tmp/mica-cli-stage-b-red.log`). New fixtures cover all named unusual cases in
approved §7.2, including seven over-limit dump-pattern cases, interactive rename
routing, terminal targets, malformed CSV, ASCII/BOM/CR differences, footer/state
restoration, virtual entries, unsupported tables, constraint rollback and raw
bytes. A separate test compares Mica/O2 dump bytes, replays the Mica dump using
O2, and compares the restored database with the original.

Independent final review found two ASCII import edge cases. Four new O2
fixtures failed before correction: a NUL-leading first field must use C-string
emptiness, and a stopped first field can still trigger INSERT after draining
enough extra fields, retaining previous bindings. The loop now follows both
`z[0]` and the original counter/step condition (shell.c:25802,25820-25838).
Red evidence is `/tmp/mica-cli-ascii-{nul,extra}-red.log`.

## Final convention review

Presentation/output handling remains in the shell. Engine SQL, metadata and
binding remain behind public APIs; there is no second catalog or SQL parser.
The existing memory/file Db cases now use CLI-local HostVfs/HostFile forwarding
all Vfs/VfsFile methods. This shares one engine monomorphization, reducing debug
text from 7,236,157 to 5,881,513 bytes and fixing the immutable 36,144 KiB TZif
memory test without changing any test, limit, engine or host-time implementation.
The change was authorized by the integrator while diagnosing that regression.

Assumptions: none beyond approved plan decisions and explicitly authorized VFS
forwarding. The E0 engine boundaries and X1–X14 exceptions remain as approved.
The former stage-A-only `stage-b-rejected` fixture was replaced by
`stage-b-supported-once-state`, which compares both supported commands and their
output files with O2 instead of retaining obsolete rejection expectations.

## Verification and cleanup

- `cargo test -p mica-cli --test clitest`: 399 byte-comparison fixtures passed,
  including 98 stage-B fixtures; normalization checks also passed.
- `cargo test -p mica-cli --test shell`: 17 tests passed, including real PTY
  comparisons and RLIMIT_NOFILE 4/5 standard-stream preservation.
- B22 helper collision unit test passed.
- Immutable `large_v2_tzif_with_bounded_address_space` passed in debug.
- `cargo clippy -p mica-cli --all-targets -- -D warnings`: passed.
- CLI rustfmt check and `git diff --check`: passed.

Integrator owns independent review and the final workspace/oracle gates.
Original artifacts remain intact; `/tmp` fixture-generation scripts and retained
red/green verification logs are review evidence, not project runtime files.
