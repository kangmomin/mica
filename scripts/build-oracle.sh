#!/usr/bin/env bash
# Build the pinned oracle binaries from .oracles/ (run fetch-oracles.sh first).
#   O2   libsqlite3.a + sqlite3 shell — default compile options (no -D flags)
#   O2i  sqlite3-dbstat              — O2 + SQLITE_ENABLE_DBSTAT_VTAB (page-visualizer checks only)
#   O4   slt-ref                     — upstream sqllogictest runner linked against O2
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$ROOT/.oracles/sqlite-amalgamation-3450100"
SLT="$ROOT/.oracles/sqllogictest/src"
OUT="$ROOT/.oracles/build"
EXPECTED_SOURCE_ID="2024-01-30 16:01:20 e876e51a0ed5c5b3126f52e532044363a014bc594cfefa87ffb5b82257cc467a"
CC="${CC:-gcc}"

mkdir -p "$OUT"
"$CC" -O2 -c "$SRC/sqlite3.c" -o "$OUT/sqlite3.o"
ar rcs "$OUT/libsqlite3.a" "$OUT/sqlite3.o"
"$CC" -O2 -I"$SRC" "$SRC/shell.c" "$OUT/sqlite3.o" -o "$OUT/sqlite3" -lpthread -ldl -lm
"$CC" -O2 -DSQLITE_ENABLE_DBSTAT_VTAB -I"$SRC" "$SRC/shell.c" "$SRC/sqlite3.c" -o "$OUT/sqlite3-dbstat" -lpthread -ldl -lm
"$CC" -O2 -DOMIT_ODBC=1 -I"$SRC" "$SLT/sqllogictest.c" "$SLT/md5.c" "$OUT/sqlite3.o" -o "$OUT/slt-ref" -lpthread -ldl -lm 2>/dev/null

got="$("$OUT/sqlite3" :memory: 'select sqlite_source_id()')"
if [[ "$got" != "$EXPECTED_SOURCE_ID" ]]; then
  echo "SOURCE_ID mismatch: $got" >&2
  exit 1
fi
"$OUT/sqlite3" :memory: 'PRAGMA compile_options' > "$OUT/compile_options.txt"
echo "O2 $("$OUT/sqlite3" :memory: 'select sqlite_version()') built in $OUT (compile options: $OUT/compile_options.txt)"
