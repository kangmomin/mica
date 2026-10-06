//! O2 expectations: sqlite3Pragma(INTEGRITY_CHECK), SQLite 3.45.1.
//! Files are constructed through the public storage API so invalid logical rows
//! bypass SQL constraints without relying on any engine implementation detail.
use mica_engine::{Connection, Error, OpenOptions, ResultCode, Step, Value};
use mica_storage::{
    btree::{Btree, KeyField, KeySpec, SeekOp},
    paged_btree::PagedBtree,
    record,
    txn_pager::TxnPager,
    vfs::MemoryVfs,
};
use mica_types::Collation;

fn run(db: &Connection, mut sql: &str) -> Result<Vec<String>, Error> {
    let mut rows = Vec::new();
    while let Some((mut s, used)) = db.prepare(sql)? {
        while s.step()? == Step::Row {
            rows.push(match s.column(0).unwrap().to_owned() {
                Value::Text(b) => String::from_utf8(b.as_bytes().to_vec()).unwrap(),
                v => format!("{v:?}"),
            });
        }
        sql = &sql[used..];
    }
    Ok(rows)
}
fn seed(sql: &str) -> MemoryVfs {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "ic.db", OpenOptions::default()).unwrap();
    run(&db, sql).unwrap();
    db.close().unwrap();
    vfs
}
fn edit(vfs: &MemoryVfs, root: u32, rowid: i64, values: &[Value]) {
    let pager = TxnPager::open(vfs.clone(), "ic.db", false, 4096, 0, 64).unwrap();
    let mut tree = PagedBtree::new(pager);
    tree.begin_write().unwrap();
    let mut c = tree.table_cursor(root).unwrap();
    let mut bytes = Vec::new();
    record::encode(values, 4, &mut bytes);
    tree.table_insert(&mut c, rowid, &bytes).unwrap();
    tree.commit().unwrap();
    drop(tree);
}
fn open(vfs: &MemoryVfs) -> Connection {
    Connection::open(vfs.clone(), "ic.db", OpenOptions::default()).unwrap()
}
#[test]
fn missing_indexes_are_reported_in_sqlite_order_with_row_ordinals_and_limits() {
    let vfs = seed(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, a TEXT UNIQUE, b); CREATE INDEX tb ON t(b); INSERT INTO t VALUES(42,'old',1),(80,'valid',2)",
    );
    edit(
        &vfs,
        2,
        42,
        &[Value::Null, Value::text("new"), Value::Integer(3)],
    );
    let db = open(&vfs);
    // O2: latest explicit index first, then automatic indexes; N is a scan
    // ordinal, NOT the INTEGER PRIMARY KEY value (42).
    let want = [
        "row 1 missing from index tb",
        "row 1 missing from index sqlite_autoindex_t_1",
    ];
    assert_eq!(run(&db, "PRAGMA integrity_check").unwrap(), want);
    assert_eq!(run(&db, "PRAGMA integrity_check(1)").unwrap(), &want[..1]);
    assert_eq!(run(&db, "PRAGMA integrity_check(t)").unwrap(), want);
    assert_eq!(run(&db, "PRAGMA quick_check").unwrap(), ["ok"]);
}
#[test]
fn not_null_check_and_affinity_checks_include_quick_check() {
    let vfs = seed(
        "CREATE TABLE t(a TEXT NOT NULL, b INTEGER, c CHECK(c>0), d CHECK(d>0)); INSERT INTO t VALUES('a',1,1,1)",
    );
    edit(
        &vfs,
        2,
        1,
        &[
            Value::Null,
            Value::text("0123"),
            Value::Integer(-1),
            Value::Integer(-2),
        ],
    );
    let db = open(&vfs);
    // O2 checks CHECK constraints in BOTH pragmas, and reports only one CHECK
    // failure per row even when multiple constraints fail (sqlite3.c:139699).
    for pragma in ["integrity_check", "quick_check"] {
        assert_eq!(
            run(&db, &format!("PRAGMA {pragma}")).unwrap(),
            [
                "NULL value in t.a",
                "TEXT value in t.b",
                "CHECK constraint failed in t"
            ]
        );
    }
    drop(db);
    edit(
        &vfs,
        2,
        1,
        &[
            Value::Integer(5),
            Value::text("12x"),
            Value::Null,
            Value::Integer(1),
        ],
    );
    assert_eq!(
        run(&open(&vfs), "PRAGMA integrity_check").unwrap(),
        ["NUMERIC value in t.a"]
    );
    edit(
        &vfs,
        2,
        1,
        &[
            Value::blob(&[1]),
            Value::text("12x"),
            Value::Null,
            Value::Integer(1),
        ],
    );
    assert_eq!(run(&open(&vfs), "PRAGMA integrity_check").unwrap(), ["ok"]);
}
#[test]
fn index_counts_partial_predicates_and_exact_collated_values() {
    let vfs = seed(
        "CREATE TABLE t(a TEXT COLLATE NOCASE,b); CREATE INDEX ix ON t(a) WHERE b>0; INSERT INTO t VALUES('Alpha',1),('omit',0)",
    );
    edit(&vfs, 2, 1, &[Value::text("alpha"), Value::Integer(1)]);
    assert_eq!(
        run(&open(&vfs), "PRAGMA integrity_check").unwrap(),
        ["row 1 values differ from index ix"]
    );
    edit(&vfs, 2, 1, &[Value::text("Alpha"), Value::Integer(0)]);
    assert_eq!(
        run(&open(&vfs), "PRAGMA integrity_check").unwrap(),
        ["wrong # of entries in index ix"]
    );
    let pager = TxnPager::open(vfs.clone(), "ic.db", false, 4096, 0, 64).unwrap();
    let mut tree = PagedBtree::new(pager);
    tree.begin_write().unwrap();
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::NoCase,
            descending: false,
        }],
    };
    let mut c = tree.index_cursor(3, &spec).unwrap();
    assert!(
        tree.seek_index(&mut c, &[Value::text("Alpha")], SeekOp::Eq)
            .unwrap()
    );
    tree.delete(&mut c).unwrap();
    tree.commit().unwrap();
    drop(tree);
    assert_eq!(run(&open(&vfs), "PRAGMA integrity_check").unwrap(), ["ok"]);
}
#[test]
fn malformed_records_and_missing_roots_are_corrupt() {
    let vfs = seed("CREATE TABLE t(a)");
    let pager = TxnPager::open(vfs.clone(), "ic.db", false, 4096, 0, 64).unwrap();
    let mut tree = PagedBtree::new(pager);
    tree.begin_write().unwrap();
    let mut c = tree.table_cursor(2).unwrap();
    tree.table_insert(&mut c, 1, &[2, 127]).unwrap();
    tree.commit().unwrap();
    drop(tree);
    // O2's OP_Column failure becomes a diagnostic row via OP_IntegrityCk's
    // corruption handler (sqlite3.c:139834), not an execution error.
    for pragma in ["integrity_check", "quick_check"] {
        assert_eq!(
            run(&open(&vfs), &format!("PRAGMA {pragma}")).unwrap(),
            ["database disk image is malformed"]
        );
    }
    let vfs = seed("CREATE TABLE t(a UNIQUE)");
    let pager = TxnPager::open(vfs.clone(), "ic.db", false, 4096, 0, 64).unwrap();
    let mut tree = PagedBtree::new(pager);
    tree.begin_write().unwrap();
    let mut c = tree.table_cursor(1).unwrap();
    assert!(tree.seek_rowid(&mut c, 2, SeekOp::Eq).unwrap());
    tree.delete(&mut c).unwrap();
    tree.commit().unwrap();
    drop(tree);
    let err = run(&open(&vfs), "INSERT INTO t VALUES(1)").unwrap_err();
    assert_eq!(err.code, ResultCode::Corrupt);
    assert_eq!(err.message, "database disk image is malformed");
}
#[test]
fn header_incremental_vacuum_and_freelist_counts() {
    let vfs = seed("CREATE TABLE t(a); INSERT INTO t VALUES(1)");
    let base = vfs.file_bytes("ic.db").unwrap();
    let mut bytes = base.clone();
    bytes[64..68].copy_from_slice(&1u32.to_be_bytes());
    vfs.set_file_bytes("ic.db", bytes);
    assert_eq!(
        run(&open(&vfs), "PRAGMA integrity_check").unwrap(),
        ["*** in database main ***\nincremental_vacuum enabled with a max rootpage of zero"]
    );
    assert_eq!(
        run(&open(&vfs), "PRAGMA integrity_check(t)").unwrap(),
        ["ok"]
    );
    let mut bytes = base;
    bytes[36..40].copy_from_slice(&2u32.to_be_bytes());
    vfs.set_file_bytes("ic.db", bytes);
    assert_eq!(
        run(&open(&vfs), "PRAGMA quick_check").unwrap(),
        ["*** in database main ***\nFreelist: size is 0 but should be 2"]
    );
}

