#!/usr/bin/env python3
"""O2-built foreign databases and typed, bidirectional CLI integration checks."""
import argparse
import importlib.util
from pathlib import Path
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
O2 = ROOT / ".oracles/build/sqlite3"
spec = importlib.util.spec_from_file_location("difftest", ROOT / "scripts/difftest.py")
diff = importlib.util.module_from_spec(spec)
spec.loader.exec_module(diff)

FEATURES = {
    "autoincrement": "CREATE TABLE special(id INTEGER PRIMARY KEY AUTOINCREMENT, v TEXT UNIQUE NOT NULL); INSERT INTO special VALUES(100,'old'); DELETE FROM special; INSERT INTO special(v) VALUES('new');",
    "foreign_keys": "CREATE TABLE special(id INTEGER PRIMARY KEY, v REFERENCES ordinary(id) ON DELETE CASCADE ON UPDATE SET NULL DEFERRABLE INITIALLY DEFERRED, FOREIGN KEY(id) REFERENCES ordinary(id) ON DELETE RESTRICT ON UPDATE SET DEFAULT NOT DEFERRABLE INITIALLY IMMEDIATE); INSERT INTO special VALUES(100,200);",
    "without_rowid": "CREATE TABLE special(k TEXT PRIMARY KEY, v) WITHOUT ROWID; INSERT INTO special VALUES('a',1);",
    "strict": "CREATE TABLE special(k INTEGER, v TEXT) STRICT; INSERT INTO special VALUES(1,'a');",
    "generated": "CREATE TABLE special(k, v AS (k*2) STORED); INSERT INTO special(k) VALUES(4);",
    "cte": "CREATE VIEW special AS WITH q AS (SELECT 1 AS n) SELECT * FROM q;",
    "window": "CREATE VIEW special AS SELECT row_number() OVER () FROM ordinary;",
    "right_join": "CREATE VIEW special AS SELECT a.id FROM ordinary a RIGHT JOIN ordinary b ON a.id=b.id;",
    "full_join": "CREATE VIEW special AS SELECT a.id FROM ordinary a FULL JOIN ordinary b ON a.id=b.id;",
    "datetime": "CREATE VIEW special AS SELECT datetime('2000-01-01');",
    "json": "CREATE VIEW special AS SELECT json_extract('{\"a\":1}','$.a');",
    "regexp": "CREATE VIEW special AS SELECT 'abc' REGEXP '^a';",
    "row_value": "CREATE VIEW special AS SELECT (1,2)=(1,2);",
    "trigger": "CREATE TRIGGER special AFTER INSERT ON guarded BEGIN SELECT json(new.v); END;",
    "upsert": "CREATE TRIGGER special AFTER INSERT ON guarded BEGIN INSERT INTO ordinary VALUES(new.id,new.v) ON CONFLICT(id) DO UPDATE SET v=excluded.v; END;",
    "expression_index": "CREATE INDEX special ON guarded(json_extract(v,'$.a')); INSERT INTO guarded VALUES(1,'{\"a\":2}');",
    "partial_index": "CREATE INDEX special ON guarded(v) WHERE json_valid(v); INSERT INTO guarded VALUES(1,'{\"a\":2}');",
    "statistics": "CREATE INDEX normal_index ON ordinary(v); ANALYZE;",
    "supported_indexes": "CREATE UNIQUE INDEX normal_expression ON guarded(lower(v)); CREATE INDEX normal_partial ON guarded(id DESC) WHERE id>0; INSERT INTO guarded VALUES(1,'Alpha'),(2,'Beta');",
    "generated_virtual": "CREATE TABLE special(k, v AS (k*2) VIRTUAL); INSERT INTO special(k) VALUES(4);",
    "generated_auto": "CREATE TABLE special(k INTEGER PRIMARY KEY AUTOINCREMENT, v AS (k*2) STORED); INSERT INTO special(k) VALUES(40);",
    "date_check": "CREATE TABLE special(k, v CHECK(date(v) IS NOT NULL)); INSERT INTO special VALUES(1,'2000-01-01');",
    "date_default": "CREATE TABLE special(k, v DEFAULT CURRENT_TIMESTAMP); INSERT INTO special(k) VALUES(1);",
    "json_check": "CREATE TABLE special(k, v CHECK(json_valid(v))); INSERT INTO special VALUES(1,'{}');",
    "transitive_trigger": "CREATE TABLE locked(v); CREATE TRIGGER unavailable AFTER INSERT ON locked BEGIN SELECT json(new.v); END; CREATE TRIGGER special AFTER UPDATE ON guarded BEGIN INSERT INTO locked VALUES(new.v); END;",
    "returning": "CREATE TABLE special(id INTEGER PRIMARY KEY, v); INSERT INTO special(v) VALUES('returned') RETURNING id;",
}

