#!/usr/bin/env bash
# Download the pinned external oracles (see docs/contracts/oracles.md).
#   O1  sqllogictest corpus  — gregrahn/sqllogictest @ c67f97bf…
#   O2  SQLite 3.45.1 amalgamation (official zip, sha256-verified)
# Everything lands in .oracles/ (git-ignored). Re-running is idempotent.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$ROOT/.oracles"
SLT_REPO="https://github.com/gregrahn/sqllogictest.git"
SLT_COMMIT="c67f97bf3ca7e590d12e073408bcacaf2ff0f3a0"
SQLITE_ZIP_URL="https://www.sqlite.org/2024/sqlite-amalgamation-3450100.zip"
SQLITE_ZIP_SHA256="5592243caf28b2cdef41e6ab58d25d653dfc53deded8450eb66072c929f030c4"

mkdir -p "$DEST"

if [[ ! -d "$DEST/sqllogictest/.git" ]] || [[ "$(git -C "$DEST/sqllogictest" rev-parse HEAD)" != "$SLT_COMMIT" ]]; then
  rm -rf "$DEST/sqllogictest"
  git init -q "$DEST/sqllogictest"
  git -C "$DEST/sqllogictest" remote add origin "$SLT_REPO"
  git -C "$DEST/sqllogictest" fetch -q --depth 1 origin "$SLT_COMMIT"
  git -C "$DEST/sqllogictest" checkout -q FETCH_HEAD
fi
test "$(git -C "$DEST/sqllogictest" rev-parse HEAD)" = "$SLT_COMMIT"
echo "O1 sqllogictest @ $SLT_COMMIT ($(find "$DEST/sqllogictest/test" -name '*.test' | wc -l) files)"

ZIP="$DEST/sqlite-amalgamation-3450100.zip"
if [[ ! -f "$ZIP" ]] || ! echo "$SQLITE_ZIP_SHA256  $ZIP" | sha256sum -c --quiet - 2>/dev/null; then
  curl -fsSL "$SQLITE_ZIP_URL" -o "$ZIP"
fi
echo "$SQLITE_ZIP_SHA256  $ZIP" | sha256sum -c --quiet -
rm -rf "$DEST/sqlite-amalgamation-3450100"
(cd "$DEST" && unzip -q -o "$ZIP")
echo "O2 sqlite-amalgamation-3450100 (sha256 ok)"
