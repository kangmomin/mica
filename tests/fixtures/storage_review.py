#!/usr/bin/env python3
"""Pinned SQLite fixtures for the storage review (all files stay under target/tmp)."""
import argparse
import math
from pathlib import Path
import random
import shutil
import struct
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from p2_observer import (ObserverError, assert_index_bytecode, assert_index_observer, observer_sql,
                         ok as p2_ok, run as p2_run, value_columns)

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
# All projected representations, including each expression in the composite index,
# must be observable. Expression-only and other-column partial indexes are also
# exercised independently below; adding the base column would hide a broken reader.
UPDATE_READS = [
    (name, observer_sql(name, terms, predicate, order))
    for name, terms, predicate, order in [
        ("iu", ["u"], "", None), ("inum", ["n"], "", None),
        ("ir", ["r"], "", None), ("ii", ["i"], "", None), ("ix", ["x"], "", None),
        ("ic", ["c"], "", None), ("idr", ["d"], "", None),
        ("ie", ["abs(e)", "e"], "", None), ("ipart", ["e"], "e > 0", None),
        ("im", ["u", "n"], "", ["u", "n DESC"]), ("iuq", ["g"], "", None),
    ]
]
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
    """P2 plan §3.1a: native outcomes plus O2's reads of the actual index records."""
    counts = {"scenarios": 0, "steps": 0, "observers": 0}
    table = (f"SELECT {value_columns(['id', 'u', 'n', 'r', 'i', 'x', 'c', 'd', 'e', 'f', 'g'])} "
             "FROM t NOT INDEXED ORDER BY id; SELECT * FROM log ORDER BY rowid;")
    update_case(mica, directory, counts, "original-sequence", UPDATE_SCHEMA,
                UPDATE_STEPS, UPDATE_READS, table=table)
    for case in update_cases():
        update_case(mica, directory, counts, **case)
    update_negative_controls(mica, directory)
    update_observer_rejection_controls()
    update_inherited_cases(mica, directory, counts)
    print(f"update index entries: {counts['scenarios']} scenarios, {counts['steps']} statement "
          f"prefixes, {counts['observers']} bytecode-verified O2 observers; "
          "3 stale-leaf, 3 table-read and 3 register-clobber rejection controls passed")


def update_snapshot(mica, actual, expected, reads, table, counts):
    assert p2_ok(mica, actual, table) == p2_ok(O2, expected, table), table
    for index, query in reads:
        for path in (actual, expected):
            assert_index_observer(O2, path, index, query)
            counts["observers"] += 1
        assert p2_ok(O2, actual, query) == p2_ok(O2, expected, query), (index, query)
    for binary, path in [(mica, actual), (O2, actual), (O2, expected)]:
        assert p2_ok(binary, path, "PRAGMA integrity_check;") == b"ok\n"


def update_case(mica, directory, counts, name, setup, steps, reads, *,
                columns=("id", "a", "b", "f"), table=None,
                prefix="PRAGMA recursive_triggers=ON;", errors=None):
    """Replay each prefix in one connection, then observe its committed file.

    Prefix replay keeps transaction state and cumulative counters, and exposes
    every intermediate result even when an error rolls back an entire transaction.
    """
    seed, actual, expected = [directory / name for name in ("seed.db", "m.db", "o.db")]
    seed.unlink(missing_ok=True)
    p2_ok(O2, seed, setup + "\nCREATE TABLE IF NOT EXISTS log(v);")
    table = table or (f"SELECT {value_columns(columns)} FROM t NOT INDEXED ORDER BY id;"
                      " SELECT * FROM log ORDER BY rowid;")
    native_reads = table + "\n" + "\n".join(query for _, query in reads) + "\nPRAGMA integrity_check;"
    script = prefix + "\n"
    errors = errors or [None] * len(steps)
    assert len(errors) == len(steps)
    for i, step in enumerate(steps):
        script += step + "\nSELECT changes(),total_changes();\n" + native_reads + "\n"
        for path in (actual, expected):
            shutil.copyfile(seed, path)
        try:
            observed = p2_run(mica, actual, script)
            wanted = p2_run(O2, expected, script)
            assert (observed.returncode, observed.stdout, observed.stderr) == (
                wanted.returncode, wanted.stdout, wanted.stderr), (observed, wanted)
            failures = [error for error in errors[:i + 1] if error]
            assert wanted.returncode == int(bool(failures)), wanted
            lines = wanted.stderr.decode().splitlines()
            assert len(lines) == len(failures), (lines, failures)
            assert all(message in line for line, message in zip(lines, failures)), (lines, failures)
            update_snapshot(mica, actual, expected, reads, table, counts)
        except AssertionError as error:
            raise AssertionError((name, i, step, error)) from error
        counts["steps"] += 1
    counts["scenarios"] += 1


