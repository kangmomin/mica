//! Cursor termination and record expansion on single-table SELECTs.
use mica_engine::{Connection, OpenOptions, ResultCode, Step, Value};
use mica_storage::{
    btree::Btree, paged_btree::PagedBtree, record, txn_pager::TxnPager, vfs::MemoryVfs,
};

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
fn limit_does_not_read_the_next_leaf_and_errors_follow_prior_rows() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "scan.db", OpenOptions::default()).unwrap();
    run(
        &db,
        "PRAGMA page_size=512; CREATE TABLE t(a); INSERT INTO t VALUES(zeroblob(300)),(zeroblob(300));",
    );
    db.close().unwrap();
    let mut bytes = vfs.file_bytes("scan.db").unwrap();
    // The two large records occupy separate leaves. Damage only the second.
    assert_eq!(bytes[512], 5);
    let right = u32::from_be_bytes(bytes[520..524].try_into().unwrap()) as usize;
    bytes[(right - 1) * 512] = 0;
    vfs.set_file_bytes("scan.db", bytes);
    let db = Connection::open(vfs, "scan.db", OpenOptions::default()).unwrap();
    // O2 OP_Next is reached only after the row's LIMIT check. LIMIT 0 also
    // avoids the scan. A full scan returns row 1 before reporting CORRUPT.
    assert!(run(&db, "SELECT rowid FROM t LIMIT 0").is_empty());
    assert_eq!(
        run(&db, "SELECT rowid FROM t LIMIT 1"),
        vec![vec![Value::Integer(1)]]
    );
    let (mut s, _) = db.prepare("SELECT rowid FROM t").unwrap().unwrap();
    assert_eq!(s.step().unwrap(), Step::Row);
    assert_eq!(s.column(0).unwrap().to_owned(), Value::Integer(1));
    assert_eq!(s.step().unwrap_err().code, ResultCode::Corrupt);
}

#[test]
fn streamed_records_expand_defaults_and_restore_real_affinity() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "scan.db", OpenOptions::default()).unwrap();
    run(
        &db,
        "CREATE TABLE t(a INTEGER PRIMARY KEY,r REAL DEFAULT 3,c TEXT DEFAULT 'x')",
    );
    db.close().unwrap();
    let pager = TxnPager::open(vfs.clone(), "scan.db", false, 4096, 0, 64).unwrap();
    let mut tree = PagedBtree::new(pager);
    tree.begin_write().unwrap();
    let mut cursor = tree.table_cursor(2).unwrap();
    let mut bytes = Vec::new();
    for (id, values) in [
        (1, vec![Value::Null]),
        (2, vec![Value::Null, Value::Integer(7)]),
    ] {
        record::encode(&values, 4, &mut bytes);
        tree.table_insert(&mut cursor, id, &bytes).unwrap();
    }
    tree.commit().unwrap();
    drop(tree);
    let db = Connection::open(vfs, "scan.db", OpenOptions::default()).unwrap();
    assert_eq!(
        run(&db, "SELECT a,r,typeof(r),c FROM t WHERE c='x'"),
        vec![
            vec![
                Value::Integer(1),
                Value::Real(3.0),
                Value::text("real"),
                Value::text("x")
            ],
            vec![
                Value::Integer(2),
                Value::Real(7.0),
                Value::text("real"),
                Value::text("x")
            ],
        ]
    );
    assert_eq!(
        run(&db, "SELECT count(*),sum(r),max(c) FROM t"),
        vec![vec![Value::Integer(2), Value::Real(10.0), Value::text("x")]]
    );
}
