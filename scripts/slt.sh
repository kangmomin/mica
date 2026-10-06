#!/usr/bin/env bash
# Run the sqllogictest corpus (O1) with mica-slt (Mica) or o2-slt (the same runner on O2), one process
# per file so that a crash or a hang stays in its file, and print the totals.
#
#   scripts/slt.sh [--engine mica|o2] [--jobs N] [--timeout SECONDS] [--mem-mb MB] [--out DIR] [PATH...]
#
# PATHs are files or directories under the corpus (default: the whole corpus, 622 files). Each process
# gets at most MB of address space (default 4096; an allocation failure counts as a crash). Per-file
# logs land in DIR (default target/slt-<engine>); DIR/summary.txt lists every file's result line.
# Exit status 0 when every file ran clean. Build first: cargo build --release -p mica-slt -p mica-oracle
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CORPUS="$ROOT/.oracles/sqllogictest/test"
ENGINE=mica JOBS="${JOBS:-8}" TIMEOUT=600 MEM_MB=4096 OUT=""
paths=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --engine) ENGINE="$2"; shift 2 ;;
    --jobs) JOBS="$2"; shift 2 ;;
    --timeout) TIMEOUT="$2"; shift 2 ;;
    --mem-mb) MEM_MB="$2"; shift 2 ;;
    --out) OUT="$2"; shift 2 ;;
    *) paths+=("$1"); shift ;;
  esac
done
case "$ENGINE" in
  mica) BIN="${CARGO_TARGET_DIR:-$ROOT/target}/release/mica-slt" ;;
  o2) BIN="${CARGO_TARGET_DIR:-$ROOT/target}/release/o2-slt" ;;
  *) echo "unknown engine: $ENGINE" >&2; exit 2 ;;
esac
[[ -x "$BIN" ]] || { echo "$BIN is missing: cargo build --release -p mica-slt -p mica-oracle" >&2; exit 2; }
OUT="${OUT:-$ROOT/target/slt-$ENGINE}"
[[ ${#paths[@]} -gt 0 ]] || paths=("$CORPUS")
mkdir -p "$OUT"
find "$OUT" -maxdepth 1 -name '*.log' -delete

start=$(date +%s)
find "${paths[@]}" -name '*.test' | sort | BIN="$BIN" OUT="$OUT" TIMEOUT="$TIMEOUT" MEM_KB=$((MEM_MB * 1024)) xargs -P "$JOBS" -I{} sh -c '
  ulimit -v "$MEM_KB"
  log="$OUT/$(echo "{}" | sed "s|^.*sqllogictest/test/||; s|^[./]*||" | tr / _).log"
  timeout -k 5 "$TIMEOUT" "$BIN" --show 5 "{}" > "$log" 2>&1
  rc=$?
  if [ $rc -gt 1 ]; then echo "CRASH-OR-TIMEOUT {} exit=$rc" >> "$log"; fi'
elapsed=$(( $(date +%s) - start ))

# One line per file: "ok"/"FAIL" lines from the runner, or the crash marker.
grep -h -E '^(ok  |FAIL|ERROR) |^CRASH-OR-TIMEOUT ' "$OUT"/*.log | sort > "$OUT/summary.txt" || true
python3 - "$OUT" "$elapsed" <<'PY'
import re, sys, pathlib
out, elapsed = pathlib.Path(sys.argv[1]), sys.argv[2]
files = clean = crashed = 0
run = failed = skipped = 0
for log in sorted(out.glob("*.log")):
    text = log.read_text(errors="replace")
    files += 1
    if "CRASH-OR-TIMEOUT" in text:
        crashed += 1
    for m in re.finditer(r"^(?:ok  |FAIL) .*: (\d+) records, (\d+) failed, (\d+) skipped", text, re.M):
        run += int(m[1]); failed += int(m[2]); skipped += int(m[3])
        clean += int(m[2]) == 0 and "CRASH-OR-TIMEOUT" not in text
passed = run - failed
pct = 100.0 * passed / run if run else 0.0
print(f"slt: {files} files ({clean} clean, {crashed} crashed or timed out), {run} records run, "
      f"{passed} passed ({pct:.2f}%), {failed} failed, {skipped} skipped, {elapsed} s")
sys.exit(0 if files and clean == files else 1)
PY