def update_cases():
    """Each independent affinity/class transition starts from an O2-created file."""
    def case(name, ddl, steps, specs, rows="(1,1,1,0)", extra="", **kwargs):
        return dict(name=name, setup=(f"CREATE TABLE t(id INTEGER PRIMARY KEY,a,b,f); {ddl} "
                                      f"INSERT INTO t VALUES{rows}; {extra}"),
                    steps=steps, reads=[(ix, observer_sql(ix, terms, pred))
                                        for ix, terms, pred in specs], **kwargs)

    transitions = [("1", "1.0"), ("1.0", "1"), ("'1'", "1"), ("1", "'1'"),
                   ("0.0", "-0.0"), ("-0.0", "0.0")]
    for affinity in ["", "NUMERIC", "REAL", "INTEGER", "TEXT"]:
        for old, new in transitions:
            yield dict(name=f"affinity-{affinity or 'none'}-{old}-{new}",
                       setup=f"CREATE TABLE t(id INTEGER PRIMARY KEY,a {affinity},b,f); "
                             f"CREATE INDEX ia ON t(a); INSERT INTO t VALUES(1,{old},1,0);",
                       steps=[f"UPDATE t SET a={new};"], reads=[("ia", observer_sql("ia", ["a"]))])
    for old, new in [("NULL", "x'00FF'"), ("x'00FF'", "'Key'"), ("'Key'", "x'4B6579'"),
                     ("x'4B6579'", "NULL")]:
        yield case(f"mixed-{old}-{new}", "CREATE INDEX ia ON t(a);", [f"UPDATE t SET a={new};"],
                   [("ia", ["a"], "")], rows=f"(1,{old},1,0)")
    for name, expr, old, new in [
        ("abs-same", "abs(a)", "1", "-a"), ("abs-class", "abs(a)", "1", "1.0"),
        ("add-class", "a+0", "1", "1.0"), ("add-integer", "a+0", "1.0", "1"),
        ("nocase", "a COLLATE NOCASE", "'Key'", "'KEY'"),
        ("rtrim", "a COLLATE RTRIM", "'a'", "'a  '"),
        ("desc", "a DESC", "1", "1.0"), ("multi", "a,b DESC", "1", "1.0"),
        ("real-key-change", "a", "1", "2"),
    ]:
        terms = ["a", "b"] if name == "multi" else [expr if name.startswith(("abs", "add")) else "a"]
        yield case(name, f"CREATE INDEX ia ON t({expr});", [f"UPDATE t SET a={new};"],
                   [("ia", terms, "")], rows=f"(1,{old},1,0)")
    yield case("unique-class", "CREATE UNIQUE INDEX ia ON t(a);", ["UPDATE t SET a=1.0;"],
               [("ia", ["a"], "")])
    for name, key, predicate, steps in [
        ("partial-indexed", "a", "a>0", ["UPDATE t SET a=1.0;", "UPDATE t SET a=0;", "UPDATE t SET a=1;"]),
        ("partial-same-key", "abs(a)", "a>0", ["UPDATE t SET a=-a;", "UPDATE t SET a=-a;"]),
        ("partial-other", "a", "b>0", ["UPDATE t SET b=0;", "UPDATE t SET b=1;", "UPDATE t SET a=1.0;"]),
    ]:
        yield case(name, f"CREATE INDEX ia ON t({key}) WHERE {predicate};", steps,
                   [("ia", [key], predicate)])

    ddl = ("CREATE UNIQUE INDEX ia ON t(a); CREATE INDEX ib ON t(b DESC); "
           "CREATE INDEX ie ON t(abs(a)); CREATE INDEX ip ON t(a) WHERE b>0;")
    specs = [("ia", ["a"], ""), ("ib", ["b"], ""), ("ie", ["abs(a)"], ""), ("ip", ["a"], "b>0")]
    rows = "(1,1,10,0),(2,2,20,0),(3,3,-30,0)"
    for name, steps in [
        ("untouched", ["UPDATE t SET f=f+1;", "UPDATE t SET a=a,b=b;"]),
        ("rowid-ipk", ["UPDATE t SET id=id+100;"]),
        ("rowid-explicit", ["UPDATE t SET rowid=rowid+100;"]),
        ("replace-victim", ["UPDATE OR REPLACE t SET a=2 WHERE id=1;"]),
    ]:
        yield case(name, ddl, steps, specs, rows)
    for timing in ["BEFORE", "AFTER"]:
        for target in ["old.id", "old.id+1"]:
            for recursive in ["OFF", "ON"]:
                trigger = (f"CREATE TRIGGER tr {timing} UPDATE OF f ON t WHEN old.id=1 BEGIN "
                           f"UPDATE t SET a=a+100.0,b=-b WHERE id={target}; "
                           "INSERT INTO log VALUES(old.id); END;")
                yield case(f"trigger-{timing}-{target}-{recursive}", ddl, ["UPDATE t SET f=f+1;"],
                           specs, rows, extra="CREATE TABLE log(v); " + trigger,
                           prefix=f"PRAGMA recursive_triggers={recursive};")
    yield case("recursive-same-row", ddl, ["UPDATE t SET f=1 WHERE id=1;"], specs, rows,
               extra="CREATE TRIGGER tr AFTER UPDATE OF f ON t WHEN new.f<3 BEGIN "
                     "UPDATE t SET f=f+1,a=a+10.0,b=-b WHERE id=new.id; END;")
    for policy in ["IGNORE", "FAIL", "ROLLBACK", "ABORT", "REPLACE"]:
        error = "UNIQUE constraint failed: t.a (19)" if policy in {"FAIL", "ROLLBACK", "ABORT"} else None
        yield case(f"conflict-{policy}", ddl,
                   ["BEGIN; INSERT INTO log VALUES(99);",
                    f"UPDATE OR {policy} t SET a=9,b=b+1,f=f+1;", "COMMIT;"], specs, rows,
                   extra="CREATE TABLE log(v); CREATE TRIGGER tr AFTER UPDATE ON t BEGIN "
                         "INSERT INTO log VALUES(new.id); END;",
                   errors=[None, error, "cannot commit - no transaction is active" if policy == "ROLLBACK" else None])
        for kind in ["expression", "predicate"]:
            term, pred = ("abs(a)", "") if kind == "expression" else ("b", "abs(a)>0")
            bad = f"CREATE INDEX ie ON t({term})" + (f" WHERE {pred}" if pred else "") + ";"
            yield case(f"new-error-{kind}-{policy}", "CREATE INDEX ib ON t(b); " + bad,
                       ["BEGIN; INSERT INTO log VALUES(99);",
                        f"UPDATE OR {policy} t SET a=CASE WHEN id=2 THEN -9223372036854775808 ELSE a+10 END,b=b+1;",
                        "COMMIT;", "UPDATE t SET f=f+1;"],
                       [("ib", ["b"], ""), ("ie", [term], pred)], rows,
                       extra="CREATE TABLE log(v); CREATE TRIGGER tr BEFORE UPDATE OF a ON t BEGIN "
                             "INSERT INTO log VALUES(old.id); END;",
                       errors=[None, "integer overflow", None, None])

    for kind in ["rhs", "expression", "predicate"]:
        term = "CASE WHEN a>0 THEN zeroblob(a) ELSE NULL END" if kind == "expression" else "b"
        pred = "CASE WHEN a>0 THEN length(zeroblob(a)) ELSE 0 END>0" if kind == "predicate" else ""
        yield case(f"toobig-{kind}", "CREATE INDEX ib ON t(b); "
                   f"CREATE INDEX ie ON t({term})" + (f" WHERE {pred}" if pred else "") + ";",
                   ["UPDATE OR FAIL t SET " + ("f=zeroblob(1000000001)" if kind == "rhs" else "a=1000000001") + ";",
                    "UPDATE t SET f=f+1;"], [("ib", ["b"], ""), ("ie", [term], pred)],
                   rows="(1,0,1,0),(2,0,2,0)", errors=["string or blob too big (18)", None])

    # 1,000 references to one 1 MB value exceed SQLite's record limit without
    # allocating a gigabyte. The separate Rust test pins competing-error precedence.
    fields = [f"c{i}" for i in range(1000)]
    yield dict(name="toobig-table-record", setup=(
        f"CREATE TABLE t(id INTEGER PRIMARY KEY,a,b,f,p,{','.join(fields)}); "
        "CREATE INDEX ia ON t(a); CREATE INDEX ie ON t(abs(b)); "
        "INSERT INTO t(id,a,b,f,p) VALUES(1,1,1,0,zeroblob(1000000)),(2,2,2,0,x'02');"),
        steps=["UPDATE OR FAIL t SET b=b+1," + ",".join(f"{c}=p" for c in fields) + " WHERE id=1;",
               "UPDATE t SET f=f+1;"],
        reads=[("ia", observer_sql("ia", ["a"])), ("ie", observer_sql("ie", ["abs(b)"]))],
        columns=["id", "a", "b", "f", "length(p)", "length(c0)", "length(c999)"],
        errors=["string or blob too big (18)", None])
    yield dict(name="toobig-index-record", setup=(
        "CREATE TABLE t(id INTEGER PRIMARY KEY,a,b,f,p); CREATE INDEX ia ON t(a); "
        f"CREATE INDEX ip ON t({','.join(['p'] * 1000)}); "
        "INSERT INTO t VALUES(1,1,1,0,x'01'),(2,2,2,0,x'02');"),
        steps=["UPDATE OR FAIL t SET a=a+10,p=zeroblob(1000000) WHERE id=1;", "UPDATE t SET f=f+1;"],
        reads=[("ia", observer_sql("ia", ["a"])), ("ip", observer_sql("ip", ["p"]))],
        columns=["id", "a", "b", "f", "p"], errors=["string or blob too big (18)", None])


