# AGENTS.md — working agreement for coding agents on Mica

Mica is a from-scratch, SQLite-compatible SQL database engine written in safe Rust.
Correctness is decided by external oracles, never by our own opinion:

- **O1** — the sqllogictest corpus at a pinned commit (`scripts/fetch-oracles.sh` → `.oracles/sqllogictest`).
- **O2** — SQLite 3.45.1 built from the official amalgamation with default compile options
  (`scripts/build-oracle.sh` → `.oracles/build/{sqlite3,libsqlite3.a,slt-ref}`).

The frozen Definition of Done lives in `docs/contracts/`. Never weaken a contract, a test, or an
oracle comparison to make something pass; report the conflict instead.

## Ground rules

1. **Engine crates** (`mica-types`, `mica-sql`, `mica-storage`, `mica-engine`) depend on `std` only
   and carry `#![forbid(unsafe_code)]`. They must build for `wasm32-unknown-unknown`, so they never
   touch `std::fs`, `std::time`, `std::thread`, `std::process` or `std::env` — I/O goes through the
   `Vfs` trait.
2. **Write scope.** Only edit the paths your task prompt assigns. The workspace `Cargo.toml`,
   `Cargo.lock`, `scripts/`, `docs/contracts/` and module registries (`lib.rs`, `mod.rs`) belong to
   the integrator; if you need a change there, say so in your report.
3. **Do not commit.** The integrator reviews, commits and merges every change.
4. **Tests first.** Every behaviour you add is pinned by a test that fails without it. Differential
   tests against O2 live in harness crates (`mica-fuzz`, `mica-slt`, `mica-oracle`), never as
   dev-dependencies of engine crates (that would compile the engine crate twice and split its types).
5. **No panics on any input.** Malformed SQL, corrupt database files and hostile WAL contents return
   an `Error`. Engine crates avoid `unwrap`/`expect`/indexing that can fail on external data, and use
   checked or explicitly wrapping arithmetic wherever SQLite semantics define the result.
6. **SQLite is the specification.** For in-scope behaviour (see `docs/COMPATIBILITY.md`) match
   SQLite 3.45.1 exactly. When in doubt, ask O2 (`.oracles/build/sqlite3 :memory: "…"`) and cite the
   SQLite source (`sqlite3.c:<line>`) or documentation section next to the code that reproduces it.

## Commands

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p mica-wasm --target wasm32-unknown-unknown   # once the crate exists
scripts/fetch-oracles.sh && scripts/build-oracle.sh        # oracles into .oracles/
```

## Style

- Rust 2024 edition, rustfmt defaults, clippy clean.
- Public items get doc comments that explain intent and invariants; reproduce-SQLite code cites its source.
- Small modules with one owner; errors carry an SQLite primary result code.
