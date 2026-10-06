#!/usr/bin/env python3
"""Pinned SQLite fixtures for the storage review (all files stay under target/tmp)."""
import argparse
import math
from pathlib import Path
import random
import shutil
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
O2 = ROOT / ".oracles/build/sqlite3"


def run(binary, db, sql):
    return subprocess.run([str(binary), "-batch", str(db)],
                          input=".mode list\n" + sql + "\n", text=True,
                          capture_output=True, timeout=30)


def ok(binary, db, sql):
    result = run(binary, db, sql)
    assert result.returncode == 0 and not result.stderr, (sql, result.stderr)
    return result.stdout


def same(mica, actual, expected, sql):
    observed = ok(mica, actual, sql)
    wanted = ok(O2, expected, sql)
    assert observed == wanted, (sql, observed, wanted)


def short_records(mica, directory):
    count = 0
    defaults = ["'7'", "5", "-3", "NULL", "(('4.0'))", "(-2.5)",
                "x'3132'", "'words'", "1.00", "0002147483648", "0002147483647",
                "0x80000000", "0x10", "-0x80000000", "(-(-5))", "(+7)", "TRUE",
                "(CAST(5 AS TEXT))", "(-'7')", "-9223372036854775808", "(NULL)",
                '"hello"', "(-(-5.0))", "(CAST(0x80000000 AS INTEGER))", "FALSE"]
    for affinity in ["INTEGER", "TEXT", "REAL", "NUMERIC", "BLOB", ""]:
        for default in defaults:
            base = directory / "short.db"
            base.unlink(missing_ok=True)
            # The first two rows physically omit c. The third stores its default.
            ok(O2, base, f"""
CREATE TABLE t(id INTEGER PRIMARY KEY, k TEXT UNIQUE);
INSERT INTO t VALUES(1,'a'),(2,'b');
ALTER TABLE t ADD COLUMN c {affinity} DEFAULT {default};
INSERT INTO t(id,k) VALUES(3,'c');
CREATE INDEX plain ON t(c);
CREATE UNIQUE INDEX uniq ON t(c,id);
CREATE INDEX partial ON t(c) WHERE c IS NOT NULL AND id%2=1;
CREATE INDEX expression ON t(coalesce(c,'nil')||':'||id);
CREATE TABLE log(event, id, kind, value);
CREATE TRIGGER td AFTER DELETE ON t BEGIN
 INSERT INTO log VALUES('delete',OLD.id,typeof(OLD.c),quote(OLD.c)); END;
CREATE TRIGGER tu AFTER UPDATE ON t BEGIN
 INSERT INTO log VALUES('update',OLD.id,typeof(OLD.c),quote(OLD.c)); END;
CREATE TRIGGER tbd BEFORE DELETE ON t BEGIN
 INSERT INTO log VALUES('before delete',OLD.id,typeof(OLD.c),quote(OLD.c)); END;
CREATE TRIGGER tbu BEFORE UPDATE ON t BEGIN
 INSERT INTO log VALUES('before update',OLD.id,typeof(OLD.c),quote(OLD.c)); END;
""")
            expected, actual = directory / "o.db", directory / "m.db"
            for path in [expected, actual]:
                shutil.copyfile(base, path)
            queries = """
SELECT id,typeof(c),quote(c) FROM t NOT INDEXED ORDER BY id;
SELECT id,typeof(c),quote(c) FROM t WHERE id=1;
SELECT id,typeof(c),quote(c) FROM t WHERE id IN (1,2,3) ORDER BY id;
SELECT count(*) FROM t WHERE c=7;
SELECT count(*) FROM t WHERE c='5';
SELECT count(*) FROM t WHERE c=4;
SELECT id,typeof(c),quote(c) FROM t INDEXED BY plain ORDER BY c,id;
SELECT id FROM t INDEXED BY uniq WHERE c IS NULL ORDER BY id;
SELECT id FROM t INDEXED BY plain WHERE c=7 ORDER BY id;
SELECT id,typeof(c),quote(c) FROM t INDEXED BY partial WHERE c IS NOT NULL AND id%2=1 ORDER BY c,id;
SELECT id FROM t INDEXED BY expression WHERE coalesce(c,'nil')||':'||id=coalesce(c,'nil')||':1';
SELECT * FROM log ORDER BY rowid;
PRAGMA integrity_check;
"""
            # Each mutation starts with the same short-record fixture.
            for change in ["", "DELETE FROM t WHERE id=2;", "DELETE FROM t WHERE id=1;",
                           "UPDATE t SET c='8' WHERE id=1;", "UPDATE t SET k='changed' WHERE id=2;",
                           "INSERT OR REPLACE INTO t(id,k) VALUES(4,'a');", "REINDEX;",
                           "BEGIN; DELETE FROM t WHERE id=1; UPDATE t SET c=9; ROLLBACK;"]:
                for path in [expected, actual]:
                    shutil.copyfile(base, path)
                try:
                    same(mica, actual, expected, change + queries)
                    assert ok(O2, actual, "PRAGMA integrity_check;") == "ok\n"
                    assert ok(O2, actual, queries) == ok(O2, expected, queries)
                except AssertionError as error:
                    raise AssertionError((affinity, default, change, error)) from error
            count += 1
    # A UNIQUE index consisting only of the newly added column must remove
    # the short conflicting row when REPLACE chooses the index conflict.
    for path in [expected, actual]:
        path.unlink()
        ok(O2, path, "CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES(1); "
                    "ALTER TABLE t ADD c INTEGER DEFAULT '7'; CREATE UNIQUE INDEX uc ON t(c);")
    same(mica, actual, expected, "INSERT OR REPLACE INTO t(id) VALUES(2); SELECT id,c FROM t; PRAGMA integrity_check;")
    assert ok(O2, actual, "PRAGMA integrity_check;") == "ok\n"
    # OP_RealAffinity restores integer storage, but must not coerce TEXT/BLOB
    # already present in a REAL column (permitted by SQLite's file format).
    for path in [expected, actual]:
        path.unlink()
        ok(O2, path, "CREATE TABLE t(id INTEGER PRIMARY KEY, c BLOB); "
                    "INSERT INTO t VALUES(1,'7'),(2,8),(3,x'3132'); CREATE INDEX tc ON t(c); "
                    "\n.dbconfig defensive off\nPRAGMA writable_schema=ON; "
                    "UPDATE sqlite_schema SET sql=replace(sql,'BLOB','REAL') WHERE name='t';")
    same(mica, actual, expected, "SELECT id,typeof(c),quote(c) FROM t ORDER BY id; "
                                "SELECT typeof(c),quote(c) FROM t WHERE id=1; DELETE FROM t WHERE id=1; REINDEX; PRAGMA integrity_check;")
    assert ok(O2, actual, "PRAGMA integrity_check;") == "ok\n"
    print(f"short records: {count} O2 fixtures, reads/mutations/indexes/triggers/reindex passed")


