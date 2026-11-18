use mica_engine::{Connection, OpenOptions, ResultCode, Step, Value};
use mica_storage::vfs::MemoryVfs;

fn run<V: mica_storage::vfs::Vfs>(db: &Connection<V>, sql: &str) -> Vec<Vec<Value>> {
    let mut tail = sql;
    let mut rows = Vec::new();
    while let Some((mut statement, used)) = db.prepare(tail).unwrap() {
        while statement.step().unwrap() == Step::Row {
            rows.push(
                (0..statement.column_count())
                    .map(|i| statement.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        tail = &tail[used..];
    }
    rows
}

#[test]
fn core_catalog_insert_select_and_reopen() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "core.db", OpenOptions::default()).unwrap();
    assert_eq!(
        run(
            &db,
            "CREATE TABLE t(id INTEGER PRIMARY KEY, n TEXT, r REAL); INSERT INTO t(n,r) VALUES ('b',2),('a','1.5'); SELECT id,n,typeof(r) FROM t WHERE r>=1 ORDER BY n;"
        ),
        vec![
            vec![Value::Integer(2), Value::text("a"), Value::text("real")],
            vec![Value::Integer(1), Value::text("b"), Value::text("real")]
        ]
    );
    assert_eq!(db.changes(), 2);
    assert_eq!(db.total_changes(), 2);
    assert_eq!(db.last_insert_rowid(), 2);
    db.close().unwrap();
    let db = Connection::open(vfs, "core.db", OpenOptions::default()).unwrap();
    assert_eq!(
        run(&db, "SELECT n FROM t ORDER BY id"),
        vec![vec![Value::text("b")], vec![Value::text("a")]]
    );
}

#[test]
fn parameters_and_statement_lifecycle() {
    let db = Connection::open_in_memory().unwrap();
    let (mut stmt, used) = db
        .prepare("SELECT ?2 AS x, :v, :v; SELECT 99")
        .unwrap()
        .unwrap();
    assert_eq!(&"SELECT ?2 AS x, :v, :v; SELECT 99"[used..], " SELECT 99");
    assert_eq!(stmt.column_name(0), Some("x"));
    assert_eq!(stmt.parameter_count(), 3);
    assert_eq!(stmt.parameter_index(":v"), Some(3));
    assert_eq!(stmt.column(0).unwrap_err().code, ResultCode::Misuse);
    stmt.bind(2, Value::Integer(5)).unwrap();
    stmt.bind(3, Value::text("ok")).unwrap();
    assert_eq!(stmt.step().unwrap(), Step::Row);
    assert_eq!(stmt.column(0).unwrap().to_owned(), Value::Integer(5));
    assert_eq!(
        stmt.bind(0, Value::Null).unwrap_err().code,
        ResultCode::Misuse
    );
    assert_eq!(stmt.step().unwrap(), Step::Done);
    assert_eq!(stmt.step().unwrap(), Step::Row);
    stmt.reset();
    stmt.clear_bindings();
    assert_eq!(
        stmt.bind(0, Value::Null).unwrap_err().code,
        ResultCode::Range
    );
    assert_eq!(stmt.step().unwrap(), Step::Row);
    assert_eq!(stmt.column(0).unwrap().to_owned(), Value::Null);
}

#[test]
fn transactions_restore_rows_and_catalog() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(a UNIQUE); INSERT INTO t VALUES(1); BEGIN; INSERT INTO t VALUES(2); CREATE TABLE gone(x); ROLLBACK;",
    );
    assert!(db.is_autocommit());
    assert_eq!(run(&db, "SELECT a FROM t"), vec![vec![Value::Integer(1)]]);
    assert!(db.prepare("SELECT * FROM gone").is_err());
    let (mut s, _) = db
        .prepare("INSERT INTO t VALUES(3),(1),(4)")
        .unwrap()
        .unwrap();
    assert_eq!(s.step().unwrap_err().code, ResultCode::Constraint);
    assert_eq!(run(&db, "SELECT a FROM t"), vec![vec![Value::Integer(1)]]);
}

#[test]
fn prepares_validate_empty_and_unreachable_inputs() {
    let db = Connection::open_in_memory().unwrap();
    run(&db, "CREATE TABLE t(a)");
    for sql in [
        "SELECT missing FROM t",
        "SELECT coalesce(1,missing) FROM t WHERE 0",
        "SELECT nonexistent(1) WHERE 0",
        "SELECT sum(a) FROM t WHERE sum(a)>0",
        "SELECT sum(sum(a)) FROM t",
        "INSERT INTO t VALUES(1,2)",
        "UPDATE t SET missing=2",
    ] {
        assert!(db.prepare(sql).is_err(), "{sql}");
    }
    assert!(db.prepare(" -- only a comment\n ; ").unwrap().is_none());
}