#[test]
fn physical_reports_do_not_add_spurious_logical_cursor_failures() {
    let vfs = seed("CREATE TABLE t(a); CREATE INDEX ia ON t(a); INSERT INTO t VALUES(1),(2)");
    let mut bytes = vfs.file_bytes("ic.db").unwrap();
    let root = 8192;
    let first = u16::from_be_bytes(bytes[root + 8..root + 10].try_into().unwrap());
    let second = u16::from_be_bytes(bytes[root + 10..root + 12].try_into().unwrap());
    bytes[root + 5..root + 7].copy_from_slice(&4095u16.to_be_bytes());
    vfs.set_file_bytes("ic.db", bytes);
    // O2 reports both bad offsets, then can still probe the unchanged records.
    // Its logical cursor does not re-run the physical free-space checks.
    let want = format!(
        "*** in database main ***\nTree 3 page 3 cell 1: Offset {second} out of range 4095..4092\nTree 3 page 3 cell 0: Offset {first} out of range 4095..4092"
    );
    for pragma in ["integrity_check", "quick_check"] {
        assert_eq!(
            run(&open(&vfs), &format!("PRAGMA {pragma}")).unwrap(),
            std::slice::from_ref(&want)
        );
    }
}

#[test]
fn structural_and_logical_errors_share_the_budget() {
    let vfs = seed("CREATE TABLE t(a NOT NULL,b CHECK(b>0)); INSERT INTO t VALUES(1,1)");
    edit(&vfs, 2, 42, &[Value::Null, Value::Integer(-1)]);
    let mut bytes = vfs.file_bytes("ic.db").unwrap();
    bytes[64..68].copy_from_slice(&1u32.to_be_bytes());
    vfs.set_file_bytes("ic.db", bytes);
    let want = [
        "*** in database main ***\nincremental_vacuum enabled with a max rootpage of zero",
        "NULL value in t.a",
        "CHECK constraint failed in t",
    ];
    for limit in 1..=4 {
        assert_eq!(
            run(&open(&vfs), &format!("PRAGMA integrity_check({limit})")).unwrap(),
            want[..limit.min(3)]
        );
    }
}

#[test]
fn reserved_index_serial_types_follow_record_compare_order() {
    let vfs = seed("CREATE TABLE t(a UNIQUE); INSERT INTO t VALUES(1),(2)");
    let mut bytes = vfs.file_bytes("ic.db").unwrap();
    let root = 8192;
    let pointer = u16::from_be_bytes(bytes[root + 8..root + 10].try_into().unwrap()) as usize;
    bytes[root + pointer + 2] = 11;
    vfs.set_file_bytes("ic.db", bytes);
    // Unlike OP_Column, sqlite3VdbeRecordCompare orders reserved serial 11
    // above numeric probes (serial 10 remains NULL). The first damaged entry makes both seeks miss.
    assert_eq!(
        run(&open(&vfs), "PRAGMA integrity_check").unwrap(),
        [
            "row 1 missing from index sqlite_autoindex_t_1",
            "row 2 missing from index sqlite_autoindex_t_1",
        ]
    );
    assert_eq!(run(&open(&vfs), "PRAGMA quick_check").unwrap(), ["ok"]);
}