def missing_index(mica, directory):
    base = directory / "missing.db"
    ok(O2, base, """
CREATE TABLE t(id INTEGER PRIMARY KEY, k);
INSERT INTO t VALUES(1,'a'),(2,'b');
ALTER TABLE t ADD COLUMN c INTEGER DEFAULT '7';
CREATE INDEX good ON t(c);
CREATE INDEX bad ON t(c);
CREATE TABLE sentinel(v);
INSERT INTO sentinel VALUES(0);
""")
    root = int(ok(O2, base, "SELECT rootpage FROM sqlite_schema WHERE name='bad';"))
    page_size = int(ok(O2, base, "PRAGMA page_size;"))
    image = bytearray(base.read_bytes())
    page = bytearray(page_size)
    page[0] = 10  # valid empty index leaf, but expected entries are missing
    page[5:7] = (page_size % 65536).to_bytes(2, "big")
    image[(root-1)*page_size:root*page_size] = page
    base.write_bytes(image)
    for change in ["DELETE FROM t WHERE id=1;", "UPDATE t SET c=9 WHERE id=1;",
                   "INSERT OR REPLACE INTO t(id,k,c) VALUES(1,'z',8);"]:
        for explicit in [False, True]:
            actual, expected = directory / "m.db", directory / "o.db"
            for path in [actual, expected]:
                shutil.copyfile(base, path)
            prefix = "BEGIN; UPDATE sentinel SET v=1;" if explicit else ""
            suffix = "COMMIT;" if explicit else ""
            outputs = []
            for binary, path in [(mica, actual), (O2, expected)]:
                result = run(binary, path, prefix + change + suffix +
                             "SELECT id,c FROM t NOT INDEXED ORDER BY id; SELECT * FROM sentinel;")
                assert result.returncode == 1 and "database disk image is malformed (11)" in result.stderr, (change, result)
                outputs.append(result.stdout)
            assert outputs[0] == outputs[1], (change, outputs)
            assert ok(O2, actual, "PRAGMA integrity_check;") == ok(O2, expected, "PRAGMA integrity_check;")
            # The good index was visited before the missing one; its deletion
            # must be rolled back along with the statement.
            assert ok(O2, actual, "SELECT id FROM t INDEXED BY good WHERE c=7 ORDER BY id;") == "1\n2\n"
    print("missing index: DELETE/UPDATE/REPLACE return CORRUPT; implicit/explicit rollback passed")