SUPPORTED = {"autoincrement", "foreign_keys", "statistics", "supported_indexes", "returning", "datetime", "date_default", "date_check"}
DEPENDENT = {"trigger", "upsert", "expression_index", "partial_index", "transitive_trigger"}
OPAQUE_TABLE = {"without_rowid", "strict", "generated", "generated_virtual", "generated_auto", "json_check", "virtual"}
STORAGE_FORMATS = [("auto_vacuum", "PRAGMA auto_vacuum=FULL;"),
                   ("utf16le", "PRAGMA encoding='UTF-16le';"),
                   ("utf16be", "PRAGMA encoding='UTF-16be';")]

MIXED = """
CREATE TABLE users(id INTEGER PRIMARY KEY AUTOINCREMENT, email TEXT UNIQUE NOT NULL);
CREATE INDEX users_expression ON users(lower(email));
CREATE INDEX users_partial ON users(email) WHERE id>1;
CREATE TABLE events(id INTEGER PRIMARY KEY AUTOINCREMENT, user_id REFERENCES users, payload);
CREATE TRIGGER users_insert AFTER INSERT ON users BEGIN INSERT INTO events(user_id,payload) VALUES(new.id,'created'); END;
INSERT INTO users(email) VALUES('First@example'),('Second@example');
CREATE VIEW user_view AS SELECT id,email FROM users;
CREATE VIEW cte_view AS WITH q AS (SELECT id FROM users) SELECT * FROM q;
CREATE TABLE keyed(k TEXT PRIMARY KEY, v BLOB) WITHOUT ROWID;
INSERT INTO keyed VALUES('key',zeroblob(20000));
CREATE TABLE generated(k INTEGER, twice INTEGER AS (k*2) STORED);
INSERT INTO generated(k) VALUES(21);
CREATE TABLE strict_table(k INTEGER, v TEXT) STRICT;
INSERT INTO strict_table VALUES(1,'strict');
CREATE TABLE read_only(id INTEGER PRIMARY KEY, payload TEXT);
INSERT INTO read_only VALUES(1,'{"a":2}');
CREATE INDEX json_index ON read_only(json_extract(payload,'$.a'));
CREATE TABLE overflow(id INTEGER PRIMARY KEY, payload BLOB, text_value TEXT);
WITH RECURSIVE q(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM q WHERE n<50)
INSERT INTO overflow SELECT n,zeroblob(12000),char(65,0,66)||'한글' FROM q;
DELETE FROM overflow WHERE id>4;
ANALYZE;
"""


def quote_name(name):
    return '"' + name.replace('"', '""') + '"'


def typed_table(db, table):
    names = oracle(db, f"SELECT name FROM pragma_table_info('{table.replace(chr(39), chr(39)*2)}');")
    columns = [diff.parse_row(row)[0][1] for row in names]
    fields = []
    for column in columns:
        column = quote_name(column)
        fields += [f"typeof({column})", f"CASE WHEN typeof({column}) IN ('text','blob') THEN hex({column}) ELSE {column} END"]
    return f"SELECT rowid,{','.join(fields)} FROM {quote_name(table)} NOT INDEXED ORDER BY rowid;"


def same(mica, db, sql):
    expected = oracle(db, sql)
    out, err, code = run(mica, db, sql)
    assert code == 0 and not err and diff.same_rows(out, expected) is None, (db.name, sql, out[:10], err, expected[:10])


