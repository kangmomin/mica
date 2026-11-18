//! OP_MakeRecord limits include the encoded header and every index field.
use mica_engine::{Connection, ResultCode, Step, Value};

fn execute(db: &Connection, sql: &str) {
    let (mut s, _) = db.prepare(sql).unwrap().unwrap();
    assert_eq!(s.step().unwrap(), Step::Done);
}
fn too_big(db: &Connection, sql: &str, value: Value) {
    let (mut s, _) = db.prepare(sql).unwrap().unwrap();
    s.bind(1, value).unwrap();
    let e = s.step().unwrap_err();
    // O2: SQLITE_TOOBIG (18), including zero-filled payloads. These columns
    // total exactly 1e9 payload bytes; their serial types/header exceed it.
    assert_eq!(e.code, ResultCode::TooBig);
    assert_eq!(e.message, "string or blob too big");
}
#[test]
fn insert_and_update_check_combined_size_before_encoding() {
    let db = Connection::open_in_memory().unwrap();
    let columns = (0..1000).map(|i| format!("c{i}")).collect::<Vec<_>>();
    execute(&db, &format!("CREATE TABLE t({})", columns.join(",")));
    // Bytes is shared, so the input occupies one MB, not one GB. Any attempt
    // to materialize the oversized record is unnecessary and catches the bug.
    let blob = Value::blob(&vec![0; 1_000_000]);
    let values = vec!["?1"; 1000].join(",");
    too_big(
        &db,
        &format!("INSERT INTO t VALUES({values})"),
        blob.clone(),
    );
    execute(&db, "INSERT INTO t DEFAULT VALUES");
    let sets = columns
        .iter()
        .map(|c| format!("{c}=?1"))
        .collect::<Vec<_>>()
        .join(",");
    too_big(&db, &format!("UPDATE t SET {sets}"), blob);
    let (mut s, _) = db
        .prepare("SELECT count(*), c0, c999 FROM t")
        .unwrap()
        .unwrap();
    assert_eq!(s.step().unwrap(), Step::Row);
    assert_eq!(s.column(0).unwrap().to_owned(), Value::Integer(1));
    assert_eq!(s.column(1).unwrap().to_owned(), Value::Null);
    assert_eq!(s.column(2).unwrap().to_owned(), Value::Null);
}
#[test]
fn repeated_index_fields_count_toward_the_limit() {
    let db = Connection::open_in_memory().unwrap();
    execute(&db, "CREATE TABLE t(a)");
    execute(
        &db,
        &format!("CREATE INDEX ti ON t({})", vec!["a"; 1000].join(",")),
    );
    too_big(
        &db,
        "INSERT INTO t VALUES(?1)",
        Value::blob(&vec![0; 1_000_000]),
    );
    let (mut s, _) = db.prepare("SELECT count(*) FROM t").unwrap().unwrap();
    assert_eq!(s.step().unwrap(), Step::Row);
    assert_eq!(s.column(0).unwrap().to_owned(), Value::Integer(0));
}

#[test]
fn create_index_rejects_oversized_keys_and_rolls_back_schema() {
    let db = Connection::open_in_memory().unwrap();
    execute(&db, "CREATE TABLE t(a)");
    let (mut insert, _) = db.prepare("INSERT INTO t VALUES(?1)").unwrap().unwrap();
    insert.bind(1, Value::blob(&vec![0; 1_000_000])).unwrap();
    assert_eq!(insert.step().unwrap(), Step::Done);
    drop(insert);
    let sql = format!("CREATE INDEX ti ON t({})", vec!["a"; 1000].join(","));
    let (mut create, _) = db.prepare(&sql).unwrap().unwrap();
    assert_eq!(create.step().unwrap_err().code, ResultCode::TooBig);
    drop(create);
    let (mut s, _) = db
        .prepare("SELECT count(*) FROM sqlite_schema WHERE name='ti'")
        .unwrap()
        .unwrap();
    assert_eq!(s.step().unwrap(), Step::Row);
    assert_eq!(s.column(0).unwrap().to_owned(), Value::Integer(0));
}
