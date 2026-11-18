# Foreign SQLite fixtures

Run `bash tests/fixtures/make-fixtures.sh` to generate the databases under
`target/tmp/fixtures`. `python3 tests/fixtures/foreign.py --mica target/release/mica`
generates a private set, checks it and removes it. `cargo test -p mica-cli --test
foreign` runs this matrix and the lazy-opening matrix (`lazy.py`). No system
SQLite library is used: all schema/data creation and reference queries use the
pinned `.oracles/build/sqlite3` binary.

The matrix reads every supported table in rowid order, comparing the storage
class and complete text/blob bytes (including NUL), plus numeric values. It checks
raw schema rows, cookies, byte preservation on reads/refused writes, supported
writes and O2 integrity after modifications and safe drops. The mixed application
includes ordinary/expression/partial indexes, views, triggers, AUTOINCREMENT,
foreign keys, STRICT, generated and WITHOUT ROWID tables, overflow and a freelist.

The pinned default O2 has no creatable virtual-table module (FTS5 is not enabled).
The virtual fixture therefore uses O2's `writable_schema` writer to persist an FTS5
declaration and a representative shadow table. This checks catalog isolation and
shadow protection, not FTS execution. No raw database bytes are synthesized for
this fixture. O2 rejects RETURNING inside a trigger; the RETURNING fixture instead
uses an O2 INSERT RETURNING, and separately pins that trigger rejection.

`lazy.py` deliberately damages copies of an O2 database to compare error phase,
message and code, continuation after errors, partial final pages, and new-path
creation timing. Auto-vacuum files are preserved read-only; UTF-16 schema metadata
is decoded while execution is explicitly rejected because the frozen storage
layer's comparisons and records require UTF-8.
