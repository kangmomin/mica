#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
python3 "$ROOT/tests/fixtures/foreign.py" --generate "${1:-$ROOT/target/tmp/fixtures}"