def misordered_index(mica, directory):
    """Equal-key entries out of rowid order, and keys out of order: deletion seeks the whole
    (key, rowid) entry, so it fails or succeeds where SQLite does (OP_IdxDelete)."""
    for rows, order, change, fails in [
        ("(1,'x'),(2,'x'),(3,'x')", [0, 2, 1], "DELETE FROM t WHERE id=2;", True),
        ("(1,'b'),(2,'a'),(3,'a')", [2, 0, 1], "DELETE FROM t WHERE id=3;", False),
    ]:
        base = directory / "misordered.db"
        base.unlink(missing_ok=True)
        ok(O2, base, "PRAGMA page_size=512; CREATE TABLE t(id INTEGER PRIMARY KEY, k);"
           "CREATE INDEX ix ON t(k); CREATE TABLE sentinel(v); INSERT INTO sentinel VALUES(0);"
           f"INSERT INTO t VALUES{rows};")
        root = int(ok(O2, base, "SELECT rootpage FROM sqlite_schema WHERE name='ix';"))
        image = bytearray(base.read_bytes())
        start = (root - 1) * 512
        assert image[start] == 10 and int.from_bytes(image[start + 3:start + 5], "big") == 3
        pointers = [bytes(image[start + 8 + 2 * i:start + 10 + 2 * i]) for i in range(3)]
        for i, j in enumerate(order):
            image[start + 8 + 2 * i:start + 10 + 2 * i] = pointers[j]
        base.write_bytes(image)
        for explicit in [False, True]:
            actual, expected = directory / "m.db", directory / "o.db"
            for path in [actual, expected]:
                shutil.copyfile(base, path)
            prefix = "BEGIN; UPDATE sentinel SET v=1;" if explicit else ""
            suffix = "COMMIT;" if explicit else ""
            outputs = []
            for binary, path in [(mica, actual), (O2, expected)]:
                result = run(binary, path, prefix + change + suffix +
                             "SELECT id,k FROM t NOT INDEXED ORDER BY id; SELECT * FROM sentinel;")
                if fails:
                    assert result.returncode == 1 and "database disk image is malformed (11)" in result.stderr, (change, result)
                else:
                    assert result.returncode == 0 and not result.stderr, (change, result)
                outputs.append(result.stdout)
            assert outputs[0] == outputs[1], (change, outputs)
            check = "SELECT id,k FROM t NOT INDEXED ORDER BY id; SELECT * FROM sentinel; PRAGMA integrity_check;"
            assert run(O2, actual, check).stdout == run(O2, expected, check).stdout, change
    print("misordered index: entry seeks fail and succeed as in SQLite; statement rollback passed")


UPDATE_SCHEMA = """
CREATE TABLE t(id INTEGER PRIMARY KEY, u, n NUMERIC, r REAL, i INTEGER, x TEXT,
               c TEXT COLLATE NOCASE, d TEXT COLLATE RTRIM, e, f, g);
CREATE INDEX iu ON t(u);
CREATE INDEX inum ON t(n);
CREATE INDEX ir ON t(r);
CREATE INDEX ii ON t(i);
CREATE INDEX ix ON t(x);
CREATE INDEX ic ON t(c);
CREATE INDEX idr ON t(d);
CREATE INDEX ie ON t(abs(e), e);
CREATE INDEX ipart ON t(e) WHERE e > 0;
CREATE INDEX im ON t(u, n DESC);
CREATE UNIQUE INDEX iuq ON t(g);
INSERT INTO t VALUES(1, 1, 1, 1, 1, 'a', 'Key', 'a', 1, 0, 5),
                    (2, 2, 2.5, 2.5, 2, 'b', 'key2', 'b', -2, 0, 6),
                    (3, 'w', '3', 3, 3, 'c', 'kEy3', 'c ', 3.0, 0, 7.5);
CREATE TABLE log(n INTEGER PRIMARY KEY, v);
CREATE TRIGGER tr AFTER UPDATE OF f ON t WHEN NEW.id = 1 AND NEW.f = 9 BEGIN
  UPDATE t SET u = u + 0.0, e = e * 1.0 WHERE id = 2;
  INSERT INTO log(v) VALUES(NEW.id);
END;
"""

