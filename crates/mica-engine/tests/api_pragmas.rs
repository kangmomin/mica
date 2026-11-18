//! API-only PRAGMA contracts: assignments, retained statements, reader locks and file geometry.
use mica_engine::{Connection, OpenOptions, ResultCode, Step, Value};
use mica_storage::vfs::MemoryVfs;

fn run(db: &Connection, mut sql: &str) -> Vec<Vec<Value>> {
    let mut rows = Vec::new();
    while let Some((mut s, used)) = db.prepare(sql).unwrap() {
        while s.step().unwrap() == Step::Row {
            rows.push(
                (0..s.column_count())
                    .map(|i| s.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        sql = &sql[used..];
    }
    rows
}

#[test]
fn header_assignments_return_no_columns_and_survive_reopen() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "pragma.db", OpenOptions::default()).unwrap();
    run(&db, "CREATE TABLE t(a)");
    for (sql, expected) in [
        ("PRAGMA user_version('0x10')", 16),
        ("PRAGMA schema_version(42)", 42),
    ] {
        let (mut s, _) = db.prepare(sql).unwrap().unwrap();
        assert_eq!(s.column_count(), 0);
        assert_eq!(s.step().unwrap(), Step::Done);
        let name = if sql.contains("user_version") {
            "user_version"
        } else {
            "schema_version"
        };
        assert_eq!(
            run(&db, &format!("PRAGMA {name}")),
            vec![vec![Value::Integer(expected)]]
        );
    }
    db.close().unwrap();
    let bytes = vfs.file_bytes("pragma.db").unwrap();
    assert_eq!(&bytes[40..44], &42u32.to_be_bytes());
    assert_eq!(&bytes[60..64], &16u32.to_be_bytes());
    let db = Connection::open(vfs, "pragma.db", OpenOptions::default()).unwrap();
    assert_eq!(
        run(&db, "PRAGMA user_version; PRAGMA schema_version"),
        vec![vec![Value::Integer(16)], vec![Value::Integer(42)]]
    );
    run(&db, "CREATE TABLE u(a)");
    assert_eq!(
        run(&db, "PRAGMA schema_version"),
        vec![vec![Value::Integer(43)]]
    );
}

#[test]
fn page_size_changes_only_an_unallocated_database_and_reopens() {
    for size in [512u32, 1024, 8192, 65536] {
        let vfs = MemoryVfs::new();
        let db = Connection::open(vfs.clone(), "size.db", OpenOptions::default()).unwrap();
        // Schema reads may open the empty pager before the assignment.
        run(&db, "PRAGMA schema_version");
        assert!(run(&db, &format!("PRAGMA page_size({size})")).is_empty());
        assert_eq!(
            run(&db, "PRAGMA page_size"),
            vec![vec![Value::Integer(i64::from(size))]]
        );
        assert!(vfs.file_bytes("size.db").unwrap().is_empty());
        run(
            &db,
            "CREATE TABLE t(a); INSERT INTO t VALUES(7); PRAGMA page_size=2048;",
        );
        db.close().unwrap();
        let bytes = vfs.file_bytes("size.db").unwrap();
        let encoded = if size == 65536 { 1u16 } else { size as u16 };
        assert_eq!(&bytes[16..18], &encoded.to_be_bytes());
        assert_eq!(bytes.len() % size as usize, 0);
        let db = Connection::open(vfs, "size.db", OpenOptions::default()).unwrap();
        assert_eq!(
            run(&db, "PRAGMA page_size; SELECT a FROM t"),
            vec![
                vec![Value::Integer(i64::from(size))],
                vec![Value::Integer(7)]
            ]
        );
    }
}

#[test]
fn unopened_temp_inherits_the_last_page_size_request() {
    for (opener, expected) in [
        ("", 1024),
        ("CREATE TABLE t(a);", 1024),
        ("REINDEX temp.sqlite_schema;", 1024),
        ("PRAGMA temp.page_size;", 4096),
        ("PRAGMA temp.foreign_keys;", 4096),
        ("PRAGMA temp.unknown;", 4096),
        ("SELECT * FROM sqlite_temp_schema;", 4096),
        ("PRAGMA table_info(sqlite_temp_schema);", 1024),
        ("PRAGMA table_xinfo(sqlite_temp_schema);", 1024),
        ("PRAGMA index_list(sqlite_temp_schema);", 4096),
        ("PRAGMA index_info(sqlite_temp_schema);", 1024),
        ("PRAGMA index_xinfo(sqlite_temp_schema);", 1024),
        ("PRAGMA integrity_check(sqlite_temp_schema);", 4096),
        ("PRAGMA quick_check(sqlite_temp_schema);", 4096),
        ("CREATE TEMP VIEW v AS SELECT 1;", 4096),
        ("CREATE TEMP TABLE tt(a);", 4096),
        (
            "CREATE TABLE t(a); CREATE TEMP TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;",
            4096,
        ),
    ] {
        let db = Connection::open_in_memory().unwrap();
        run(&db, opener);
        run(&db, "PRAGMA page_size=1024;");
        assert_eq!(
            run(&db, "PRAGMA temp.page_size;"),
            vec![vec![Value::Integer(expected)]],
            "{opener}"
        );
    }
    for (setup, expected) in [
        ("PRAGMA page_size=1024; PRAGMA page_size=3000;", 4096),
        ("PRAGMA page_size=1024; PRAGMA page_size=0;", 4096),
        ("CREATE TABLE t(a); PRAGMA page_size=8192;", 8192),
        (
            "PRAGMA page_size=1024; CREATE TEMP TABLE tt(a); PRAGMA page_size=8192;",
            1024,
        ),
    ] {
        let db = Connection::open_in_memory().unwrap();
        run(&db, setup);
        assert_eq!(
            run(&db, "PRAGMA temp.page_size;"),
            vec![vec![Value::Integer(expected)]],
            "{setup}"
        );
    }
}

#[test]
fn connection_pragmas_do_not_hold_readers() {
    for (pragma, reader) in [
        ("foreign_keys", false),
        ("recursive_triggers", false),
        ("page_size", false),
        ("user_version", true),
        ("schema_version", true),
        ("page_count", true),
        ("freelist_count", true),
        ("journal_mode", true),
        ("integrity_check", true),
        ("quick_check", true),
        ("table_info(t)", true),
        ("table_xinfo(t)", true),
        ("index_list(t)", true),
        ("index_info(ix)", true),
        ("index_xinfo(ix)", true),
    ] {
        let db = Connection::open_in_memory().unwrap();
        run(&db, "CREATE TABLE t(a); CREATE INDEX ix ON t(a)");
        let (mut s, _) = db.prepare(&format!("PRAGMA {pragma}")).unwrap().unwrap();
        assert_eq!(s.step().unwrap(), Step::Row, "{pragma}");
        let (mut dropper, _) = db.prepare("DROP TABLE t").unwrap().unwrap();
        if reader {
            assert_eq!(
                dropper.step().unwrap_err().code,
                ResultCode::Locked,
                "{pragma}"
            );
            s.reset();
        }
        assert_eq!(dropper.step().unwrap(), Step::Done, "{pragma}");
    }
}

#[test]
fn recursive_flag_applies_to_already_prepared_statements() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(x); CREATE TRIGGER tr AFTER INSERT ON t WHEN new.x<4 BEGIN INSERT INTO t VALUES(new.x+1); END;",
    );
    let (mut insert, _) = db.prepare("INSERT INTO t VALUES(1)").unwrap().unwrap();
    run(&db, "PRAGMA recursive_triggers=ON");
    assert_eq!(insert.step().unwrap(), Step::Done);
    assert_eq!(
        run(&db, "SELECT count(*) FROM t"),
        vec![vec![Value::Integer(4)]]
    );
    run(&db, "DELETE FROM t; PRAGMA recursive_triggers=OFF");
    insert.reset();
    assert_eq!(insert.step().unwrap(), Step::Done);
    assert_eq!(
        run(&db, "SELECT count(*) FROM t"),
        vec![vec![Value::Integer(2)]]
    );
}

