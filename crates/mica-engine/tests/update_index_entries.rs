//! UPDATE rewrites exactly the index entries whose stored form changes: an entry is left in place
//! only when its key values are identical bit for bit and its partial-index membership is the
//! same. SQL cannot see every difference (Mica's INDEXED BY reads values from the table, and
//! integrity_check compares 1 with 1.0 and 0.0 with -0.0 as equal), so these tests read the
//! stored index entries through the storage API.
use mica_engine::{Connection, OpenOptions, Step, Value};
use mica_storage::{
    btree::{Btree, KeyField, KeySpec},
    paged_btree::PagedBtree,
    txn_pager::TxnPager,
    vfs::MemoryVfs,
};
use mica_types::Collation;

fn run(db: &Connection, mut sql: &str) -> Vec<Value> {
    let mut values = Vec::new();
    while let Some((mut s, used)) = db.prepare(sql).unwrap() {
        while s.step().unwrap() == Step::Row {
            values.push(s.column(0).unwrap().to_owned());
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
    let root = match run(
        &db,
        &format!("SELECT rootpage FROM sqlite_schema WHERE name='{name}'"),
    )[..]
    {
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

fn real_bits(entries: &[(Vec<Value>, i64)]) -> Vec<(Option<u64>, i64)> {
    entries
        .iter()
        .map(|(key, rowid)| match key[..] {
            [Value::Real(r)] => (Some(r.to_bits()), *rowid),
            _ => (None, *rowid),
        })
        .collect()
}

#[test]
fn integer_and_real_keys_are_rewritten_in_their_new_class() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY, u, f); CREATE INDEX iu ON t(u);
                 INSERT INTO t VALUES(1, 1, 0), (2, 2.0, 0)";
    let entries = entries_after(setup, "UPDATE t SET u = 1.0 WHERE id = 1", "iu", &[BINARY]);
    assert_eq!(
        entries,
        [(vec![Value::Real(1.0)], 1), (vec![Value::Real(2.0)], 2)]
    );
    assert!(matches!(entries[0].0[..], [Value::Real(_)]));
    let entries = entries_after(setup, "UPDATE t SET u = 2 WHERE id = 2", "iu", &[BINARY]);
    assert!(
        matches!(entries[1].0[..], [Value::Integer(2)]),
        "{entries:?}"
    );
    // An UPDATE of an unindexed column keeps every entry as it was.
    let entries = entries_after(setup, "UPDATE t SET f = f + 1", "iu", &[BINARY]);
    assert!(
        matches!(entries[0].0[..], [Value::Integer(1)]),
        "{entries:?}"
    );
    assert!(
        matches!(entries[1].0[..], [Value::Real(r)] if r == 2.0),
        "{entries:?}"
    );
}

#[test]
fn signed_zero_keys_are_rewritten() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY, u); CREATE INDEX iu ON t(u);
                 INSERT INTO t VALUES(1, 0.0), (2, -0.0)";
    let before = entries_after(setup, "SELECT 1", "iu", &[BINARY]);
    assert_eq!(
        real_bits(&before),
        [(Some(0.0f64.to_bits()), 1), (Some((-0.0f64).to_bits()), 2)]
    );
    // Literals: `-u` is `0 - u` (sqlite3ExprCodeTarget TK_UMINUS), which is +0.0 for both.
    let after = entries_after(
        setup,
        "UPDATE t SET u = -0.0 WHERE id = 1; UPDATE t SET u = 0.0 WHERE id = 2",
        "iu",
        &[BINARY],
    );
    assert_eq!(
        real_bits(&after),
        [(Some((-0.0f64).to_bits()), 1), (Some(0.0f64.to_bits()), 2)]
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
    assert_eq!(
        entries_after(setup, update, "ic", &[nocase]),
        [(vec![Value::text("KEY")], 1)]
    );
    assert_eq!(
        entries_after(setup, update, "idr", &[rtrim]),
        [(vec![Value::text("a  ")], 1)]
    );
}

#[test]
fn partial_index_membership_changes_with_the_same_key() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY, a, b); CREATE INDEX ip ON t(a) WHERE b > 0;
                 INSERT INTO t VALUES(1, 7, 0), (2, 8, 1)";
    assert_eq!(
        entries_after(setup, "UPDATE t SET b = 1 WHERE id = 1", "ip", &[BINARY]),
        [(vec![Value::Integer(7)], 1), (vec![Value::Integer(8)], 2)]
    );
    assert_eq!(
        entries_after(setup, "UPDATE t SET b = 0 WHERE id = 2", "ip", &[BINARY]),
        []
    );
}

#[test]
fn expression_keys_follow_the_new_value_class() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY, e); CREATE INDEX ie ON t(abs(e));
                 INSERT INTO t VALUES(1, -3)";
    // abs(-3) and abs(3) are the same key: the entry stays; abs(3.0) is REAL: it is rewritten.
    assert_eq!(
        entries_after(setup, "UPDATE t SET e = 3", "ie", &[BINARY]),
        [(vec![Value::Integer(3)], 1)]
    );
    let entries = entries_after(setup, "UPDATE t SET e = 3.0", "ie", &[BINARY]);
    assert!(
        matches!(entries[..], [(ref k, 1)] if matches!(k[..], [Value::Real(r)] if r == 3.0)),
        "{entries:?}"
    );
}