#[test]
fn reader_locks_and_automatic_reprepare() {
    let db = Connection::open_in_memory().unwrap();
    run(&db, "CREATE TABLE t(a); INSERT INTO t VALUES(1);");
    let (mut reader, _) = db.prepare("SELECT * FROM t WHERE a > ?").unwrap().unwrap();
    reader.bind(1, Value::Integer(0)).unwrap();
    assert_eq!(reader.step().unwrap(), Step::Row);
    let (mut dropper, _) = db.prepare("DROP TABLE t").unwrap().unwrap();
    assert_eq!(dropper.step().unwrap_err().code, ResultCode::Locked);
    reader.reset();
    assert_eq!(dropper.step().unwrap(), Step::Done);
    assert!(reader.step().is_err());
    run(&db, "CREATE TABLE t(a,b); INSERT INTO t VALUES(2,'new');");
    assert_eq!(reader.step().unwrap(), Step::Row);
    assert_eq!(reader.column_count(), 2);
    assert_eq!(reader.column(1).unwrap().to_owned(), Value::text("new"));
    reader.reset();
    let (mut constants, _) = db.prepare("SELECT 1").unwrap().unwrap();
    assert_eq!(constants.step().unwrap(), Step::Row);
    run(&db, "DROP TABLE t");
}

#[test]
fn sparse_parameter_names_keep_the_first_spelling_per_slot() {
    let db = Connection::open_in_memory().unwrap();
    // sqlite3.c:109678: an explicit numeric index gains a name only if unnamed.
    let (s, _) = db
        .prepare("SELECT :a, ?1, ?02, ?2, ?, :a")
        .unwrap()
        .unwrap();
    assert_eq!(s.parameter_count(), 3);
    assert_eq!(s.parameter_index(":a"), Some(1));
    assert_eq!(s.parameter_index("?1"), None);
    assert_eq!(s.parameter_index("?02"), Some(2));
    assert_eq!(s.parameter_index("?2"), None);
}

#[test]
fn closing_rolls_back_and_schema_headers_are_transactional() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "txn.db", OpenOptions::default()).unwrap();
    run(
        &db,
        "CREATE TABLE t(a); BEGIN; INSERT INTO t VALUES(1); CREATE TABLE lost(x);",
    );
    db.close().unwrap();
    let db = Connection::open(vfs.clone(), "txn.db", OpenOptions::default()).unwrap();
    assert_eq!(
        run(&db, "SELECT count(*) FROM t; PRAGMA schema_version;"),
        vec![vec![Value::Integer(0)], vec![Value::Integer(1)]]
    );
    assert!(db.prepare("SELECT * FROM lost").is_err());
    db.close().unwrap();
    let file = vfs.file_bytes("txn.db").unwrap();
    assert_eq!(&file[44..48], &4u32.to_be_bytes());
    assert_eq!(&file[56..60], &1u32.to_be_bytes());
}

#[test]
fn deep_and_malformed_expressions_return_without_panicking() {
    let db = Connection::open_in_memory().unwrap();
    let expression = std::iter::repeat_n("1", 900).collect::<Vec<_>>().join("+");
    let (mut deep, _) = db
        .prepare(&format!("SELECT {expression}"))
        .unwrap()
        .unwrap();
    assert_eq!(deep.step().unwrap(), Step::Row);
    assert_eq!(deep.column(0).unwrap().to_owned(), Value::Integer(900));
    for sql in [
        "SELECT (",
        "SELECT '\u{0}",
        "CREATE TABLE t(",
        "SELECT ?0",
        "SELECT ?32767",
        "SELECT 1 FROM (SELECT)",
    ] {
        assert!(db.prepare(sql).is_err(), "{sql:?}");
    }
}

#[test]
fn runtime_error_is_delivered_after_prior_rows() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(a);INSERT INTO t VALUES(1),(-9223372036854775808)",
    );
    let (mut s, _) = db.prepare("SELECT abs(a) FROM t").unwrap().unwrap();
    assert_eq!(s.step().unwrap(), Step::Row);
    assert_eq!(s.column(0).unwrap().to_owned(), Value::Integer(1));
    assert_eq!(s.step().unwrap_err().message, "integer overflow");
    assert_eq!(s.step().unwrap(), Step::Row);
}
