#!/usr/bin/env bash
# Reproduce the O4 baseline (docs/contracts/oracles.md): the upstream sqllogictest runner linked
# against O2 verifies every O1 file. Expected: 622 files, 5,939,879 records executed, 0 errors.
# Run scripts/fetch-oracles.sh && scripts/build-oracle.sh first. Logs land in .oracles/o4-baseline/.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SLT_TEST="$ROOT/.oracles/sqllogictest/test"
REF="$ROOT/.oracles/build/slt-ref"
LOGS="$ROOT/.oracles/o4-baseline"
JOBS="${JOBS:-8}"

rm -rf "$LOGS"
mkdir -p "$LOGS"
cd "$SLT_TEST"
start=$(date +%s)
find . -name '*.test' -printf '%P\n' | sort | REF="$REF" LOGS="$LOGS" xargs -P "$JOBS" -I{} sh -c \
  '"$REF" --connection "" --verify "{}" > "$LOGS/$(echo "{}" | tr / _).log" 2>&1; echo "{} $?"' \
  > "$LOGS/exit-codes.txt"
elapsed=$(( $(date +%s) - start ))

files=$(wc -l < "$LOGS/exit-codes.txt")
failed=$(awk '$2 != 0' "$LOGS/exit-codes.txt" | wc -l)
read -r errors tests < <(cat "$LOGS"/*.log | awk '/errors out of/ {e += $1; t += $5} END {print e + 0, t + 0}')
echo "O4 baseline: files=$files failed_runs=$failed errors=$errors records=$tests (${elapsed}s, $JOBS jobs)"
[[ "$files" -eq 622 && "$failed" -eq 0 && "$errors" -eq 0 && "$tests" -eq 5939879 ]]
