//! Damaged-schema expectations measured with the pinned SQLite 3.45.1 CLI.
use mica_engine::{Connection, Error, OpenOptions, ResultCode, Step, Value};
use mica_storage::{
    btree::Btree, paged_btree::PagedBtree, record, txn_pager::TxnPager, vfs::MemoryVfs,
};

fn run(db: &Connection, mut sql: &str) -> Result<Vec<Vec<Value>>, Error> {
    let mut rows = Vec::new();
    while let Some((mut s, used)) = db.prepare(sql)? {
        while s.step()? == Step::Row {
            rows.push(
                (0..s.column_count())
                    .map(|i| s.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        sql = &sql[used..];
    }
    Ok(rows)
}
fn seed(sql: &str) -> MemoryVfs {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "schema.db", OpenOptions::default()).unwrap();
    run(&db, sql).unwrap();
    db.close().unwrap();
    vfs
}
fn edit(vfs: &MemoryVfs, mut change: impl FnMut(&mut Vec<Value>)) {
    let pager = TxnPager::open(vfs.clone(), "schema.db", false, 4096, 0, 64).unwrap();
    let mut tree = PagedBtree::new(pager);
    tree.begin_write().unwrap();
    let mut cursor = tree.table_cursor(1).unwrap();
    let mut rows = Vec::new();
    let mut more = tree.first(&mut cursor).unwrap();
    while more {
        let id = tree.rowid(&mut cursor).unwrap();
        let mut bytes = Vec::new();
        tree.payload(&mut cursor, &mut bytes).unwrap();
        let mut values = record::decode(&bytes).unwrap();
        change(&mut values);
        record::encode(&values, 4, &mut bytes);
        rows.push((id, bytes));
        more = tree.next(&mut cursor).unwrap();
    }
    for (id, bytes) in rows {
        tree.table_insert(&mut cursor, id, &bytes).unwrap();
    }
    tree.commit().unwrap();
}
fn altered(name: &str, field: usize, value: Value) -> MemoryVfs {
    let vfs = seed("CREATE TABLE t(a,b); CREATE TABLE u(c); INSERT INTO u VALUES(10);");
    edit(&vfs, |row| {
        if row[1] == Value::text(name) {
            row[field] = value.clone();
        }
    });
    vfs
}
fn malformed(vfs: MemoryVfs, name: &str, detail: &str) {
    let before = vfs.file_bytes("schema.db").unwrap();
    let db = Connection::open(vfs.clone(), "schema.db", OpenOptions::default()).unwrap();
    // O2: constant SELECT still works; every schema-dependent statement fails
    // with code 11 and corruptSchema's exact message, without writing anything.
    assert_eq!(run(&db, "SELECT 1").unwrap(), vec![vec![Value::Integer(1)]]);
    for sql in [
        "SELECT * FROM t",
        "SELECT * FROM u",
        "SELECT * FROM sqlite_schema",
        "PRAGMA integrity_check",
        "INSERT INTO u VALUES(20)",
    ] {
        let e = run(&db, sql).unwrap_err();
        assert_eq!(e.code, ResultCode::Corrupt, "{sql}: {e:?}");
        assert_eq!(
            e.message,
            format!("malformed database schema ({name}){detail}"),
            "{sql}"
        );
    }
    assert_eq!(vfs.file_bytes("schema.db").unwrap(), before);
}

#[test]
fn schema_sql_errors_poison_the_entire_schema() {
    for (sql, detail) in [
        ("CREATE TABLE t(a,b", " - incomplete input"),
        ("CREATE TABLE t(a,,b)", " - near \",\": syntax error"),
        ("crap", " - near \"crap\": syntax error"),
        ("SELECT 1", ""),
        (" CREATE TABLE t(a,b)", ""),
        ("CREATE TABLE t(a,a)", " - duplicate column name: a"),
        ("CREATE TABLE t AS SELECT 1", ""),
    ] {
        malformed(altered("t", 4, Value::text(sql)), "t", detail);
    }
}
#[test]
fn schema_names_types_and_roots_are_checked() {
    for (field, value, name, detail) in [
        (0, Value::text("view"), "t", ""),
        (0, Value::Null, "t", ""),
        (1, Value::text("wrong"), "wrong", ""),
        (1, Value::Null, "?", ""),
        (2, Value::text("u"), "t", ""),
        (3, Value::Null, "t", ""),
        (3, Value::Integer(1), "t", ""),
        (3, Value::Integer(-1), "t", " - invalid rootpage"),
        (3, Value::Integer(9999), "t", " - invalid rootpage"),
        (3, Value::Integer(4294967297), "t", " - invalid rootpage"),
        (3, Value::Real(2.5), "t", " - invalid rootpage"),
        (3, Value::text("2x"), "t", " - invalid rootpage"),
    ] {
        malformed(altered("t", field, value), name, detail);
    }
    // sqlite3GetUInt32 accepts digits and, unusually, exactly 2^32 as zero.
    for value in [
        Value::Integer(0),
        Value::Integer(4294967296),
        Value::text("0002"),
    ] {
        let db =
            Connection::open(altered("t", 3, value), "schema.db", OpenOptions::default()).unwrap();
        assert_eq!(
            run(&db, "SELECT * FROM u").unwrap(),
            vec![vec![Value::Integer(10)]]
        );
    }
}
#[test]
fn automatic_indexes_ignore_type_and_table_columns_but_keep_constraints() {
    for kind in [
        Value::text("table"),
        Value::text("view"),
        Value::text("tablx"),
        Value::Null,
    ] {
        for sql in [Value::Null, Value::text("")] {
            let vfs = seed("CREATE TABLE t(a UNIQUE,b); INSERT INTO t VALUES(1,2),(3,4);");
            edit(&vfs, |row| {
                if row[1] == Value::text("sqlite_autoindex_t_1") {
                    row[0] = kind.clone();
                    row[2] = Value::Null;
                    row[4] = sql.clone();
                }
            });
            let db = Connection::open(vfs, "schema.db", OpenOptions::default()).unwrap();
            let err = run(&db, "INSERT INTO t VALUES(1,5)").unwrap_err();
            assert_eq!(err.message, "UNIQUE constraint failed: t.a");
            run(&db, "UPDATE t SET a=6 WHERE a=3; DELETE FROM t WHERE a=1;").unwrap();
            assert_eq!(
                run(&db, "SELECT a FROM t WHERE a=6").unwrap(),
                vec![vec![Value::Integer(6)]]
            );
            assert!(run(&db, "SELECT a FROM t WHERE a=1").unwrap().is_empty());
            // Catalog normalization does not rewrite the raw sqlite_schema row.
            assert_eq!(
                run(
                    &db,
                    "SELECT type,tbl_name,sql FROM sqlite_schema WHERE name='sqlite_autoindex_t_1'"
                )
                .unwrap(),
                vec![vec![kind.clone(), Value::Null, sql]]
            );
        }
    }
}
#[test]
fn explicit_object_names_are_ascii_case_insensitive() {
    let vfs =
        seed("CREATE TABLE t(a,b); CREATE UNIQUE INDEX ti ON t(a); INSERT INTO t VALUES(1,2);");
    edit(&vfs, |r| {
        for i in [0, 1, 2] {
            if let Value::Text(s) = &r[i] {
                r[i] = Value::text(&String::from_utf8_lossy(s.as_bytes()).to_ascii_uppercase());
            }
        }
    });
    let db = Connection::open(vfs, "schema.db", OpenOptions::default()).unwrap();
    assert_eq!(
        run(&db, "INSERT INTO t VALUES(1,3)").unwrap_err().message,
        "UNIQUE constraint failed: t.a"
    );
    run(&db, "UPDATE t SET a=4; DELETE FROM t WHERE a=4").unwrap();
    assert!(run(&db, "SELECT * FROM t").unwrap().is_empty());
}
#[test]
fn automatic_indexes_reject_orphans_invalid_roots_and_sibling_roots() {
    for (field, value, name, detail) in [
        (1, Value::text("orphan"), "orphan", " - orphan index"),
        (
            3,
            Value::Integer(0),
            "sqlite_autoindex_t_2",
            " - invalid rootpage",
        ),
        (
            3,
            Value::Integer(1),
            "sqlite_autoindex_t_2",
            " - invalid rootpage",
        ),
        (
            3,
            Value::Integer(9999),
            "sqlite_autoindex_t_2",
            " - invalid rootpage",
        ),
        (
            3,
            Value::Integer(3),
            "sqlite_autoindex_t_2",
            " - invalid rootpage",
        ),
    ] {
        let vfs = seed("CREATE TABLE t(a UNIQUE,b UNIQUE); CREATE TABLE u(c);");
        edit(&vfs, |r| {
            if r[1] == Value::text("sqlite_autoindex_t_2") {
                r[field] = value.clone();
            }
        });
        malformed(vfs, name, detail);
    }
}
#[test]
fn schema_index_preparation_errors_are_corrupt() {
    for (table, sql, detail) in [
        (
            "gone",
            "CREATE INDEX ti ON gone(a)",
            " - no such table: main.gone",
        ),
        ("t", "CREATE INDEX ti ON t(gone)", " - no such column: gone"),
    ] {
        let vfs = seed("CREATE TABLE t(a,b); CREATE TABLE u(c); CREATE INDEX ti ON t(a);");
        edit(&vfs, |r| {
            if r[1] == Value::text("ti") {
                r[2] = Value::text(table);
                r[4] = Value::text(sql);
            }
        });
        malformed(vfs, "ti", detail);
    }
}
#[test]
fn valid_sqlite_syntax_outside_the_parser_stays_opaque() {
    // O2 loads all of these definitions. Mica's parse_one rejects them.
    for sql in [
        "CREATE TABLE t(a PRIMARY KEY,b) WITHOUT ROWID",
        "CREATE TABLE t(a INT,b TEXT) STRICT",
        "CREATE TABLE t(a,b AS(a*2) STORED)",
    ] {
        assert!(mica_sql::parse_one(sql).is_err());
        let db = Connection::open(
            altered("t", 4, Value::text(sql)),
            "schema.db",
            OpenOptions::default(),
        )
        .unwrap();
        assert_eq!(
            run(&db, "SELECT * FROM u").unwrap(),
            vec![vec![Value::Integer(10)]]
        );
        let err = run(&db, "SELECT * FROM t").unwrap_err();
        assert_eq!(err.code, ResultCode::Error);
        assert!(err.message.starts_with("unsupported table t:"));
    }
}

#[test]
fn unsupported_schema_features_still_validate_the_remaining_syntax() {
    for (sql, detail) in [
        (
            "CREATE TABLE t(a INT) STRICT junk",
            " - near \"junk\": syntax error",
        ),
        ("CREATE TABLE t(a,b AS(a*))", " - near \")\": syntax error"),
        (
            "CREATE TABLE t(a,b) WITHOUT nope",
            " - unknown table option: nope",
        ),
    ] {
        malformed(altered("t", 4, Value::text(sql)), "t", detail);
    }
}

#[test]
fn stored_programs_defer_execution_only_errors_and_unknown_features() {
    // O2 accepts/reloads these; expression code generation, functions, dependencies
    // and supported execution are deliberately separate from schema syntax.
    for sql in [
        "CREATE VIEW v AS SELECT 0x10000000000000000",
        "CREATE VIEW v AS WITH q AS (SELECT 1) SELECT * FROM q",
        "CREATE VIEW v AS SELECT row_number() OVER (ORDER BY a ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) FROM t",
        "CREATE VIEW v AS SELECT * FROM t RIGHT JOIN u ON a=c",
        "CREATE VIEW v AS SELECT * FROM json_each('[1]')",
    ] {
        assert!(mica_sql::parse_one(sql).is_err());
        let vfs = seed(
            "CREATE TABLE t(a,b); CREATE TABLE u(c); INSERT INTO u VALUES(10); CREATE VIEW v AS SELECT 1;",
        );
        edit(&vfs, |r| {
            if r[1] == Value::text("v") {
                r[4] = Value::text(sql);
            }
        });
        let db = Connection::open(vfs, "schema.db", OpenOptions::default()).unwrap();
        assert_eq!(
            run(&db, "SELECT * FROM u").unwrap(),
            vec![vec![Value::Integer(10)]]
        );
        assert!(
            run(&db, "SELECT * FROM v")
                .unwrap_err()
                .message
                .starts_with("unsupported view v:")
        );
    }
    for sql in [
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 0x10000000000000000; END",
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO u VALUES(1) ON CONFLICT DO UPDATE SET c=2; END",
    ] {
        let vfs = seed(
            "CREATE TABLE t(a,b); CREATE TABLE u(c); CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;",
        );
        edit(&vfs, |r| {
            if r[1] == Value::text("tr") {
                r[4] = Value::text(sql);
            }
        });
        let db = Connection::open(vfs, "schema.db", OpenOptions::default()).unwrap();
        run(&db, "SELECT * FROM u").unwrap();
        assert!(
            run(&db, "INSERT INTO t VALUES(1,2)")
                .unwrap_err()
                .message
                .contains("read-only: unsupported trigger tr:")
        );
    }
}

#[test]
fn trigger_owner_kind_and_missing_index_tables_fail_schema_preparation() {
    for (sql, owner, detail) in [
        (
            "CREATE TRIGGER tr BEFORE INSERT ON v BEGIN SELECT 1; END",
            "v",
            " - cannot create BEFORE trigger on view: v",
        ),
        (
            "CREATE TRIGGER tr AFTER INSERT ON v BEGIN SELECT 1; END",
            "v",
            " - cannot create AFTER trigger on view: v",
        ),
        (
            "CREATE TRIGGER tr INSTEAD OF INSERT ON t BEGIN SELECT 1; END",
            "t",
            " - cannot create INSTEAD OF trigger on table: t",
        ),
        (
            "CREATE TRIGGER tr AFTER INSERT ON gone BEGIN SELECT 1; END",
            "gone",
            " - no such table: main.gone",
        ),
    ] {
        let vfs = seed(
            "CREATE TABLE t(a,b); CREATE TABLE u(c); CREATE VIEW v AS SELECT 1; CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;",
        );
        edit(&vfs, |r| {
            if r[1] == Value::text("tr") {
                r[2] = Value::text(owner);
                r[4] = Value::text(sql);
            }
        });
        malformed(vfs, "tr", detail);
    }
}

#[test]
fn root_btree_kind_and_key_layout_mismatches_are_corruption() {
    for (name, root, query) in [
        ("t", 5, "SELECT * FROM t NOT INDEXED"),
        ("ti", 3, "SELECT * FROM t INDEXED BY ti"),
        ("ti", 5, "UPDATE t SET a=0"),
    ] {
        let vfs = seed(
            "CREATE TABLE t(a,b); CREATE TABLE u(c); CREATE INDEX ti ON t(a,b); CREATE INDEX ui ON u(c); INSERT INTO t VALUES(1,2); INSERT INTO u VALUES(3);",
        );
        edit(&vfs, |r| {
            if r[1] == Value::text(name) {
                r[3] = Value::Integer(root);
            }
        });
        let original = vfs.file_bytes("schema.db").unwrap();
        let db = Connection::open(vfs.clone(), "schema.db", OpenOptions::default()).unwrap();
        // sqlite3InitCallback records roots without opening their b-trees.
        // O2 can still inspect this schema even when an index has the wrong kind.
        assert_eq!(
            run(&db, "SELECT count(*) FROM sqlite_schema").unwrap(),
            vec![vec![Value::Integer(4)]]
        );
        let e = run(&db, query).unwrap_err();
        // O2 moveToRoot/moveToChild (or OP_IdxDelete for the shared index):
        // generic disk-image corruption (11).
        assert_eq!(e.code, ResultCode::Corrupt, "{name} -> {root}: {e:?}");
        assert_eq!(e.message, "database disk image is malformed");
        assert_eq!(vfs.file_bytes("schema.db").unwrap(), original);
    }
}