def update_negative_controls(mica, directory):
    for name, expr, predicate in [("plain", "a", ""), ("expression", "abs(a)", ""),
                                   ("partial-other", "a", "b>0")]:
        seed, actual, expected = [directory / f"negative-{part}.db" for part in ("seed", "m", "o")]
        seed.unlink(missing_ok=True)
        p2_ok(O2, seed, "CREATE TABLE t(id INTEGER PRIMARY KEY,a,b,f); "
              f"CREATE INDEX ix ON t({expr})" + (f" WHERE {predicate}" if predicate else "") +
              "; INSERT INTO t VALUES(1,1,1,0);")
        query = observer_sql("ix", [expr], predicate)
        for path in (actual, expected):
            shutil.copyfile(seed, path)
        root_query = "SELECT rootpage FROM sqlite_schema WHERE name='ix';"
        root, size = int(p2_ok(O2, actual, root_query)), int(p2_ok(O2, actual, "PRAGMA page_size;"))
        span = slice((root - 1) * size, root * size)
        before = actual.read_bytes()[span]
        assert before[0] == 10 and int.from_bytes(before[3:5], "big") == 1
        p2_ok(mica, actual, "UPDATE t SET a=1.0;")
        p2_ok(O2, expected, "UPDATE t SET a=1.0;")
        for path in (actual, expected):
            assert_index_observer(O2, path, "ix", query)
        clean = p2_ok(O2, expected, query)
        assert p2_ok(O2, actual, query) == clean == b"1.0|real|1.0|312E30|1\n"
        assert int(p2_ok(O2, actual, root_query)) == root
        image = bytearray(actual.read_bytes())
        assert image[span][0] == 10 and image[span] != before
        image[span] = before
        actual.write_bytes(image)
        assert_index_observer(O2, actual, "ix", query)
        stale = p2_ok(O2, actual, query)
        assert stale == b"1|integer|1|31|1\n" and stale != clean, name
        table = "SELECT a,typeof(a),quote(a),hex(a),rowid FROM t NOT INDEXED;"
        assert p2_ok(O2, actual, table) == p2_ok(O2, expected, table) == clean
        assert p2_ok(mica, actual, query) == clean
        for binary in (mica, O2):
            assert p2_ok(binary, actual, "PRAGMA integrity_check;") == b"ok\n"
        # Make sure the verifier itself rejects table-dependent projections.
        bad = query.replace("SELECT ", "SELECT f,", 1)
        try:
            assert_index_observer(O2, actual, "ix", bad)
        except ObserverError as error:
            assert "table payload read" in str(error), error
        else:
            raise AssertionError((name, "table-backed observer was accepted"))