# Covering reads of every index: O2 takes the values from the index records, so a skipped
# rewrite that left an old representation (INTEGER 1 for REAL 1.0, 'Key' for 'KEY' under NOCASE,
# 'a' for 'a  ' under RTRIM) shows here; Mica's own INDEXED BY reads take the values from the
# table and its integrity_check compares 1 and 1.0 as equal. (0.0 and -0.0 are not visible to
# SQL in SQLite; the engine test update_index_entries.rs checks their bits.)
UPDATE_READS = [
    ("iu", "SELECT u, typeof(u), quote(u), hex(u), rowid FROM t INDEXED BY iu ORDER BY u, rowid"),
    ("inum", "SELECT n, typeof(n), quote(n), hex(n), rowid FROM t INDEXED BY inum ORDER BY n, rowid"),
    ("ir", "SELECT r, typeof(r), quote(r), hex(r), rowid FROM t INDEXED BY ir ORDER BY r, rowid"),
    ("ii", "SELECT i, typeof(i), quote(i), hex(i), rowid FROM t INDEXED BY ii ORDER BY i, rowid"),
    ("ix", "SELECT x, typeof(x), quote(x), hex(x), rowid FROM t INDEXED BY ix ORDER BY x, rowid"),
    ("ic", "SELECT c, typeof(c), hex(c), rowid FROM t INDEXED BY ic ORDER BY c, rowid"),
    ("idr", "SELECT d, typeof(d), hex(d), rowid FROM t INDEXED BY idr ORDER BY d, rowid"),
    ("ie", "SELECT abs(e), typeof(abs(e)), quote(abs(e)), e, typeof(e), quote(e), rowid "
           "FROM t INDEXED BY ie ORDER BY abs(e), e, rowid"),
    ("ipart", "SELECT e, typeof(e), quote(e), rowid FROM t INDEXED BY ipart WHERE e > 0 ORDER BY e, rowid"),
    ("im", "SELECT u, typeof(u), quote(u), n, typeof(n), quote(n), rowid FROM t INDEXED BY im "
           "ORDER BY u, n DESC, rowid"),
    ("iuq", "SELECT g, typeof(g), quote(g), rowid FROM t INDEXED BY iuq ORDER BY g"),
]
UPDATE_TABLE = ("SELECT id, quote(u), quote(n), quote(r), quote(i), quote(x), hex(c), hex(d), quote(e), "
                "quote(f), quote(g) FROM t NOT INDEXED ORDER BY id; SELECT * FROM log;")
UPDATE_STEPS = [
    "UPDATE t SET f = f + 1;",                        # no index column changes
    "UPDATE t SET u = 1.0, g = 5.0 WHERE id = 1;",    # INTEGER -> REAL, equal values
    "UPDATE t SET u = 1 WHERE id = 1;",               # REAL -> INTEGER
    "UPDATE t SET n = 1.0, r = 1, i = 1.0, x = 1 WHERE id = 1;",  # affinity keeps the stored form
    "UPDATE t SET n = '2.5', r = '2.5', x = 2 WHERE id = 2;",
    "UPDATE t SET c = 'KEY', d = 'a  ' WHERE id = 1;",  # equal under NOCASE / RTRIM, other bytes
    "UPDATE t SET d = 'c' WHERE id = 3;",
    "UPDATE t SET e = 3 WHERE id = 3;",               # REAL 3.0 -> INTEGER 3 (expression and partial)
    "UPDATE t SET e = -1 WHERE id = 1;",              # abs(e) equal, e changes; leaves the partial index
    "UPDATE t SET e = 1.0 WHERE id = 1;",             # enters the partial index
    "UPDATE t SET f = 9 WHERE id IN (1, 2);",         # the trigger rewrites row 2 before it is updated
    "UPDATE t SET u = u, n = n, r = r, i = i, x = x, c = c, d = d, e = e, g = g;",
]


