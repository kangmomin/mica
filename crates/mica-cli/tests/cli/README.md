# Stage A shell differential fixtures

Run `cargo test -p mica-cli --test clitest` from the workspace root. The harness
requires the pinned `.oracles/build/sqlite3` (3.45.1) and an unprivileged Unix
runner: the 0444 cases deliberately fail if their copies can still be opened for
writing. `/dev/full` is used for the Linux stdio write-error regression.

The approved v6 shell plan is the case specification. All non-exception expected
outputs are produced by O2 at test time in an independent temporary directory;
there are no hand-authored O2 output snapshots. Existing SQL/datetime regression
suites remain separate.

## Case format

- `args`: one raw argument per LF-delimited line. An empty file means no args;
  a single LF means one empty argument. The optional final LF is a delimiter.
- `args0`: replaces `args` only when arguments contain LF. Arguments are separated
  by NUL; one optional final NUL is a delimiter. Bytes are preserved on Unix.
- `stdin`: raw input, including invalid UTF-8 and literal NULs where relevant.
- `files/`: copied input files, preserving relative byte paths. Database fixtures
  were created by the pinned O2, never by a system/Python SQLite implementation.
- `modes`: `<octal mode> <relative file path>` lines, applied only to copied files.
- `expect`: one raw relative output path per line (or `file PATH`); compare file
  existence and bytes, including empty files. `absent PATH` asserts absence.
  `db PATH` compares database contents using the pinned O2 `.dump` query, requiring
  both probes to exist, exit successfully, and produce no diagnostic. This does
  not invoke Mica's intentionally unsupported stage-A `.dump`.
- `normalize`: only `x2`, `banner`/`x4`, `x5`, and `timer`, as specified in §6.2.
  X2 removes exactly the allowed two-line context pair after the nearest prepare
  error; X5 removes only O2 module groups at approved boundaries; timer validates
  precision before replacing numeric values. Banner normalization is stdout-only.
- `expect-mica/`: whole-case X exception oracle, with `stdout`, `stderr`, `status`
  (decimal exit code), and optional `files/PATH`. A `db PATH` expectation stores
  the expected O2 dump text here. These fixtures encode the plan's Mica behavior.

Each process receives `-init clitest-empty-init` first, its own clean temporary
working directory, and an environment containing only a fixed PATH. A case's
later `-init` replaces isolation as O2 specifies. The harness compares stdout,
stderr, status, and declared files as bytes. Temporary roots are removed by RAII.
`CLITEST_FILTER` selects case names for local debugging. `CLITEST_RECORD_O2`
records live oracle results in a caller-selected directory (normally `target/`);
it does not change comparisons or update exception expectations.

## Coverage

| Plan §7.2 list | Cases |
| --- | ---: |
| Startup | 27 |
| Input | 32 |
| Dot commands | 14 |
| Modes | 82 |
| Output targets | 15 |
| Schema | 9 |
| Sessions | 24 |
| Engine boundaries / X exceptions | 43 |
| Named v4 cases | 22 |
| Named stage-A v6 cases | 2 |

Total: 270 cases (209 live O2 comparisons, 61 fixed Mica exceptions).
Modes cover all 17 selectors, including tabs/qbox aliases, all three header
states, the complete byte/numeric value matrix with default and changed
separators, empty/zero-column statements, and partial results before errors.
The v6 cases are `once-tables-prepare-fail` and `once-schema-prepare-fail`.
Stage B has no implementation or functional test cases; `stage-b-rejected`
checks only its X7 failures, `.once` consumption, and retained help entries.

Extra regression cases cover C input-buffer NUL boundaries, retained prompt
bytes, byte-sized wordwrap conversion, C whitespace and inline comments in
schema indentation, failed output writes, directory init, file rollback, and
X1 bailout in an interactive shell's noninteractive `.read` frame.

## Implementation choices

- The shared public `mica_types::convert::c_cast_f64_to_i64` is the original
  datetime helper moved without semantic changes. Insert formatting calls it.
- As the task prohibits Cargo changes/dependencies, timer CPU accounting reads
  Linux `/proc/self/stat` and AT_CLKTCK from `/proc/self/auxv` using std instead
  of the plan's optional nix/getrusage path. Wall time uses Instant; display
  precision/order is unchanged. CPU measurements have kernel-tick resolution;
  unavailable proc accounting yields zero CPU counters.
