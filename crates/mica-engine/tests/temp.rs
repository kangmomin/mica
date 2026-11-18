use mica_engine::{Connection, OpenOptions, ResultCode, Step, Value};
use mica_storage::vfs::{MemoryVfs, Vfs};

fn run<V: Vfs>(db: &Connection<V>, mut sql: &str) -> Vec<Vec<Value>> {
    let mut rows = Vec::new();
    while let Some((mut statement, used)) = db.prepare(sql).unwrap() {
        while statement.step().unwrap() == Step::Row {
            rows.push(
                (0..statement.column_count())
                    .map(|i| statement.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        sql = &sql[used..];
    }
    rows
}

#[test]
fn temp_lifetime_shadowing_and_reprepare() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "temp-main.db", OpenOptions::default()).unwrap();
    run(&db, "CREATE TABLE t(a); INSERT INTO t VALUES(1)");
    let (mut query, _) = db.prepare("SELECT * FROM t").unwrap().unwrap();
    run(&db, "CREATE TEMP TABLE t(a,b); INSERT INTO t VALUES(2,3)");
    assert_eq!(query.step().unwrap(), Step::Row);
    assert_eq!(query.column_count(), 2);
    assert_eq!(query.column(0).unwrap().to_owned(), Value::Integer(2));
    query.reset();
    run(&db, "DROP TABLE temp.t");
    assert_eq!(query.step().unwrap(), Step::Row);
    assert_eq!(query.column_count(), 1);
    assert_eq!(query.column(0).unwrap().to_owned(), Value::Integer(1));
    drop(query);
    run(&db, "CREATE TEMP TABLE t(x); INSERT INTO t VALUES(9)");
    db.close().unwrap();
    let db = Connection::open(vfs, "temp-main.db", OpenOptions::default()).unwrap();
    assert_eq!(run(&db, "SELECT * FROM t"), vec![vec![Value::Integer(1)]]);
    assert!(run(&db, "SELECT name FROM sqlite_temp_schema").is_empty());
}

#[test]
fn temp_transactions_and_statement_abort() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE m(x); CREATE TEMP TABLE t(x UNIQUE); INSERT INTO t VALUES(1); BEGIN; INSERT INTO m VALUES(3); INSERT INTO t VALUES(2)",
    );
    let (mut insert, _) = db
        .prepare("INSERT INTO t VALUES(4),(1),(5)")
        .unwrap()
        .unwrap();
    assert_eq!(insert.step().unwrap_err().code, ResultCode::Constraint);
    assert_eq!(
        run(&db, "SELECT x FROM t ORDER BY x"),
        vec![vec![Value::Integer(1)], vec![Value::Integer(2)]]
    );
    run(
        &db,
        "PRAGMA temp.user_version=42; CREATE TEMP TABLE rolled(x); ROLLBACK",
    );
    assert!(run(&db, "SELECT * FROM m").is_empty());
    assert_eq!(run(&db, "SELECT * FROM t"), vec![vec![Value::Integer(1)]]);
    assert_eq!(
        run(&db, "PRAGMA temp.user_version"),
        vec![vec![Value::Integer(0)]]
    );
    assert!(db.prepare("SELECT * FROM temp.rolled").is_err());
}