def update_index_entries(mica, directory):
    """UPDATE rewrites exactly the index entries whose stored form changes (P2): after each
    statement O2 reads the indexes of the database Mica updated, through covering scans, and
    must see what it sees in the database it updated itself."""
    base = directory / "update.db"
    ok(O2, base, UPDATE_SCHEMA)
    for name, query in UPDATE_READS:
        plan = ok(O2, base, "EXPLAIN QUERY PLAN " + query + ";")
        assert f"USING COVERING INDEX {name}" in plan, (name, plan)
    actual, expected = directory / "m.db", directory / "o.db"
    for path in [actual, expected]:
        shutil.copyfile(base, path)
    reads = "".join(query + ";\n" for _, query in UPDATE_READS) + "PRAGMA integrity_check;"
    for step in UPDATE_STEPS:
        ok(mica, actual, step)
        ok(O2, expected, step)
        assert ok(O2, actual, reads) == ok(O2, expected, reads), step
        assert ok(mica, actual, UPDATE_TABLE) == ok(O2, expected, UPDATE_TABLE), step
    # Negative control: an implementation that skipped the INTEGER -> REAL rewrite would leave the
    # old index record. Restore the iu leaf to its bytes from before Mica's UPDATE: O2's covering
    # read must now differ, while integrity_check (numeric comparison) still passes.
    stale = directory / "stale.db"
    shutil.copyfile(base, stale)
    shutil.copyfile(base, expected)
    page_size = int(ok(O2, base, "PRAGMA page_size;"))
    root = int(ok(O2, base, "SELECT rootpage FROM sqlite_schema WHERE name='iu';"))
    span = slice((root - 1) * page_size, root * page_size)
    before = bytes(stale.read_bytes()[span])
    assert before[0] == 10, "iu must be a single leaf page"
    step = UPDATE_STEPS[1]
    ok(mica, stale, step)
    ok(O2, expected, step)
    image = bytearray(stale.read_bytes())
    image[span] = before
    stale.write_bytes(image)
    covering = UPDATE_READS[0][1] + ";"
    assert ok(O2, stale, covering) != ok(O2, expected, covering), "stale entry not detected"
    assert ok(O2, stale, "PRAGMA integrity_check;") == "ok\n"
    print("update index entries: O2 covering reads of every index match after each UPDATE; "
          "a stale entry is detected")


def statistics(mica, directory):
    base = directory / "statistics.db"
    ok(O2, base, """
CREATE TABLE T(a);
CREATE INDEX TI ON T(a);
INSERT INTO T VALUES(1),(2);
CREATE TABLE keep(a);
CREATE INDEX kx ON keep(a);
INSERT INTO keep VALUES(3);
CREATE VIEW v AS SELECT 1;
ANALYZE;
INSERT INTO sqlite_stat1 VALUES('t','ti','1'),('v',NULL,'1');
CREATE TABLE st2(tbl,idx,sampleno,sample);
CREATE TABLE st3(tbl,idx,neq,nlt,ndlt,sample);
CREATE TABLE st4(tbl,idx,neq,nlt,ndlt,sample);
INSERT INTO st2 VALUES('T','TI',0,1),('keep','kx',0,2),('t','ti',0,3);
INSERT INTO st3 VALUES('T','TI',1,0,0,1),('keep','kx',1,0,0,2),('t','ti',1,0,0,3);
INSERT INTO st4 SELECT * FROM st3;
.dbconfig defensive off
PRAGMA writable_schema=ON;
UPDATE sqlite_schema SET name='sqlite_stat2',tbl_name='sqlite_stat2',sql=replace(sql,'st2','sqlite_stat2') WHERE name='st2';
UPDATE sqlite_schema SET name='sqlite_stat3',tbl_name='sqlite_stat3',sql=replace(sql,'st3','sqlite_stat3') WHERE name='st3';
UPDATE sqlite_schema SET name='sqlite_stat4',tbl_name='sqlite_stat4',sql=replace(sql,'st4','sqlite_stat4') WHERE name='st4';
""")
    queries = "SELECT name,tbl_name FROM sqlite_schema ORDER BY name;"
    queries += "".join(f"SELECT * FROM sqlite_stat{i} ORDER BY rowid;" for i in range(1, 5))
    queries += "PRAGMA integrity_check; SELECT changes(),total_changes();"
    for change in ["DROP INDEX ti;", "DROP TABLE t;", "DROP INDEX TI; DROP TABLE T;",
                   "DROP VIEW v;", "BEGIN; DROP INDEX TI; DROP TABLE T; ROLLBACK;"]:
        actual, expected = directory / "m.db", directory / "o.db"
        for path in [actual, expected]:
            shutil.copyfile(base, path)
        same(mica, actual, expected, change + queries)
        assert ok(O2, actual, "PRAGMA integrity_check;") == "ok\n"
    # O2 fails the whole DROP if a statistics table cannot be modified. In
    # particular a view must not leave stat1 partly cleared or T partly dropped.
    for kind in ["view", "generated"]:
        fixture = directory / f"stats-{kind}.db"
        ok(O2, fixture, "CREATE TABLE T(a); INSERT INTO T VALUES(1); ANALYZE;" +
           ("CREATE VIEW st4 AS SELECT 'T' tbl,NULL idx,'1' stat;" if kind == "view" else
            "CREATE TABLE st4(tbl,idx,stat,g AS (stat) VIRTUAL); INSERT INTO st4(tbl,idx,stat) VALUES('T',NULL,'1');") +
           "\n.dbconfig defensive off\nPRAGMA writable_schema=ON; "
           "UPDATE sqlite_schema SET name='sqlite_stat4',tbl_name='sqlite_stat4',sql=replace(sql,'st4','sqlite_stat4') WHERE name='st4';")
        for change in ["DROP TABLE T;", "BEGIN; DROP TABLE T; COMMIT;"]:
            for path in [actual, expected]:
                shutil.copyfile(fixture, path)
            before = actual.read_bytes()
            result = run(mica, actual, change)
            assert result.returncode == 1 and "sqlite_stat4" in result.stderr, result
            assert actual.read_bytes() == before, "refused DROP changed the file"
            reference = run(O2, expected, change)
            if kind == "view":
                assert reference.returncode == 1 and "because it is a view" in reference.stderr, reference
                assert expected.read_bytes() == before
            else:
                # SQLite can write generated-column tables; Mica already refuses
                # them, so its DROP must fail atomically rather than skip cleanup.
                assert reference.returncode == 0, reference
                assert ok(O2, expected, "SELECT count(*) FROM sqlite_stat4;") == "0\n"
    print("statistics: stat1/2/3/4 DROP cleanup, name case, rollback and unwritable-table atomicity passed")