def refused(mica, db, sql, object_name, reason=None):
    original = db.read_bytes()
    out, err, code = run(mica, db, sql + "\nSELECT 17;")
    assert code == 1 and out == ["17"] and len(err) == 1, (db.name, sql, out, err)
    assert err[0].startswith("Parse error") and object_name in err[0], (db.name, err)
    if reason:
        assert reason.lower() in err[0].lower(), (db.name, err, reason)
    assert db.read_bytes() == original, (db.name, "refused operation changed file")


def run(binary, db, sql):
    return diff.run(binary, db, sql)


def oracle(db, sql):
    out, err, code = run(O2, db, sql)
    assert code == 0 and not err, (sql, out, err)
    return out


def generate(directory):
    directory.mkdir(parents=True, exist_ok=True)
    for feature, sql in FEATURES.items():
        db = directory / (feature + ".db")
        db.unlink(missing_ok=True)
        oracle(db, "CREATE TABLE ordinary(id INTEGER PRIMARY KEY, v);"
               "INSERT INTO ordinary VALUES(1,'hello'),(3,x'00ff'),(8,2.5),(9,NULL),(10,char(65,0,66)),(11,'한글🙂');"
               "CREATE TABLE guarded(id INTEGER PRIMARY KEY, v);" + sql)
    db = directory / "mixed.db"
    db.unlink(missing_ok=True)
    oracle(db, "PRAGMA page_size=1024;" + MIXED)
    # O2's default amalgamation has no creatable virtual-table module. Preserve
    # a real module declaration using O2's own schema writer; no bytes are forged.
    db = directory / "virtual.db"
    db.unlink(missing_ok=True)
    oracle(db, "CREATE TABLE ordinary(id INTEGER PRIMARY KEY,v); INSERT INTO ordinary VALUES(1,'ok');"
               "CREATE TABLE special_data(id INTEGER PRIMARY KEY, block BLOB); INSERT INTO special_data VALUES(1,x'00');\n"
               ".dbconfig defensive off\nPRAGMA writable_schema=ON;\n"
               "INSERT INTO sqlite_schema(type,name,tbl_name,rootpage,sql) VALUES('table','special','special',0,'CREATE VIRTUAL TABLE special USING fts5(body)');\n"
               "PRAGMA writable_schema=OFF; PRAGMA schema_version=3;")
    for name, pragma in STORAGE_FORMATS:
        db = directory / (name + ".db")
        db.unlink(missing_ok=True)
        oracle(db, pragma + "CREATE TABLE ordinary(id INTEGER PRIMARY KEY,v); INSERT INTO ordinary VALUES(1,'한글');")