- Streaming renderers share a minimal Rows interface, and input frames share a
  minimal buffered Input interface. This keeps both VFS variants and input
  sources from duplicating the shell and preserves the existing debug binary's
  bounded-address-space datetime regression.
- Unbounded shell pattern helpers port patternCompare with explicit wildcard
  retry positions instead of recursive calls, avoiding stack growth on input.
  SQL pattern predicates still use the guarded engine scalar functions.
  The review checked 27,006 direct pattern comparisons and 921 `.help` patterns
  against O2, with zero differences.
- [Assumption] The plan specifies no wording for excluded startup options other
  than `-readonly`. They consistently use `mica: -OPTION is not supported`.
  Excluded dot commands use the plan's exact X7 wording.

## Validation of this implementation

- `cargo fmt --all` and the subsequent `cargo fmt --all -- --check`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- `cargo test --workspace`: 327 passed, 0 failed; 4 pre-existing ignored benchmarks/sweeps.
  This includes all 270 shell cases and the unchanged bounded-memory datetime tests.
- `cargo build --release -p mica-cli`: passed.
- `python3 scripts/difftest.py --mica target/release/mica --o2 .oracles/build/sqlite3 tests/sql`:
  102/102 passed. The identical command with `tests/holdout`, `tests/holdout2`, and
  `tests/holdout3`: respectively 12/12, 8/8, and 3/3 passed.
- Independent final reviews: input/state, rendering/schema, and harness/architecture
  approved after regression fixes. No approved E0 decisions were reopened.

The only changed expectation in `tests/shell.rs` is the missing `-nullvalue`
argument diagnostic: `Error: ...` becomes `mica: Error: ...`. Running pinned O2
with `-nullvalue` produces `<argv0>: Error: missing argument to -nullvalue` and
status 1 (plan §5 command-specific diagnostics; X4 program name).

No quoted O2-compared plan expectation required a byte correction. The timer
implementation and small dispatch interfaces described above are implementation
adaptations for the task's std-only restriction and existing memory regression.
All changes are intentionally uncommitted.

## Exact changed-file inventory

This inventory lists all Stage A implementation and fixture files. Case rows
below use `crates/mica-cli/tests/cli/<case>/` as their path prefix; every relative
file in a row is a distinct changed file. `\xNN` in a filename denotes that
literal non-UTF-8 byte. No file in Cargo manifests, scripts, contracts, or module
registries outside the CLI was changed.

- `crates/mica-cli/src/main.rs`
- `crates/mica-cli/src/state.rs`
- `crates/mica-cli/src/input.rs`
- `crates/mica-cli/src/meta.rs`
- `crates/mica-cli/src/render.rs`
- `crates/mica-cli/src/columnar.rs`
- `crates/mica-cli/src/text.rs`
- `crates/mica-cli/src/schema.rs`
- `crates/mica-cli/src/db.rs`
- `crates/mica-cli/src/help.rs`
- `crates/mica-cli/src/help.txt`
- `crates/mica-cli/tests/clitest.rs`
- `crates/mica-cli/tests/shell.rs`
- `crates/mica-cli/tests/cli/.gitignore`
- `crates/mica-cli/tests/cli/README.md`
- `crates/mica-types/src/convert.rs`
- `crates/mica-types/src/datetime.rs`