def shell_quote(mica, _directory):
    values = ["-497.971477720083896", "375.350052288264578", "-816.922276316576",
              "0.1", "2.5", "0.0", "-0.0", "1e300", "1e-300", "1e999", "-1e999",
              "5e-324", "2.2250738585072014e-308", "1.7976931348623157e308"]
    for power in [2**53, 2**63, 1e-4, 1e20]:
        value = float(power)
        for neighbour in [math.nextafter(value, -math.inf), value, math.nextafter(value, math.inf)]:
            values.extend([repr(neighbour), repr(-neighbour)])
    rng = random.Random(34501)
    for _ in range(256):
        value = struct.unpack(">d", rng.getrandbits(64).to_bytes(8, "big"))[0]
        if math.isfinite(value):
            values.append(repr(value))
    sql = ".mode quote\n" + "\n".join(f"SELECT {value};" for value in values)
    same(mica, ":memory:", ":memory:", sql)
    # The SQL quote() function and ordinary list-mode rendering retain their
    # separate SQLite semantics.
    sql = "\n".join(f"SELECT quote({value}), {value};" for value in values)
    same(mica, ":memory:", ":memory:", sql)
    print(f"shell quote: {len(values)} REAL values match O2 byte-for-byte; SQL quote/list unchanged")


def hot_journal(image):
    """A hot rollback journal in SQLite's format holding every page of IMAGE."""
    ps = int.from_bytes(image[16:18], "big")
    count = len(image) // ps
    nonce = 0x1234567
    journal = bytearray(bytes.fromhex("d9d505f920a163d7") + count.to_bytes(4, "big")
                        + nonce.to_bytes(4, "big") + count.to_bytes(4, "big")
                        + (512).to_bytes(4, "big") + ps.to_bytes(4, "big"))
    journal += bytes(512 - len(journal))
    for page in range(1, count + 1):
        data = image[(page - 1) * ps:page * ps]
        checksum, i = nonce, ps - 200
        while i > 0:
            checksum, i = (checksum + data[i]) & 0xffffffff, i - 200
        journal += page.to_bytes(4, "big") + data + checksum.to_bytes(4, "big")
    return bytes(journal)


def recovery_page_size(mica, directory):
    # A legacy-header file (offset 92 != 24, stale size at 28) with 512-byte pages, crashed
    # either inside SQLite's "PRAGMA page_size=4096; VACUUM" or with an unreadable page-size
    # field in page 1. The page count after playback must use the recovered page size.
    pre = directory / "pre.db"
    ok(O2, pre, "PRAGMA page_size=512; CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT);"
       " CREATE INDEX tv ON t(v); WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i+1"
       " FROM c WHERE i<300) INSERT INTO t(v) SELECT printf('%0100d', i) FROM c;")
    image = bytearray(pre.read_bytes())
    image[92:96] = (int.from_bytes(image[24:28], "big") + 7).to_bytes(4, "big")
    image[28:32] = (2).to_bytes(4, "big")
    post = directory / "post.db"
    post.write_bytes(image)
    ok(O2, post, "PRAGMA page_size=4096; VACUUM;")
    zeroed = bytearray(image)
    zeroed[16:18] = b"\0\0"
    journal = hot_journal(bytes(image))
    cases = 0
    for name, crashed in [("vacuum", post.read_bytes()), ("zeroed", bytes(zeroed))]:
        for sql in ["SELECT count(*) FROM t; PRAGMA page_count;",
                    "INSERT INTO t(v) VALUES('new'); SELECT count(*) FROM t; PRAGMA page_count;"]:
            results = []
            for engine in (mica, O2):
                work = directory / f"{name}-{cases}-{len(results)}"
                work.mkdir()
                db = work / "x.db"
                db.write_bytes(crashed)
                (work / "x.db-journal").write_bytes(journal)
                output = ok(engine, db, sql)
                data = db.read_bytes()
                assert ok(O2, db, "PRAGMA integrity_check;") == "ok\n", (name, sql, engine)
                results.append((output, len(data), data[28:32]))
            assert results[0] == results[1], (name, sql, results)
            cases += 1
    print(f"recovery page size: {cases} crash images recover, count and commit like O2")


