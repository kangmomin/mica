//! UPDATE rewrites exactly the index entries whose stored form changes: an entry is left in place
//! only when its key values are identical bit for bit and its partial-index membership is the
//! same. SQL cannot see every difference (Mica's INDEXED BY reads values from the table, and
//! integrity_check compares 1 with 1.0 and 0.0 with -0.0 as equal), so these tests read the
//! stored index entries through the storage API.
use mica_engine::{Connection, OpenOptions, ResultCode, Step, Value};
use mica_storage::{
    btree::{Btree, KeyField, KeySpec},
    paged_btree::PagedBtree,
    txn_pager::TxnPager,
    vfs::MemoryVfs,
};
use mica_types::Collation;

fn run(db: &Connection, mut sql: &str) -> Vec<Vec<Value>> {
    let mut values = Vec::new();
    while let Some((mut s, used)) = db.prepare(sql).unwrap() {
        while s.step().unwrap() == Step::Row {
            values.push(
                (0..s.column_count())
                    .map(|i| s.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        sql = &sql[used..];
    }
    values
}

/// Runs `setup`, then `update`, and returns the entries of index `name` as (key, rowid).
fn entries_after(
    setup: &str,
    update: &str,
    name: &str,
    spec: &[KeyField],
) -> Vec<(Vec<Value>, i64)> {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "u.db", OpenOptions::default()).unwrap();
    run(&db, setup);
    run(&db, update);
    let roots = run(
        &db,
        &format!("SELECT rootpage FROM sqlite_schema WHERE name='{name}'"),
    );
    assert_eq!(roots.len(), 1);
    let root = match roots[0][..] {
        [Value::Integer(root)] => u32::try_from(root).unwrap(),
        ref other => panic!("no index {name}: {other:?}"),
    };
    db.close().unwrap();
    let pager = TxnPager::open(vfs, "u.db", false, 4096, 0, 64).unwrap();
    let mut tree = PagedBtree::new(pager);
    tree.begin_read().unwrap();
    let spec = KeySpec {
        fields: spec.to_vec(),
    };
    let mut c = tree.index_cursor(root, &spec).unwrap();
    let mut out = Vec::new();
    let mut more = tree.first(&mut c).unwrap();
    while more {
        let mut key = Vec::new();
        tree.index_key(&mut c, &mut key).unwrap();
        out.push((key, tree.rowid(&mut c).unwrap()));
        more = tree.next(&mut c).unwrap();
    }
    out
}

const BINARY: KeyField = KeyField {
    collation: Collation::Binary,
    descending: false,
};

/// Do not use Value::PartialEq here: rewrite_row uses that very implementation.
fn assert_entries(actual: Vec<(Vec<Value>, i64)>, expected: &[(Vec<Value>, i64)]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for ((key, rowid), (wanted, wanted_rowid)) in actual.iter().zip(expected) {
        assert_eq!(rowid, wanted_rowid);
        assert_eq!(key.len(), wanted.len());
        for (value, wanted) in key.iter().zip(wanted) {
            match (value, wanted) {
                (Value::Null, Value::Null) => {}
                (Value::Integer(a), Value::Integer(b)) => assert_eq!(a, b),
                (Value::Real(a), Value::Real(b)) => assert_eq!(a.to_bits(), b.to_bits()),
                (Value::Text(a), Value::Text(b)) | (Value::Blob(a), Value::Blob(b)) => {
                    assert_eq!(a.as_bytes(), b.as_bytes());
                }
                _ => panic!("stored variant differs: {value:?}, expected {wanted:?}"),
            }
        }
    }
}

#[test]
fn integer_and_real_keys_are_rewritten_in_their_new_class() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY, u, f); CREATE INDEX iu ON t(u);
                 INSERT INTO t VALUES(1, 1, 0), (2, 1.0, 0)";
    let entries = entries_after(setup, "UPDATE t SET u = 1.0 WHERE id = 1", "iu", &[BINARY]);
    assert_entries(
        entries,
        &[(vec![Value::Real(1.0)], 1), (vec![Value::Real(1.0)], 2)],
    );
    assert_entries(
        entries_after(setup, "UPDATE t SET u = 1 WHERE id = 2", "iu", &[BINARY]),
        &[(vec![Value::Integer(1)], 1), (vec![Value::Integer(1)], 2)],
    );
    // An UPDATE of an unindexed column keeps every entry as it was.
    assert_entries(
        entries_after(setup, "UPDATE t SET f = f + 1", "iu", &[BINARY]),
        &[(vec![Value::Integer(1)], 1), (vec![Value::Real(1.0)], 2)],
    );
}