def matrix(mica, directory):
    generate(directory)
    for feature in FEATURES:
        db = directory / (feature + ".db")
        original = db.read_bytes()
        sql = ("SELECT 1; SELECT rowid,* FROM sqlite_schema ORDER BY rowid;"
               "PRAGMA schema_version; SELECT * FROM ordinary ORDER BY rowid;"
               "SELECT * FROM guarded NOT INDEXED ORDER BY rowid;")
        if feature in {"autoincrement", "foreign_keys"}:
            sql += "SELECT * FROM special ORDER BY rowid;"
        if feature == "autoincrement":
            sql += "SELECT rowid,* FROM sqlite_sequence ORDER BY rowid;"
        if feature == "foreign_keys":
            sql += "PRAGMA foreign_keys;"
        same(mica, db, sql)
        for row in oracle(db, "SELECT name FROM sqlite_schema WHERE type='table' ORDER BY rowid;"):
            table = diff.parse_row(row)[0][1]
            if table == "special" and feature in OPAQUE_TABLE:
                continue
            same(mica, db, typed_table(db, table))
        assert db.read_bytes() == original, (feature, "read changed file")
        dependent = feature in DEPENDENT
        if feature not in SUPPORTED:
            queries = (["INSERT INTO guarded VALUES(20,'x');", "UPDATE guarded SET v='x';",
                        "DELETE FROM guarded;", "REPLACE INTO guarded VALUES(1,'x');",
                        f"DROP {'INDEX' if 'index' in feature else 'TRIGGER'} special;"]
                       if dependent else ["SELECT * FROM special;", "INSERT INTO special VALUES(1,2);"])
            for query in queries:
                refused(mica, db, query, "special")
        change = "INSERT INTO ordinary VALUES(20,'mica'); UPDATE ordinary SET v='changed' WHERE id=1; DELETE FROM ordinary WHERE id=3;"
        out, err, code = run(mica, db, change)
        assert code == 0 and not err, (feature, err)
        assert oracle(db, "PRAGMA integrity_check;") == ["'ok'"], feature
        assert oracle(db, "SELECT v FROM ordinary WHERE id=20;") == ["'mica'"], feature
        if feature == "autoincrement":
            out, err, code = run(mica, db, "INSERT INTO special(v) VALUES('mica');")
            assert code == 0 and not err, err
            assert oracle(db, "SELECT * FROM special ORDER BY rowid;") == ["101,'new'", "102,'mica'"]
        if feature == "supported_indexes":
            same(mica, db, "PRAGMA index_list(guarded); SELECT * FROM guarded WHERE lower(v)='alpha';")
            out, err, code = run(mica, db, "INSERT INTO guarded VALUES(3,'Gamma'); UPDATE guarded SET v='Changed' WHERE id=1; DELETE FROM guarded WHERE id=2;")
            assert code == 0 and not err, err
            assert oracle(db, "PRAGMA integrity_check;") == ["'ok'"]
        if feature == "datetime":
            same(mica, db, "SELECT * FROM special; PRAGMA integrity_check;")
        if feature == "date_default":
            same(mica, db, "SELECT k,v FROM special; PRAGMA integrity_check;")
            out, err, code = run(mica, db, "INSERT INTO special(k) VALUES(2); SELECT k,typeof(v),length(v),v GLOB '????-??-?? ??:??:??' FROM special ORDER BY k;")
            assert code == 0 and not err and out == ["1,'text',19,1", "2,'text',19,1"], (out,err)
            same(mica, db, "SELECT k,v FROM special ORDER BY k; PRAGMA integrity_check;")
        if feature == "date_check":
            out, err, code = run(mica, db, "INSERT INTO special VALUES(2,'2024-02-29');")
            assert code == 0 and not err, err
            same(mica, db, "SELECT * FROM special ORDER BY k; PRAGMA integrity_check;")
            out, err, code = run(mica, db, "INSERT INTO special VALUES(3,'now');")
            assert code == 1 and any("non-deterministic use of date() in a CHECK constraint" in e for e in err), (out,err)
        if feature == "returning":
            refused(mica, db, "INSERT INTO special(v) VALUES('x') RETURNING id;", "RETURNING")
        if feature not in {"statistics", "supported_indexes"}:
            # DROP TABLE removes every owned raw schema row, including opaque triggers.
            target = "guarded" if dependent else "special"
            kind = "TABLE" if dependent or feature in OPAQUE_TABLE | {"autoincrement", "foreign_keys", "returning", "date_default", "date_check"} else "VIEW"
            before_drop = db.read_bytes()
            out, err, code = run(mica, db, f'DROP {kind} "{target}";')
            if feature == "without_rowid":
                assert code == 1 and len(err) == 1 and "WITHOUT ROWID" in err[0], (feature, "drop", err)
                assert db.read_bytes() == before_drop
            else:
                assert code == 0 and not err, (feature, "drop", err)
            assert oracle(db, "PRAGMA integrity_check;") == ["'ok'"], (feature, "drop integrity")
            if feature in {"autoincrement", "generated_auto"}:
                assert oracle(db, "SELECT * FROM sqlite_sequence WHERE name='special';") == []
        print(f"fixture: {feature} passed")
    mixed(mica, directory / "mixed.db")
    virtual(mica, directory / "virtual.db")
    storage_formats(mica, directory)
    _, errors, code = run(O2, ":memory:", "CREATE TABLE t(x); CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO t VALUES(2) RETURNING x; END;")
    assert code == 1 and any("cannot use RETURNING in a trigger" in e for e in errors)
    print(f"fixtures: {len(FEATURES) + 5} databases passed")