def recovery_image(ps, pages):
    """Identical to the MemoryVfs regression's synthetic database bytes."""
    db = bytearray(b"D" * (ps * pages))
    db[:ps] = bytes(ps)
    db[:16] = b"SQLite format 3\0"
    db[16:18] = (1 if ps == 65536 else ps).to_bytes(2, "big")
    db[18:24] = bytes([1, 1, 0, 64, 32, 32])
    for offset, value in [(24, 1), (28, pages), (44, 4), (56, 1), (92, 1), (96, 3045001)]:
        db[offset:offset + 4] = value.to_bytes(4, "big")
    db[100] = 13
    db[105:107] = (ps % 65536).to_bytes(2, "big")
    return bytes(db)


def recovery_journal(ps, sector, nrec):
    journal = bytearray(bytes.fromhex("d9d505f920a163d7") + struct.pack(">IIIII", nrec, 42, 2, sector, ps))
    journal += bytes(sector - len(journal))
    page = b"Z" * ps
    checksum = (42 + sum(page[i] for i in range(ps - 200, 0, -200))) & 0xffffffff
    return bytes(journal) + struct.pack(">I", 2) + page + struct.pack(">I", checksum)


def recovery_compare(mica, directory, db, journal, expected_db, expected_journal=None, extra=None):
    """Recover identical bytes with O2 first, pin its files, then compare Mica."""
    snapshots = []
    for label, engine in [("o", O2), ("m", mica)]:
        work = directory / label
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir()
        (work / "x.db").write_bytes(db)
        (work / "x.db-journal").write_bytes(journal)
        for name, data in (extra or {}).items():
            (work / name).write_bytes(data)
        result = subprocess.run([str(engine), "-batch", "x.db"], cwd=work,
                                input="SELECT count(*) FROM sqlite_schema;\n", text=True,
                                capture_output=True, timeout=30)
        assert result.returncode in (0, 1), result
        files = {p.name: p.read_bytes() for p in work.iterdir() if p.is_file()}
        assert files.get("x.db") == expected_db, (label, len(files.get("x.db", b"")), len(expected_db or b""))
        assert files.get("x.db-journal") == expected_journal, (label, "journal state")
        snapshots.append(files)
    assert snapshots[0] == snapshots[1], "recovered files differ"
    return snapshots[0]


def recovery_short_sector(mica, directory):
    count = 0
    for ps in [512, 4096, 65536]:
        for sector in [512, 4096, 65536]:
            for nrec in [0, 1, 0xffffffff]:
                for cut in [28, 511, 512, 513, sector - 1, sector, sector + ps + 7, sector + ps + 8]:
                    db = recovery_image(ps, 4)
                    journal = recovery_journal(ps, sector, nrec)[:cut]
                    expected = bytearray(db[:2 * ps] if cut >= 512 else db)
                    if cut >= 512 and nrec and cut >= sector + ps + 8:
                        expected[ps:2 * ps] = b"Z" * ps
                    recovery_compare(mica, directory, db, journal, bytes(expected))
                    count += 1
    print(f"recovery short sector: {count} O2 byte comparisons passed")