#[test]
fn recursive_trigger_limit_stays_64_and_does_not_overflow_the_test_stack() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(x); CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO t VALUES(new.x+1); END; PRAGMA recursive_triggers=ON;",
    );
    let (mut s, _) = db.prepare("INSERT INTO t VALUES(1)").unwrap().unwrap();
    assert_eq!(
        s.step().unwrap_err().message,
        "too many levels of trigger recursion"
    );
    assert_eq!(
        run(&db, "SELECT count(*) FROM t"),
        vec![vec![Value::Integer(0)]]
    );
}

#[test]
fn partial_integrity_checks_only_the_selected_table_and_indexes() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "partial.db", OpenOptions::default()).unwrap();
    run(
        &db,
        "CREATE TABLE good(a); CREATE TABLE broken(a); CREATE INDEX good_index ON good(a); INSERT INTO good VALUES(1),(2); INSERT INTO broken VALUES(3);",
    );
    let root = match run(
        &db,
        "SELECT rootpage FROM sqlite_schema WHERE name='broken'",
    )[0][0]
    {
        Value::Integer(n) => n as usize,
        _ => panic!(),
    };
    db.close().unwrap();
    let mut bytes = vfs.file_bytes("partial.db").unwrap();
    let offset = (root - 1) * 4096;
    // Preserve the page kind so catalog loading succeeds; break its cell count.
    bytes[offset + 3..offset + 5].copy_from_slice(&u16::MAX.to_be_bytes());
    vfs.set_file_bytes("partial.db", bytes);
    let db = Connection::open(vfs, "partial.db", OpenOptions::default()).unwrap();
    assert_eq!(
        run(
            &db,
            "PRAGMA integrity_check(good); PRAGMA quick_check(good);"
        ),
        vec![vec![Value::text("ok")], vec![Value::text("ok")]]
    );
    let failures = run(&db, "PRAGMA integrity_check(1)");
    assert_eq!(failures.len(), 1);
    assert_ne!(failures, vec![vec![Value::text("ok")]]);
    // O2 emits the physical diagnostic, then Rewind of the broken root fails.
    let (mut check, _) = db
        .prepare("PRAGMA integrity_check(broken)")
        .unwrap()
        .unwrap();
    assert_eq!(check.step().unwrap(), Step::Row);
    assert_eq!(
        check.column(0).unwrap().to_owned(),
        Value::text(
            "*** in database main ***\nTree 3 page 3: btreeInitPage() returns error code 11"
        )
    );
    assert_eq!(check.step().unwrap_err().code, ResultCode::Corrupt);
}