def mixed(mica, db):
    original = db.read_bytes()
    same(mica, db, "SELECT rowid,* FROM sqlite_schema ORDER BY rowid; PRAGMA schema_version; PRAGMA freelist_count;")
    assert int(oracle(db, "PRAGMA freelist_count;")[0]) > 0
    for row in oracle(db, "SELECT name FROM sqlite_schema WHERE type='table' ORDER BY rowid;"):
        table = diff.parse_row(row)[0][1]
        if table not in {"keyed", "generated", "strict_table"}:
            same(mica, db, typed_table(db, table))
    same(mica, db, "SELECT * FROM user_view ORDER BY id; PRAGMA index_list(read_only);")
    assert db.read_bytes() == original
    for name, reason in [("keyed", "WITHOUT"), ("generated", "generated"), ("strict_table", "STRICT"), ("cte_view", "WITH")]:
        refused(mica, db, f'SELECT * FROM "{name}";', name, reason)
    for query in ["INSERT INTO read_only VALUES(2,'{}');", "UPDATE read_only SET payload='{}';", "DELETE FROM read_only;", "DROP INDEX json_index;", "REINDEX read_only;", "REINDEX;"]:
        refused(mica, db, query, "json_index", "json_extract")
    out, err, code = run(mica, db, "INSERT INTO users(email) VALUES('mica@example'); INSERT INTO overflow VALUES(100,zeroblob(24000),'mica'); UPDATE overflow SET text_value='changed' WHERE id=1; DELETE FROM overflow WHERE id=2;")
    assert code == 0 and not err, err
    assert oracle(db, "PRAGMA integrity_check;") == ["'ok'"]
    assert oracle(db, "SELECT email FROM users WHERE id=3; SELECT user_id,payload FROM events WHERE user_id=3;") == ["'mica@example'", "3,'created'"]
    same(mica, db, typed_table(db, "overflow"))
    print("fixture: mixed passed")


def virtual(mica, db):
    original = db.read_bytes()
    same(mica, db, "SELECT 1; SELECT rowid,* FROM sqlite_schema ORDER BY rowid; SELECT * FROM ordinary; SELECT * FROM special_data;")
    assert db.read_bytes() == original
    refused(mica, db, "SELECT * FROM special;", "special", "virtual")
    refused(mica, db, "DROP TABLE special;", "special", "virtual")
    refused(mica, db, "DELETE FROM special_data;", "special", "virtual")
    out, err, code = run(mica, db, "INSERT INTO ordinary VALUES(2,'mica');")
    assert code == 0 and not err, err
    assert oracle(db, "PRAGMA integrity_check;") == ["'ok'"]
    print("fixture: virtual declaration passed")


def storage_formats(mica, directory):
    for name, _ in STORAGE_FORMATS:
        db = directory / (name + ".db")
        original = db.read_bytes()
        same(mica, db, "SELECT 1; SELECT rowid,* FROM sqlite_schema ORDER BY rowid; PRAGMA schema_version;")
        if name == "auto_vacuum":
            same(mica, db, typed_table(db, "ordinary"))
        else:
            refused(mica, db, "SELECT * FROM ordinary;", "ordinary", "UTF-16")
        refused(mica, db, "INSERT INTO ordinary VALUES(2,'mica');", "ordinary")
        refused(mica, db, "BEGIN; ROLLBACK;\nINSERT INTO ordinary VALUES(2,'mica');", "ordinary")
        refused(mica, db, "DROP TABLE ordinary;", "ordinary")
        assert db.read_bytes() == original
        assert oracle(db, "PRAGMA integrity_check;") == ["'ok'"]
        print(f"fixture: {name} preserved passed")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--mica", type=Path)
    parser.add_argument("--generate", type=Path)
    args = parser.parse_args()
    if args.generate:
        generate(args.generate)
        return
    scratch = ROOT / "target/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    directory = Path(tempfile.mkdtemp(prefix="foreign-", dir=scratch))
    try:
        matrix(args.mica, directory)
    finally:
        shutil.rmtree(directory)


if __name__ == "__main__":
    main()