#[test]
fn signed_zero_keys_are_rewritten() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY, u); CREATE INDEX iu ON t(u);
                 INSERT INTO t VALUES(1, 0.0), (2, -0.0)";
    let before = entries_after(setup, "SELECT 1", "iu", &[BINARY]);
    assert_entries(
        before,
        &[(vec![Value::Real(0.0)], 1), (vec![Value::Real(-0.0)], 2)],
    );
    // Literals: `-u` is `0 - u` (sqlite3ExprCodeTarget TK_UMINUS), which is +0.0 for both.
    let after = entries_after(
        setup,
        "UPDATE t SET u = -0.0 WHERE id = 1; UPDATE t SET u = 0.0 WHERE id = 2",
        "iu",
        &[BINARY],
    );
    assert_entries(
        after,
        &[(vec![Value::Real(-0.0)], 1), (vec![Value::Real(0.0)], 2)],
    );
}

#[test]
fn collation_equal_text_keys_are_rewritten_with_their_new_bytes() {
    let setup =
        "CREATE TABLE t(id INTEGER PRIMARY KEY, c TEXT COLLATE NOCASE, d TEXT COLLATE RTRIM);
                 CREATE INDEX ic ON t(c); CREATE INDEX idr ON t(d);
                 INSERT INTO t VALUES(1, 'Key', 'a')";
    let update = "UPDATE t SET c = 'KEY', d = 'a  ' WHERE id = 1";
    let nocase = KeyField {
        collation: Collation::NoCase,
        descending: false,
    };
    let rtrim = KeyField {
        collation: Collation::RTrim,
        descending: false,
    };
    assert_entries(
        entries_after(setup, update, "ic", &[nocase]),
        &[(vec![Value::text("KEY")], 1)],
    );
    assert_entries(
        entries_after(setup, update, "idr", &[rtrim]),
        &[(vec![Value::text("a  ")], 1)],
    );
}

#[test]
fn partial_index_membership_changes_with_the_same_key() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY, a, b); CREATE INDEX ip ON t(a) WHERE b > 0;
                 INSERT INTO t VALUES(1, 7, 0), (2, 8, 1)";
    assert_entries(
        entries_after(setup, "UPDATE t SET b = 1 WHERE id = 1", "ip", &[BINARY]),
        &[(vec![Value::Integer(7)], 1), (vec![Value::Integer(8)], 2)],
    );
    assert_entries(
        entries_after(setup, "UPDATE t SET b = 0 WHERE id = 2", "ip", &[BINARY]),
        &[],
    );
}

#[test]
fn expression_keys_follow_the_new_value_class() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY, e); CREATE INDEX ie ON t(abs(e));
                 INSERT INTO t VALUES(1, -3)";
    // abs(-3) and abs(3) are the same key: the entry stays; abs(3.0) is REAL: it is rewritten.
    assert_entries(
        entries_after(setup, "UPDATE t SET e = 3", "ie", &[BINARY]),
        &[(vec![Value::Integer(3)], 1)],
    );
    assert_entries(
        entries_after(setup, "UPDATE t SET e = 3.0", "ie", &[BINARY]),
        &[(vec![Value::Real(3.0)], 1)],
    );
}

#[test]
fn blob_and_null_keys_keep_their_storage_classes() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY,a); CREATE INDEX ia ON t(a);
                 INSERT INTO t VALUES(1,'Key'),(2,x'00FF'),(3,NULL)";
    assert_entries(
        entries_after(
            setup,
            "UPDATE t SET a=CASE id WHEN 1 THEN x'4B6579' WHEN 2 THEN NULL ELSE 'Key' END",
            "ia",
            &[BINARY],
        ),
        &[
            (vec![Value::Null], 2),
            (vec![Value::text("Key")], 3),
            (vec![Value::blob(b"Key")], 1),
        ],
    );
}