def recovery_super_pointer(name, valid_checksum=True):
    checksum = (sum(b if b < 128 else b - 256 for b in name) + (not valid_checksum)) & 0xffffffff
    return struct.pack(">I", 0x40000000 // 512 + 1) + name + struct.pack(">II", len(name), checksum) + bytes.fromhex("d9d505f920a163d7")


def recovery_empty_super(mica, directory):
    for contents in [None, b""]:
        db = recovery_image(512, 4)
        journal = recovery_journal(512, 512, 1) + recovery_super_pointer(b"mj")
        recovery_compare(mica, directory, db, journal, db, extra={} if contents is None else {"mj": contents})
    print("recovery empty super: missing/zero-byte super-journal preserves commit, O2 matches")


def recovery_non_hot(mica, directory):
    count = 0
    for db in [b"", recovery_image(512, 2)]:
        for journal in [b"", b"\0", bytes(512), b"\1"]:
            untouched = not journal or (bool(db) and journal[0] == 0)
            recovery_compare(mica, directory, db, journal, db, journal if untouched else None)
            count += 1
    print(f"recovery non-hot: {count} empty DB/empty journal/first-byte cases match O2")


def recovery_non_utf8_super(mica, directory):
    for name, valid, rollback in [(b"\xff-mj", True, False), (b"\xc3(", True, False),
                                  (b"\xff-mj", False, True), (b"\0\xff", True, True),
                                  (b"mj\0\xff", True, False)]:
        db = recovery_image(512, 4)
        journal = recovery_journal(512, 512, 1) + recovery_super_pointer(name, valid)
        expected = db[:512] + b"Z" * 512 if rollback else db
        recovery_compare(mica, directory, db, journal, expected)
    print("recovery non-UTF8 super: 5 raw-name/checksum/NUL cases match O2")


def recovery_delete_super(mica, directory):
    cases = [(b"missing\0", b"mj", True, True, False),
             (b"\0\0", b"mj", True, False, False),
             (b"x.db-journal\0", b"mj", True, False, False),
             (b"j\0", b"mj", True, False, True),
             (b"j", b"mj", True, False, False),
             (b"missing\0j", b"mj", True, False, True),
             (b"j\0k\0", b"other", True, False, False),
             (b"j\0k\0", b"mj", False, False, False),
             (b"j\0k\0", b"mj", True, True, False),
             (b"k\0j\0", b"mj\0ignored", True, False, True)]
    db = recovery_image(512, 4)
    expected = db[:512] + b"Z" * 512
    for listing, name, valid, empty, keep in cases:
        journal = recovery_journal(512, 512, 1) + recovery_super_pointer(b"mj")
        child = b"" if empty else bytes(512) + recovery_super_pointer(name, valid)
        files = recovery_compare(mica, directory, db, journal, expected,
                                 extra={"mj": listing, "j": child, "k": bytes([1, 2, 3])})
        assert ("mj" in files) == keep, listing
    journal = recovery_journal(512, 512, 1) + recovery_super_pointer(b"x.db")
    recovery_compare(mica, directory, db, journal, None)
    print(f"recovery delete super: {len(cases) + 1} child-list/back-pointer/self-reference cases match O2")


def recovery_partial_page(mica, directory):
    count = 0
    for ps in [512, 4096, 65536]:
        for length in [ps - 1, ps, ps + 1, 2 * ps - 100, 2 * ps - 1, 2 * ps, 2 * ps + 1, 3 * ps]:
            for nrec in [0, 1, 0xffffffff]:
                db = recovery_image(ps, 3)[:length]
                journal = recovery_journal(ps, 512, nrec)
                expected = db
                if length > 2 * ps or length <= ps:
                    expected = (expected + bytes(2 * ps))[:2 * ps]
                if nrec:
                    expected = expected[:ps] + bytes(max(0, ps - len(expected))) + b"Z" * ps
                recovery_compare(mica, directory, db, journal, expected)
                count += 1
    print(f"recovery partial page: {count} shrink/extend/partial/final-page cases match O2")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--mica", type=Path, required=True)
    parser.add_argument("case", choices=["short-records", "missing-index", "misordered-index", "update-index-entries", "statistics", "shell-quote",
                                           "recovery-page-size", "recovery-short-sector", "recovery-empty-super",
                                           "recovery-non-hot", "recovery-non-utf8-super", "recovery-delete-super",
                                           "recovery-partial-page"])
    args = parser.parse_args()
    temporary = ROOT / "target/tmp"
    temporary.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="storage-review-", dir=temporary) as work:
        {"short-records": short_records, "missing-index": missing_index,
         "misordered-index": misordered_index, "update-index-entries": update_index_entries,
         "statistics": statistics, "shell-quote": shell_quote,
         "recovery-page-size": recovery_page_size,
         "recovery-short-sector": recovery_short_sector,
         "recovery-empty-super": recovery_empty_super, "recovery-non-hot": recovery_non_hot,
         "recovery-non-utf8-super": recovery_non_utf8_super,
         "recovery-delete-super": recovery_delete_super,
         "recovery-partial-page": recovery_partial_page}[args.case](args.mica.resolve(), Path(work))


if __name__ == "__main__":
    main()