def update_observer_rejection_controls():
    # Presence of index reads is insufficient if a later instruction destroys
    # their provenance. These small listings pin fail-closed register tracking.
    roots = {"t": "2", "ix": "3"}
    reads = ("0|OpenRead|0|3|0|k(2,,)|0|\n"
             "1|Column|0|0|1||0|\n2|IdxRowid|0|2|0||0|\n")
    output = "4|ResultRow|1|2|0||0|\n"
    assert_index_bytecode(roots, reads + output, "ix", "synthetic valid index read")
    for overwrite in ["3|Integer|42|1|0||0|\n", "3|Null|0|1|1||0|\n",
                      "3|Move|1|3|1||0|\n"]:
        try:
            assert_index_bytecode(roots, reads + overwrite + output, "ix", "clobbered index result")
        except ObserverError as error:
            assert "result register" in str(error) or "unresolved register" in str(error), error
        else:
            raise AssertionError((overwrite, "clobbered result register was accepted"))


def update_inherited_cases(mica, directory, counts):
    """Pin inherited differences explicitly, not as waived O2 comparisons.

    SQLite's UNIQUE cursor lock rejects recursive REPLACE source mutations
    (plan §3.3). Mica/base also eagerly evaluate NULL AND abs(INT64_MIN), unlike
    O2. First assert the distinct native outcomes. Then use O2 to construct the
    specified base result and inspect every persisted index in both files.
    """
    seed, actual, oracle, expected = [directory / f"inherited-{name}.db"
                                      for name in ("seed", "m", "o", "expected")]
    for name, body, rows, total in [
        ("modify", "UPDATE t SET b=11 WHERE id=1;", "(1,2,10)", 2),
        ("delete", "DELETE FROM t WHERE id=1;", "(1,2,10)", 2),
        ("reinsert", "DELETE FROM t WHERE id=1; INSERT INTO t VALUES(1,9,99);", "(1,2,10)", 3),
        ("move", "UPDATE t SET id=9,b=99 WHERE id=1;", "(1,2,10),(9,1,99)", 2),
    ]:
        seed.unlink(missing_ok=True)
        p2_ok(O2, seed, "CREATE TABLE t(id INTEGER PRIMARY KEY,a UNIQUE,b); "
              "CREATE INDEX ib ON t(b); CREATE INDEX ie ON t(abs(b)); "
              "INSERT INTO t VALUES(1,1,10),(2,2,20); "
              f"CREATE TRIGGER ad AFTER DELETE ON t WHEN old.id=2 BEGIN {body} END;")
        for path in (actual, oracle, expected):
            shutil.copyfile(seed, path)
        script = ("PRAGMA recursive_triggers=ON;\nUPDATE OR REPLACE t SET a=2 WHERE id=1;\n"
                  "SELECT changes(),total_changes(); SELECT id,a,b FROM t NOT INDEXED ORDER BY id;")
        observed, reference = p2_run(mica, actual, script), p2_run(O2, oracle, script)
        base_rows = b"1|2|10\n" + (b"9|1|99\n" if name == "move" else b"")
        assert (observed.returncode, observed.stdout, observed.stderr) == (
            0, f"1|{total}\n".encode() + base_rows, b""), (name, observed)
        assert (reference.returncode, reference.stdout, reference.stderr) == (
            1, b"0|0\n1|1|10\n2|2|20\n", b"Runtime error near line 3: constraint failed (19)\n"), reference
        p2_ok(O2, expected, f"DROP TRIGGER ad; DELETE FROM t; INSERT INTO t VALUES{rows};")
        table = f"SELECT {value_columns(['id', 'a', 'b'])} FROM t NOT INDEXED ORDER BY id;"
        reads = [(ix, observer_sql(ix, [expr])) for ix, expr in
                 [("sqlite_autoindex_t_1", "a"), ("ib", "b"), ("ie", "abs(b)")]]
        update_snapshot(mica, actual, expected, reads, table, counts)
        # Also observe the actual O2 UPDATE's rolled-back file against its seed.
        update_snapshot(O2, oracle, seed, reads, table, counts)
        counts["scenarios"] += 1
        counts["steps"] += 1

    for kind in ["expression", "predicate"]:
        expr = "CASE WHEN a AND abs(b) THEN 1 ELSE 0 END" if kind == "expression" else "b"
        pred = "" if kind == "expression" else "a AND abs(b)"
        for policy in ["IGNORE", "FAIL", "ROLLBACK", "ABORT", "REPLACE"]:
            seed.unlink(missing_ok=True)
            p2_ok(O2, seed, "CREATE TABLE t(id INTEGER PRIMARY KEY,a,b,f); CREATE TABLE log(v); "
                  "CREATE INDEX ifx ON t(f); INSERT INTO t VALUES(1,1,1,0),(2,NULL,-9223372036854775808,0); "
                  f"CREATE INDEX ie ON t({expr})" + (f" WHERE {pred}" if pred else "") + "; "
                  "CREATE TRIGGER tr BEFORE UPDATE ON t BEGIN INSERT INTO log VALUES(old.id); END;")
            for path in (actual, oracle, expected):
                shutil.copyfile(seed, path)
            script = ("BEGIN; INSERT INTO log VALUES(99);\n"
                      f"UPDATE OR {policy} t SET a=0,b=1,f=f+1;\n"
                      "SELECT changes(),total_changes(); SELECT * FROM t NOT INDEXED ORDER BY id; "
                      "SELECT * FROM log;\nCOMMIT;")
            observed, reference = p2_run(mica, actual, script), p2_run(O2, oracle, script)
            assert (observed.returncode, observed.stdout, observed.stderr) == (
                1, b"0|3\n1|1|1|0\n2||-9223372036854775808|0\n99\n",
                b"Runtime error near line 3: integer overflow\n"), (kind, policy, observed)
            assert (reference.returncode, reference.stdout, reference.stderr) == (
                0, b"2|5\n1|0|1|1\n2|0|1|1\n99\n1\n2\n", b""), reference
            p2_ok(O2, expected, "INSERT INTO log VALUES(99);")
            table = (f"SELECT {value_columns(['id', 'a', 'b', 'f'])} FROM t NOT INDEXED ORDER BY id; "
                     "SELECT * FROM log ORDER BY rowid;")
            reads = [("ifx", observer_sql("ifx", ["f"])), ("ie", observer_sql("ie", [expr], pred))]
            assert p2_ok(mica, actual, table) == p2_ok(O2, expected, table)
            for ix, query in reads:
                for path in (actual, oracle, expected):
                    assert_index_observer(O2, path, ix, query)
                    counts["observers"] += 1
                assert p2_ok(O2, actual, query) == p2_ok(O2, expected, query)
            for path in (actual, oracle, expected):
                assert p2_ok(O2, path, "PRAGMA integrity_check;") == b"ok\n"
            integrity = p2_run(mica, actual, "PRAGMA integrity_check;")
            assert (integrity.returncode, integrity.stdout, integrity.stderr) == (
                1, b"", b"Runtime error near line 2: integer overflow\n"), integrity
            # A subsequent valid row UPDATE still works on the same database.
            recovery = "UPDATE t SET f=f+1 WHERE id=1; SELECT changes(),total_changes();"
            assert p2_ok(mica, actual, recovery) == p2_ok(O2, expected, recovery) == b"1|2\n"
            for ix, query in reads:
                for path in (actual, expected):
                    assert_index_observer(O2, path, ix, query)
                    counts["observers"] += 1
                assert p2_ok(O2, actual, query) == p2_ok(O2, expected, query)
            counts["scenarios"] += 1
            counts["steps"] += 2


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
