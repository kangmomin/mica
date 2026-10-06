# Job M — reject non-UTF-8 SQL without rewriting bytes

SQL arguments, -cmd commands and stdin buffers retain their raw bytes until
validation. The shell's byte scanner finds complete statements, including quoted
semicolons and CREATE TRIGGER bodies. Malformed statements report non-UTF-8 input
through the existing source-specific error formatter, do not execute, and leave
valid neighboring statements unchanged. The final status records the error even
when -cmd resets ordinary SQL errors; -bail retains its stopping behavior.
Non-UTF-8 database names retain the existing clean open error. README now states
the refusal policy; SQLite's shell instead stores raw text bytes.

- Tests first: the updated byte-input test and three new tests failed before the
  change. Coverage includes stdin, arguments, -cmd, multiline strings/comments,
  trigger bodies, adjacent same-line statements, EOF, -bail and interactive mode.
- `cargo test -p mica-cli --test shell --locked`: 11 passed, 0 failed.
- Raw-byte reproduction before: Mica stored hex 61EFBFBD62; O2 stored 61FF62.
  After: Mica rejects the malformed INSERT, executes both valid INSERTs and exits 1.
- Evidence: target/tmp/job-m/repro-non-utf8.py and logs/B-*.
- Independent review refinements: preserve statement boundaries and keep encoding
  failure status independently of the shell's pre-existing error-reset behavior.

Final verification: workspace/shell and release/shell both **11 passed**;
release foreign **2 passed**, storage_review **11 passed**. B's final raw-byte
repro is **NOT REPRODUCED (exit 1)** for both stdin and SQL arguments. The full
workspace has 229 passed, 0 failed, 4 existing ignored; all verify.sh gates pass.

Final corpus: **622 files clean, 5,939,879/5,939,879 records passed, 0 failed,
0 crashes/timeouts, 1,480,844 existing skipped, 188 s** (`--jobs 4`).
All requested checks are complete; final report and command summaries are in
`target/tmp/job-m/RESULTS.md` and `verification-summary.txt`. Temporary review
spec/source snapshots/baseline executable removed; reproducible evidence retained.