#[test]
fn header_pragma_token_matrix_uses_get_int32_for_both_assignment_forms() {
    // O2 C API permits schema_version writes; its CLI starts in defensive mode
    // and silently ignores them, so this matrix belongs at the API boundary.
    let db = Connection::open_in_memory().unwrap();
    for name in ["user_version", "schema_version"] {
        for (token, expected) in [
            ("42", 42),
            ("-1", -1),
            ("2147483647", 2147483647),
            ("2147483648", 0),
            ("-2147483648", -2147483648),
            ("-2147483649", 0),
            ("0x10", 16),
            ("+0x10", 16),
            ("-0x10", 0),
            ("1e3", 1),
            ("1.75", 1),
            ("'0x10'", 16),
            ("'0x7fffffff'", 2147483647),
            ("'0x80000000'", 0),
            ("'0xffffffff'", 0),
            ("'+0x10'", 0),
            ("'-0x10'", 0),
            ("'0000000000000000042tail'", 42),
            ("'2147483648'", 0),
            ("'123abc'", 123),
            ("' 123'", 0),
            ("ON", 0),
            ("'on'", 0),
            ("abc", 0),
            ("''", 0),
        ] {
            for form in [format!("={token}"), format!("({token})")] {
                assert!(run(&db, &format!("PRAGMA {name}{form}")).is_empty());
                assert_eq!(
                    run(&db, &format!("PRAGMA {name}")),
                    vec![vec![Value::Integer(expected)]],
                    "{name}{form}"
                );
            }
        }
    }
}