#[test]
fn recursive_unique_replace_rereads_the_stored_row() {
    // P2 plan §3.3, E1 v5 replace-index-integrity.sql/.json: O2 rejects this
    // program with CursorLock, so pin base's outputs instead of a difftest.
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "PRAGMA recursive_triggers=ON;
         CREATE TABLE t(id INTEGER PRIMARY KEY,a UNIQUE,b);
         CREATE INDEX ib ON t(b);
         INSERT INTO t VALUES(1,1,10),(2,2,20);
         CREATE TRIGGER ad AFTER DELETE ON t WHEN old.id=2 BEGIN
           UPDATE t SET b=11 WHERE id=1;
         END;
         UPDATE OR REPLACE t SET a=2 WHERE id=1;",
    );
    assert_eq!(
        run(&db, "SELECT id,a,b FROM t NOT INDEXED ORDER BY id"),
        [vec![
            Value::Integer(1),
            Value::Integer(2),
            Value::Integer(10)
        ]]
    );
    let indexed = run(&db, "SELECT id,b FROM t INDEXED BY ib ORDER BY b,id");
    assert_eq!(indexed, [vec![Value::Integer(1), Value::Integer(10)]]);
    assert_eq!(
        indexed,
        run(&db, "SELECT id,b FROM t NOT INDEXED ORDER BY b,id")
    );
    assert_eq!(
        run(&db, "SELECT changes(),total_changes()"),
        [vec![Value::Integer(1), Value::Integer(4)]]
    );
    assert_eq!(
        run(&db, "PRAGMA integrity_check"),
        [vec![Value::text("ok")]]
    );
}

#[test]
fn oversized_update_checks_record_before_new_index_keys() {
    let db = Connection::open_in_memory().unwrap();
    let columns = (0..1000).map(|i| format!("c{i}")).collect::<Vec<_>>();
    run(
        &db,
        &format!(
            "CREATE TABLE t(id INTEGER PRIMARY KEY,a,b,{});
             CREATE INDEX ia ON t(a); CREATE INDEX ie ON t(abs(b));
             INSERT INTO t(id,a,b) VALUES(1,1,1),(2,2,2);",
            columns.join(",")
        ),
    );
    let sets = columns
        .iter()
        .map(|c| format!("{c}=?1"))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!("UPDATE OR FAIL t SET a=a+10,b=-9223372036854775808,{sets} WHERE id=1");
    let (mut statement, _) = db.prepare(&sql).unwrap().unwrap();
    // Bytes is shared: 1 MB input, not a 1 GB allocation. In the base order,
    // encode_row's TOOBIG must precede the new abs(b) integer-overflow error.
    statement.bind(1, Value::blob(&vec![0; 1_000_000])).unwrap();
    let error = statement.step().unwrap_err();
    assert_eq!(error.code, ResultCode::TooBig);
    assert_eq!(error.message, "string or blob too big");
    drop(statement);
    assert_eq!(
        run(&db, "SELECT id,a,b,c0,c999 FROM t NOT INDEXED ORDER BY id"),
        [
            vec![
                Value::Integer(1),
                Value::Integer(1),
                Value::Integer(1),
                Value::Null,
                Value::Null
            ],
            vec![
                Value::Integer(2),
                Value::Integer(2),
                Value::Integer(2),
                Value::Null,
                Value::Null
            ],
        ]
    );
    assert_eq!(
        run(&db, "SELECT changes(),total_changes()"),
        [vec![Value::Integer(0), Value::Integer(2)]]
    );
    assert_eq!(
        run(&db, "PRAGMA integrity_check"),
        [vec![Value::text("ok")]]
    );
    run(&db, "UPDATE t SET a=a+10 WHERE id=2");
    assert_eq!(
        run(&db, "SELECT id,a FROM t INDEXED BY ia ORDER BY a,id"),
        run(&db, "SELECT id,a FROM t NOT INDEXED ORDER BY a,id")
    );
    assert_eq!(
        run(&db, "PRAGMA integrity_check"),
        [vec![Value::text("ok")]]
    );
}