| Case | §7.2 list | Files under its case directory |
| --- | --- | --- |
| `bytes-file-paths` | Engine boundaries / X exceptions | `args`, `expect`, `files/input\xff.sql`, `stdin` |
| `bytes-init-path` | Engine boundaries / X exceptions | `args`, `files/input\xff.sql`, `stdin` |
| `cmd-exit-0` | Sessions | `args`, `stdin` |
| `cmd-exit-3` | Sessions | `args`, `stdin` |
| `dot-booleans` | Dot commands | `args`, `stdin` |
| `dot-escaped-nul` | Named v4 cases | `args`, `expect`, `stdin` |
| `dot-integer-settings` | Dot commands | `args`, `stdin` |
| `dot-mode-errors` | Dot commands | `args`, `stdin` |
| `dot-prefixes` | Dot commands | `args`, `stdin` |
| `dot-prompt` | Dot commands | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `normalize`, `stdin` |
| `dot-prompt-retained-tail` | Dot commands | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `normalize`, `stdin` |
| `dot-quotes` | Dot commands | `args`, `stdin` |
| `dot-separator-empty` | Dot commands | `args`, `stdin` |
| `dot-separator-extra` | Dot commands | `args`, `stdin` |
| `dot-tokens` | Dot commands | `args`, `stdin` |
| `dot-truncation` | Dot commands | `args`, `stdin` |
| `dot-vertical-tab` | Dot commands | `args`, `stdin` |
| `dot-width` | Dot commands | `args`, `stdin` |
| `dot-wordwrap-narrowing` | Dot commands | `args`, `stdin` |
| `help-all` | Sessions | `args`, `stdin` |
| `help-csv` | Sessions | `args`, `stdin` |
| `help-default` | Sessions | `args`, `stdin` |
| `help-dump` | Sessions | `args`, `stdin` |
| `help-glob` | Sessions | `args`, `stdin` |
| `help-mode` | Sessions | `args`, `stdin` |
| `help-no-matching-command` | Sessions | `args`, `stdin` |
| `help-s` | Sessions | `args`, `stdin` |
| `help-undocumented-aliases` | Named v4 cases | `args`, `stdin` |
| `init-sql-error-status` | Named v4 cases | `args`, `files/init.sql`, `normalize`, `stdin` |
| `init-sql-error-status-bail` | Named v4 cases | `args`, `files/init.sql`, `normalize`, `stdin` |
| `input-changes-timer` | Input | `args`, `normalize`, `stdin` |
| `input-comments` | Input | `args`, `stdin` |
| `input-echo` | Input | `args`, `expect`, `stdin` |
| `input-echo-argument` | Input | `args`, `stdin` |
| `input-echo-cmd` | Input | `args`, `stdin` |
| `input-error-arg-long` | Input | `args`, `normalize`, `stdin` |
| `input-error-arg-long-bail` | Input | `args`, `normalize`, `stdin` |
| `input-error-arg-short` | Input | `args`, `normalize`, `stdin` |
| `input-error-arg-short-bail` | Input | `args`, `normalize`, `stdin` |
| `input-error-arg-table` | Input | `args`, `normalize`, `stdin` |
| `input-error-arg-table-bail` | Input | `args`, `normalize`, `stdin` |
| `input-error-arg-unique` | Input | `args`, `normalize`, `stdin` |
| `input-error-arg-unique-bail` | Input | `args`, `normalize`, `stdin` |
| `input-error-cmd-long` | Input | `args`, `normalize`, `stdin` |
| `input-error-cmd-long-bail` | Input | `args`, `normalize`, `stdin` |
| `input-error-cmd-short` | Input | `args`, `normalize`, `stdin` |
| `input-error-cmd-short-bail` | Input | `args`, `normalize`, `stdin` |
| `input-error-cmd-table` | Input | `args`, `normalize`, `stdin` |
| `input-error-cmd-table-bail` | Input | `args`, `normalize`, `stdin` |
| `input-error-cmd-unique` | Input | `args`, `normalize`, `stdin` |
| `input-error-cmd-unique-bail` | Input | `args`, `normalize`, `stdin` |
| `input-error-stdin-long` | Input | `args`, `normalize`, `stdin` |
| `input-error-stdin-short` | Input | `args`, `normalize`, `stdin` |
| `input-error-stdin-table` | Input | `args`, `normalize`, `stdin` |
| `input-error-stdin-unique` | Input | `args`, `normalize`, `stdin` |
| `input-interactive-dynamic` | Input | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `normalize`, `stdin` |
| `input-interactive-errors` | Input | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `normalize`, `stdin` |
| `input-multiline` | Input | `args`, `stdin` |
| `input-nul-buffer-boundaries` | Input | `args`, `stdin` |
| `input-nul-lines` | Input | `args`, `expect`, `normalize`, `stdin` |
| `input-terminators` | Input | `args`, `stdin` |
| `input-trigger` | Input | `args`, `stdin` |
| `mode-ascii-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-ascii-off` | Modes | `args`, `stdin` |
| `mode-ascii-on` | Modes | `args`, `stdin` |
| `mode-ascii-unset` | Modes | `args`, `stdin` |
| `mode-box-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-box-off` | Modes | `args`, `stdin` |
| `mode-box-on` | Modes | `args`, `stdin` |
| `mode-box-unset` | Modes | `args`, `stdin` |
| `mode-box-wrapping` | Modes | `args`, `stdin` |
| `mode-column-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-column-off` | Modes | `args`, `stdin` |
| `mode-column-on` | Modes | `args`, `stdin` |
| `mode-column-unset` | Modes | `args`, `stdin` |
| `mode-column-wrapping` | Modes | `args`, `stdin` |
| `mode-count-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-count-off` | Modes | `args`, `stdin` |
| `mode-count-on` | Modes | `args`, `stdin` |
| `mode-count-unset` | Modes | `args`, `stdin` |
| `mode-csv-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-csv-nullvalue` | Modes | `args`, `stdin` |
| `mode-csv-off` | Modes | `args`, `stdin` |
| `mode-csv-on` | Modes | `args`, `stdin` |
| `mode-csv-unset` | Modes | `args`, `stdin` |
| `mode-header-state` | Modes | `args`, `stdin` |
| `mode-html-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-html-off` | Modes | `args`, `stdin` |
| `mode-html-on` | Modes | `args`, `stdin` |
| `mode-html-unset` | Modes | `args`, `stdin` |
| `mode-insert-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-insert-names-real` | Modes | `args`, `stdin` |
| `mode-insert-off` | Modes | `args`, `stdin` |
| `mode-insert-on` | Modes | `args`, `stdin` |
| `mode-insert-real-boundary` | Modes | `args`, `stdin` |
| `mode-insert-unset` | Modes | `args`, `stdin` |
| `mode-json-duplicate` | Modes | `args`, `stdin` |
| `mode-json-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-json-off` | Modes | `args`, `stdin` |
| `mode-json-on` | Modes | `args`, `stdin` |
| `mode-json-unset` | Modes | `args`, `stdin` |
| `mode-line-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-line-off` | Modes | `args`, `stdin` |
| `mode-line-on` | Modes | `args`, `stdin` |
| `mode-line-unset` | Modes | `args`, `stdin` |
| `mode-list-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-list-off` | Modes | `args`, `stdin` |
| `mode-list-on` | Modes | `args`, `stdin` |
| `mode-list-unset` | Modes | `args`, `stdin` |
| `mode-markdown-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-markdown-off` | Modes | `args`, `stdin` |
| `mode-markdown-on` | Modes | `args`, `stdin` |
| `mode-markdown-unset` | Modes | `args`, `stdin` |
| `mode-markdown-wrapping` | Modes | `args`, `stdin` |
| `mode-off-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-off-off` | Modes | `args`, `stdin` |
| `mode-off-on` | Modes | `args`, `stdin` |
| `mode-off-unset` | Modes | `args`, `stdin` |
| `mode-qbox-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-qbox-off` | Modes | `args`, `stdin` |
| `mode-qbox-on` | Modes | `args`, `stdin` |
| `mode-qbox-order` | Modes | `args`, `stdin` |
| `mode-qbox-unset` | Modes | `args`, `stdin` |
| `mode-qbox-wrapping` | Modes | `args`, `stdin` |
| `mode-quote-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-quote-newline` | Modes | `args`, `stdin` |
| `mode-quote-off` | Modes | `args`, `stdin` |
| `mode-quote-on` | Modes | `args`, `stdin` |
| `mode-quote-unset` | Modes | `args`, `stdin` |
| `mode-reset` | Modes | `args`, `stdin` |
| `mode-table-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-table-header-state` | Modes | `args`, `stdin` |
| `mode-table-off` | Modes | `args`, `stdin` |
| `mode-table-on` | Modes | `args`, `stdin` |
| `mode-table-unset` | Modes | `args`, `stdin` |
| `mode-table-wrapping` | Modes | `args`, `stdin` |
| `mode-tabs-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-tabs-off` | Modes | `args`, `stdin` |
| `mode-tabs-on` | Modes | `args`, `stdin` |
| `mode-tabs-unset` | Modes | `args`, `stdin` |
| `mode-tcl-empty-partial` | Modes | `args`, `normalize`, `stdin` |
| `mode-tcl-off` | Modes | `args`, `stdin` |
| `mode-tcl-on` | Modes | `args`, `stdin` |
| `mode-tcl-unset` | Modes | `args`, `stdin` |
| `nonutf8-catalog-collision` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/coll.db`, `stdin` |
| `nonutf8-name-collision` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/coll.db`, `stdin` |
| `nonutf8-stored-column` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/col.db`, `stdin` |
| `nonutf8-stored-literal` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/lit.db`, `stdin` |
| `once-arguments` | Output targets | `args`, `expect`, `stdin` |
| `once-cmd-meta` | Output targets | `args`, `expect`, `stdin` |
| `once-cmd-sql` | Output targets | `args`, `expect`, `stdin` |
| `once-comments` | Output targets | `args`, `expect`, `stdin` |
| `once-empty-command` | Output targets | `args`, `expect`, `stdin` |
| `once-headers` | Output targets | `args`, `expect`, `stdin` |
| `once-init-eof` | Output targets | `args`, `expect`, `files/init.sql`, `stdin` |
| `once-init-eof-complete` | Output targets | `args`, `expect`, `files/init.sql`, `stdin` |
| `once-prepare-error` | Named v4 cases | `args`, `expect`, `normalize`, `stdin` |
| `once-read` | Output targets | `args`, `expect`, `files/x.sql`, `stdin` |
| `once-schema-prepare-fail` | Named stage-A v6 cases | `args`, `expect`, `files/bad.db`, `stdin` |
| `once-tables-prepare-fail` | Named stage-A v6 cases | `args`, `expect`, `files/bad.db`, `stdin` |
| `once-two-statements` | Output targets | `args`, `expect`, `stdin` |
| `open-append-start` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/append.db`, `stdin` |
| `open-autodetect-dot-open` | Named v4 cases | `args`, `expect`, `expect-mica/files/append.db`, `expect-mica/files/empty.zip`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/append.db`, `files/empty.zip`, `stdin` |
| `open-close-counters` | Sessions | `args`, `stdin` |
| `open-file-reset` | Sessions | `args`, `expect`, `stdin` |
| `open-file-rollback` | Sessions | `args`, `expect`, `stdin` |
| `open-invalid-preserves` | Sessions | `args`, `stdin` |
| `open-kinds` | Sessions | `args`, `stdin` |
| `open-nonutf8-name` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/db\xff.db`, `stdin` |
| `open-nonutf8-name-start` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `open-readonly-fallback` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/ro.db`, `modes`, `stdin` |
| `open-readonly-fallback-dot` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/ro.db`, `modes`, `stdin` |
| `open-temp-clock` | Sessions | `args`, `stdin` |
| `open-zip-start` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/empty.zip`, `stdin` |
| `output-bom` | Output targets | `args`, `expect`, `stdin` |
| `output-count-timer` | Output targets | `args`, `expect`, `normalize`, `stdin` |
| `output-errors` | Output targets | `args`, `stdin` |
| `output-reset` | Output targets | `args`, `expect`, `stdin` |
| `output-write-error` | Output targets | `args`, `stdin` |
| `read-cwd` | Sessions | `args`, `files/inner.sql`, `files/sub/inner.sql`, `files/sub/outer.sql`, `stdin` |
| `read-depth` | Sessions | `args`, `files/recurse.sql`, `stdin` |
| `read-exit-0` | Sessions | `args`, `files/inner.sql`, `files/outer.sql`, `stdin` |
| `read-exit-7` | Sessions | `args`, `files/inner.sql`, `files/outer.sql`, `stdin` |
| `read-missing-errors` | Sessions | `args`, `files/error.sql`, `normalize`, `stdin` |
| `read-nested` | Sessions | `args`, `files/inner.sql`, `files/outer.sql`, `stdin` |
| `schema-debug-rejected` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `schema-indent-inline-comment` | Schema | `args`, `stdin` |
| `schema-indent-long` | Schema | `args`, `stdin` |
| `schema-indent-vertical-tab` | Schema | `args`, `stdin` |
| `schema-layout` | Schema | `args`, `stdin` |
| `schema-nonutf8-names` | Engine boundaries / X exceptions | `args`, `files/raw.db`, `stdin` |
| `schema-nonutf8-view` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/view.db`, `stdin` |
| `schema-nosys-stored` | Schema | `args`, `normalize`, `stdin` |
| `schema-pattern-too-long` | Named v4 cases | `args`, `normalize`, `stdin` |
| `schema-pattern-too-long-empty` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `schema-patterns` | Schema | `args`, `normalize`, `stdin` |
| `schema-quote-indent` | Schema | `args`, `stdin` |
| `schema-tables-indexes` | Schema | `args`, `stdin` |
| `schema-temp-view` | Schema | `args`, `stdin` |
| `schema-unsupported-view-comment` | Named v4 cases | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/views.db`, `stdin` |
| `schema-view-comment-o2-silent` | Named v4 cases | `args`, `files/vp.db`, `stdin` |
| `session-interactive-bail` | Sessions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `normalize`, `stdin` |
| `session-version` | Sessions | `args`, `normalize`, `stdin` |
| `stage-b-rejected` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/files/f`, `expect-mica/files/g`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `start-batch-interactive` | Startup | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `normalize`, `stdin` |
| `start-cmd-after-quote` | Startup | `args`, `stdin` |
| `start-cmd-before-quote` | Startup | `args`, `stdin` |
| `start-cmd-header-order` | Startup | `args`, `stdin` |
| `start-column-wrap` | Startup | `args`, `stdin` |
| `start-csv-newline` | Startup | `args`, `stdin` |
| `start-double-dash` | Startup | `args`, `stdin` |
| `start-empty-name` | Startup | `args`, `stdin` |
| `start-help-after-cmd` | Startup | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `start-init-csv-csv` | Startup | `args`, `files/init.sql`, `stdin` |
| `start-init-csv-list` | Startup | `args`, `files/init.sql`, `stdin` |
| `start-init-directory` | Startup | `args`, `stdin` |
| `start-init-last` | Startup | `args`, `files/a.sql`, `files/b.sql`, `stdin` |
| `start-init-missing` | Startup | `args`, `stdin` |
| `start-init-missing-bail` | Startup | `args`, `stdin` |
| `start-init-qbox-column` | Startup | `args`, `files/init.sql`, `stdin` |
| `start-interactive-batch` | Startup | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `normalize`, `stdin` |
| `start-interactive-init` | Startup | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/init.sql`, `normalize`, `stdin` |
| `start-missing-option-value` | Startup | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `start-positional-status` | Startup | `args`, `stdin` |
| `start-quote-list` | Startup | `args`, `stdin` |
| `start-separators` | Startup | `args`, `stdin` |
| `start-switch-column` | Startup | `args`, `stdin` |
| `start-switch-csv` | Startup | `args`, `stdin` |
| `start-switch-tabs` | Startup | `args`, `stdin` |
| `start-unknown-option` | Startup | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `start-version-after-cmd` | Startup | `args`, `normalize`, `stdin` |
| `uri-name-rejected` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/file:literal.db`, `stdin` |
| `uri-name-rejected-eager` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/file:x.db`, `stdin` |
| `uri-name-rejected-memory` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `uri-name-rejected-missing` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `uri-name-rejected-percent` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `uri-name-rejected-readonly` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/files/ro.db`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/ro.db`, `stdin` |
| `width-empty-result-state` | Named v4 cases | `args`, `stdin` |
| `x1-arguments` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x1-cmd` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x1-nested-interactive-bail` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `files/input.sql`, `stdin` |
| `x1-stdin` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x2-message-newline-arg` | Named v4 cases | `args0`, `normalize`, `stdin` |
| `x2-message-newline-cmd` | Named v4 cases | `args0`, `normalize`, `stdin` |
| `x2-message-newline-stdin` | Named v4 cases | `args`, `normalize`, `stdin` |
| `x3-dot-commands` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x3-options` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x5-module-lookalike` | Named v4 cases | `args`, `normalize`, `stdin` |
| `x6-once-e` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x6-once-pipe` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x6-once-x` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x6-output-pipe` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x6-read-pipe` | Engine boundaries / X exceptions | `args`, `expect`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-commands` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-a` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-append` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-deserialize` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-eqp` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-heap` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-lookaside` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-maxsize` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-memtrace` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-mmap` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-nofollow` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-pagecache` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-safe` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-sorterref` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-stats` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-vfs` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
| `x7-option-zip` | Engine boundaries / X exceptions | `args`, `expect-mica/status`, `expect-mica/stderr`, `expect-mica/stdout`, `stdin` |
