#!/usr/bin/env bash
# Engineering-quality gates every change must pass (docs/contracts/gates.md, Gate D):
#   D1 rustfmt, D2 clippy -D warnings, D3 tests with a locked lockfile,
#   D4 `#![forbid(unsafe_code)]` in engine crates, D5 no third-party normal dependencies in
#   engine crates, D8 engine crates (and mica-wasm, once it exists) build for wasm32;
#   plus the static checks of the T0c scenario files (scripts/check-scenarios.py).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

ENGINE_CRATES=(mica-types mica-sql mica-storage mica-engine)

step() { printf '\n== %s\n' "$*"; }

members="$(cargo metadata --format-version 1 --no-deps | python3 -c '
import json, sys
print("\n".join(p["name"] for p in json.load(sys.stdin)["packages"]))')"
has_member() { grep -qx "$1" <<<"$members"; }

step "D1 rustfmt"
cargo fmt --all -- --check

step "D2 clippy"
cargo clippy --workspace --all-targets --locked -- -D warnings

step "D3 tests"
cargo test --workspace --locked

step "D4 forbid(unsafe_code) in engine crates"
for crate in "${ENGINE_CRATES[@]}"; do
  has_member "$crate" || continue
  grep -q '^#!\[forbid(unsafe_code)\]' "crates/$crate/src/lib.rs" || { echo "missing in $crate"; exit 1; }
done

step "D5 engine crates depend on std and workspace crates only"
for crate in "${ENGINE_CRATES[@]}"; do
  has_member "$crate" || continue
  foreign="$(cargo tree -e normal -p "$crate" --prefix none --format '{p}' | sort -u | grep -v '^mica-' || true)"
  if [[ -n "$foreign" ]]; then
    echo "$crate has third-party normal dependencies:"; echo "$foreign"; exit 1
  fi
done

step "engine source keeps host services behind Vfs"
# U4 plan 3a(h): wasm compilation alone does not detect all forbidden std APIs.
python3 - <<'PY'
from pathlib import Path
import re

for crate in ("mica-types", "mica-sql", "mica-storage", "mica-engine"):
    for path in Path("crates", crate, "src").rglob("*.rs"):
        source = re.sub(r"/\*.*?\*/|//[^\n]*", "", path.read_text(), flags=re.S)
        direct = re.search(r"\bstd\s*::\s*(?:fs|time|env|thread|process)\b", source)
        grouped = any(re.search(r"\b(?:fs|time|env|thread|process)\b", group)
                      for group in re.findall(r"\buse\s+std\s*::\s*\{(.*?)\}\s*;", source, re.S))
        if direct or grouped:
            raise SystemExit(f"host service in engine source: {path}")
PY

step "D8 wasm32-unknown-unknown build"
wasm_pkgs=()
for crate in "${ENGINE_CRATES[@]}" mica-wasm; do
  has_member "$crate" && wasm_pkgs+=(-p "$crate")
done
cargo build --locked --target wasm32-unknown-unknown "${wasm_pkgs[@]}"

step "T0c scenario files: static checks (docs/contracts/scenarios)"
python3 scripts/check-scenarios.py --self-test

step "all gates passed"
