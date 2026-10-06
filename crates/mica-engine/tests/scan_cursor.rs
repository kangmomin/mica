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
fn rowid_order_scans_read_only_the_leaf_they_stop_in() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "scan.db", OpenOptions::default()).unwrap();
    run(
        &db,
        "PRAGMA page_size=512; CREATE TABLE t(a); INSERT INTO t VALUES(zeroblob(300)),(zeroblob(300));",
    );
    db.close().unwrap();
    let bytes = vfs.file_bytes("scan.db").unwrap();
    // Root page 2 is interior; its first cell points to the left leaf, its header to the right.
    assert_eq!(bytes[512], 5);
    let cell = 512 + usize::from(u16::from_be_bytes(bytes[524..526].try_into().unwrap()));
    let left = u32::from_be_bytes(bytes[cell..cell + 4].try_into().unwrap()) as usize;
    let right = u32::from_be_bytes(bytes[520..524].try_into().unwrap()) as usize;
    // O2 on the same files: ORDER BY rowid [DESC] LIMIT 1 and min()/max() return the row of the
    // intact leaf, and the unlimited scan returns it before reporting SQLITE_CORRUPT.
    for (damaged, kept, order, aggregate) in [(left, 2, "DESC", "max"), (right, 1, "ASC", "min")] {
        let mut broken = bytes.clone();
        broken[(damaged - 1) * 512] = 0;
        vfs.set_file_bytes("scan.db", broken);
        let db = Connection::open(vfs.clone(), "scan.db", OpenOptions::default()).unwrap();
        let row = vec![vec![Value::Integer(kept)]];
        let limited = format!("SELECT rowid FROM t ORDER BY rowid {order} LIMIT 1");
        assert_eq!(run(&db, &limited), row);
        assert_eq!(run(&db, &format!("SELECT {aggregate}(rowid) FROM t")), row);
        let sql = format!("SELECT rowid FROM t ORDER BY rowid {order}");
        let (mut s, _) = db.prepare(&sql).unwrap().unwrap();
        assert_eq!(s.step().unwrap(), Step::Row);
        assert_eq!(s.column(0).unwrap().to_owned(), Value::Integer(kept));
        assert_eq!(s.step().unwrap_err().code, ResultCode::Corrupt);
        drop(s);
        db.close().unwrap();
    }
}

fn outcome(db: &Connection, sql: &str) -> Result<Vec<Vec<Value>>, ResultCode> {
    let (mut s, _) = db.prepare(sql).map_err(|e| e.code)?.unwrap();
    let mut rows = Vec::new();
    while s.step().map_err(|e| e.code)? == Step::Row {
        rows.push(
            (0..s.column_count())
                .map(|i| s.column(i).unwrap().to_owned())
                .collect(),
        );
    }
    Ok(rows)
}

#[test]
fn early_stops_are_withheld_where_sqlite_evaluates_more() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "scan.db", OpenOptions::default()).unwrap();
    run(
        &db,
        "PRAGMA page_size=512; CREATE TABLE t(a, b INT, k INT NOT NULL, \"true\" INT);
         INSERT INTO t VALUES(zeroblob(300), 12, 7, 1),(zeroblob(300), 13, 7, 1);
         CREATE TABLE o(k INT); INSERT INTO o VALUES(7);",
    );
    db.close().unwrap();
    let mut bytes = vfs.file_bytes("scan.db").unwrap();
    assert_eq!(bytes[512], 5);
    let right = u32::from_be_bytes(bytes[520..524].try_into().unwrap()) as usize;
    bytes[(right - 1) * 512] = 0;
    vfs.set_file_bytes("scan.db", bytes);
    let db = Connection::open(vfs, "scan.db", OpenOptions::default()).unwrap();
    // Each first query keeps the full scan, which reaches the damaged leaf, because SQLite may
    // evaluate more than a scan that stops at row 1; its control stops in the first leaf.
    let one = |row: Vec<Value>| Ok(vec![row]);
    let i = Value::Integer;
    for (excluded, control, expected) in [
        // A cacheable term after another one: Mica evaluates WHERE out of order.
        (
            "SELECT rowid FROM t WHERE abs(b) > 0 AND k = 7 ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE k = 7 AND abs(b) > 0 ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        // Constant propagation makes the IN list constant.
        (
            "SELECT rowid FROM t WHERE b = 12 AND b IN (b, 99, 100) ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE b = 12 AND k IN (k, 99, 100) ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE b IN (12) AND b IN (b, 99, 100)",
            "SELECT min(rowid) FROM t WHERE b IN (12) AND k IN (k, 99, 100)",
            vec![i(1)],
        ),
        // Only a simple SELECT of the statement itself qualifies: below the top level SQLite may
        // rewrite a subquery together with the enclosing query.
        (
            "SELECT min(rowid) FROM t UNION ALL SELECT 5",
            "SELECT min(rowid) FROM t",
            vec![i(1)],
        ),
        (
            "SELECT (SELECT s.rowid FROM t AS s NOT INDEXED WHERE s.b < 13 ORDER BY s.rowid LIMIT 1) FROM o",
            "SELECT rowid FROM t NOT INDEXED WHERE b < 13 ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT m FROM (SELECT min(rowid) AS m FROM t LIMIT 1)",
            "SELECT min(rowid) AS m FROM t LIMIT 1",
            vec![i(1)],
        ),
        // COLLATE below a term's root or in a CASE/iif condition is evaluated as a value.
        (
            "SELECT rowid FROM t WHERE NOT ((b = 13 AND k = 7) COLLATE BINARY) ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE (b = 12 AND k = 7) COLLATE BINARY ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE b = 12 OR (k = 8 AND b = 13) COLLATE BINARY",
            "SELECT min(rowid) FROM t WHERE b = 12 OR (k = 8 AND b = 13)",
            vec![i(1)],
        ),
        (
            "SELECT rowid, CASE WHEN (b = 13 AND k = 7) COLLATE BINARY THEN 1 END FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, CASE WHEN b = 13 AND k = 7 THEN 1 END FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), Value::Null],
        ),
        (
            "SELECT rowid, iif((b = 13) COLLATE BINARY, 1, 0) FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, iif(b = 13, 1, 0) FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(0)],
        ),
        // A constant concatenation is evaluated before the scan.
        (
            "SELECT rowid, b + ('1' || '2') FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, b || '2' FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), Value::text("122")],
        ),
        (
            "SELECT min(rowid) FROM t WHERE b = 12 OR b = ('1' || '2')",
            "SELECT min(rowid) FROM t WHERE b = 12 OR b = 1 + 2",
            vec![i(1)],
        ),
        // A double-quoted name that binds no column is a string constant.
        (
            "SELECT rowid, b + (\"x\" || '2') FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, b + (\"b\" || '2') FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(134)],
        ),
        (
            "SELECT rowid FROM t WHERE k = \"7\" AND k IN (k, 99, 100) ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE k = \"k\" AND k IN (k, 99, 100) ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        // A null test of a NOT NULL column or of the rowid is a constant for SQLite.
        (
            "SELECT rowid, k IS NULL FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, b IS NULL FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(0)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE +k IS NOT NULL",
            "SELECT min(rowid) FROM t WHERE +b IS NOT NULL",
            vec![i(1)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE k NOTNULL",
            "SELECT min(rowid) FROM t WHERE b NOTNULL",
            vec![i(1)],
        ),
        (
            "SELECT rowid, rowid ISNULL FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, (rowid + 0) ISNULL FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(0)],
        ),
        // TRUE bound to a column.
        (
            "SELECT rowid, true FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, \"true\" FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(1)],
        ),
        // A name bound to no column that SQLite may resolve to a result alias where Mica does
        // not, or the reverse: TRUE/FALSE naming an alias, a result-column name that is no `AS`
        // alias, and an ORDER BY term naming an alias another result column shares.
        (
            "SELECT rowid, b AS \"false\" FROM t ORDER BY rowid, false LIMIT 1",
            "SELECT rowid, b AS f FROM t ORDER BY rowid, false LIMIT 1",
            vec![i(1), i(12)],
        ),
        (
            "SELECT rowid, b AS \"false\" FROM t WHERE NOT false ORDER BY rowid LIMIT 1",
            "SELECT rowid, b AS f FROM t WHERE NOT false ORDER BY rowid LIMIT 1",
            vec![i(1), i(12)],
        ),
        (
            "SELECT rowid, b + 0 FROM t WHERE \"b + 0\" > 0 ORDER BY rowid LIMIT 1",
            "SELECT rowid, b + 0 FROM t WHERE b + 0 > 0 ORDER BY rowid LIMIT 1",
            vec![i(1), i(12)],
        ),
        (
            "SELECT rowid, b + 0 FROM t ORDER BY rowid, \"b + 0\" + 1 LIMIT 1",
            "SELECT rowid, b + 0 FROM t ORDER BY rowid, b + 1 LIMIT 1",
            vec![i(1), i(12)],
        ),
        (
            "SELECT rowid, b AS rowid FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid AS r, b FROM t ORDER BY r LIMIT 1",
            vec![i(1), i(12)],
        ),
    ] {
        assert_eq!(
            outcome(&db, excluded),
            Err(ResultCode::Corrupt),
            "{excluded}"
        );
        assert_eq!(outcome(&db, control), one(expected), "{control}");
    }
}

/// Damages the right leaf of the two-leaf table whose interior root is page `root` (512-byte pages).
fn damage_right_leaf(bytes: &mut [u8], root: usize) {
    let page = (root - 1) * 512;
    assert_eq!(bytes[page], 5);
    let right = u32::from_be_bytes(bytes[page + 8..page + 12].try_into().unwrap()) as usize;
    bytes[(right - 1) * 512] = 0;
}

#[test]
fn early_stops_need_audited_expressions_and_no_column_named_rowid() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "scan.db", OpenOptions::default()).unwrap();
    run(
        &db,
        "PRAGMA page_size=512;
         CREATE TABLE t(a, b INT, s TEXT, n TEXT COLLATE NOCASE, k INT NOT NULL);
         INSERT INTO t VALUES(zeroblob(300), 12, 'x', 'x', 7),(zeroblob(300), 13, 'y', 'y', 7);
         CREATE TABLE r(a, \"rowid\" INT); INSERT INTO r VALUES(zeroblob(300), 10),(zeroblob(300), 20);
         CREATE TABLE q(a, OID INT); INSERT INTO q VALUES(zeroblob(300), 10),(zeroblob(300), 20);
         CREATE TABLE w(a, _rowid_ INT); INSERT INTO w VALUES(zeroblob(300), 10),(zeroblob(300), 20);",
    );
    let roots = run(
        &db,
        "SELECT rootpage FROM sqlite_schema WHERE name IN ('t', 'r', 'q', 'w') ORDER BY name",
    );
    db.close().unwrap();
    let mut bytes = vfs.file_bytes("scan.db").unwrap();
    for root in roots {
        let Value::Integer(root) = root[0] else {
            panic!("rootpage")
        };
        damage_right_leaf(&mut bytes, root as usize);
    }
    vfs.set_file_bytes("scan.db", bytes);
    let db = Connection::open(vfs, "scan.db", OpenOptions::default()).unwrap();
    // Each first query keeps the full scan, which reaches the damaged leaf, because an expression
    // or name in it is outside what both engines evaluate alike; its control stops in the first
    // leaf (in WHERE, result columns and ORDER BY keys).
    let i = Value::Integer;
    for (excluded, control, expected) in [
        // A hex literal: SQLite rejects a negated minimum while generating code.
        (
            "SELECT rowid FROM t WHERE b > -0x1 ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE b > -1 ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid, CASE WHEN b = 12 THEN 1 ELSE 0x10 END FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, CASE WHEN b = 12 THEN 1 ELSE 16 END FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(1)],
        ),
        (
            "SELECT rowid FROM t ORDER BY rowid, b + 0x1 LIMIT 1",
            "SELECT rowid FROM t ORDER BY rowid, b + 1 LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE b <> 0X0",
            "SELECT min(rowid) FROM t WHERE b <> 0",
            vec![i(1)],
        ),
        // Unary minus over a parenthesized number: SQLite sees no parentheses.
        (
            "SELECT rowid FROM t WHERE b > -(1) ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE b > -1 ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid, -(12) FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, -(b + 0) FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(-12)],
        ),
        (
            "SELECT rowid FROM t ORDER BY rowid, b - -(1) LIMIT 1",
            "SELECT rowid FROM t ORDER BY rowid, b - -1 LIMIT 1",
            vec![i(1)],
        ),
        // LIKE and GLOB validate their pattern before their NULL checks in SQLite.
        (
            "SELECT rowid FROM t WHERE s LIKE 'x' ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE s = 'x' ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid, s GLOB 'x' FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, s = 'x' FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(1)],
        ),
        (
            "SELECT rowid FROM t ORDER BY rowid, s LIKE 'x' LIMIT 1",
            "SELECT rowid FROM t ORDER BY rowid, s = 'x' LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE s LIKE 'x'",
            "SELECT min(rowid) FROM t WHERE s = 'x'",
            vec![i(1)],
        ),
        // A function outside the audited list, or with DISTINCT or ORDER BY.
        (
            "SELECT rowid FROM t WHERE substr(s, 1) = 'x' ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE ifnull(s, '') = 'x' ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid, upper(s) FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, typeof(s) FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), Value::text("text")],
        ),
        (
            "SELECT rowid FROM t ORDER BY rowid, lower(s) LIMIT 1",
            "SELECT rowid FROM t ORDER BY rowid, length(s) LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid, max(b, 1) FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, coalesce(b, 1) FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(12)],
        ),
        (
            "SELECT rowid, abs(b ORDER BY b) FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, abs(b) FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(12)],
        ),
        (
            "SELECT rowid FROM t WHERE abs(b ORDER BY b) > 0 ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE abs(b) > 0 ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid FROM t ORDER BY rowid, abs(b ORDER BY b) LIMIT 1",
            "SELECT rowid FROM t ORDER BY rowid, abs(b) LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid, abs(b) FROM t ORDER BY rowid, abs(b ORDER BY b) LIMIT 1",
            "SELECT rowid, abs(b) FROM t ORDER BY rowid, abs(b) LIMIT 1",
            vec![i(1), i(12)],
        ),
        (
            "SELECT rowid, abs(DISTINCT b) FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, iif(b, abs(b), 0) FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(12)],
        ),
        // Subqueries.
        (
            "SELECT rowid FROM t WHERE b IN (SELECT 12) ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE b IN (12) ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid, (SELECT 1) FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, nullif(1, 2) FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(1)],
        ),
        (
            "SELECT rowid FROM t ORDER BY rowid, (SELECT 1) LIMIT 1",
            "SELECT rowid FROM t ORDER BY rowid, b LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE EXISTS (SELECT 1)",
            "SELECT min(rowid) FROM t WHERE 1",
            vec![i(1)],
        ),
        // A list IN compares with its left operand's collation only in SQLite.
        (
            "SELECT rowid FROM t WHERE s IN ('X' COLLATE NOCASE, 'z') ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE s IN ('x', 'z') ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid, s IN ('X' COLLATE NOCASE, 'z') FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, s IN ('x', 'z') FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(1)],
        ),
        (
            "SELECT rowid FROM t ORDER BY rowid, s IN ('x' COLLATE NOCASE, 'z') LIMIT 1",
            "SELECT rowid FROM t ORDER BY rowid, s IN ('x', 'z') LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT rowid FROM t WHERE 'X' IN (n, 'z') ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE 'x' IN (s, 'z') ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE 'X' IN (+n, 'z')",
            "SELECT min(rowid) FROM t WHERE 'x' IN (+s, 'z')",
            vec![i(1)],
        ),
        // An equality written the other way round propagates too; a null test under unary minus
        // is reduced too.
        (
            "SELECT rowid FROM t WHERE 12 = b AND b IN (b, 99, 100) ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t WHERE 12 = b AND k IN (k, 99, 100) ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(rowid) FROM t WHERE 12 = b AND b IN (b, 99, 100)",
            "SELECT min(rowid) FROM t WHERE 12 = b AND k IN (k, 99, 100)",
            vec![i(1)],
        ),
        (
            "SELECT rowid, -k IS NULL FROM t ORDER BY rowid LIMIT 1",
            "SELECT rowid, -b IS NULL FROM t ORDER BY rowid LIMIT 1",
            vec![i(1), i(0)],
        ),
        // A real column named like the rowid: Mica's result names confuse it with the rowid.
        (
            "SELECT oid FROM r ORDER BY oid LIMIT 1",
            "SELECT oid FROM t ORDER BY oid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(_rowid_) FROM r",
            "SELECT min(_rowid_) FROM t",
            vec![i(1)],
        ),
        (
            "SELECT rowid FROM q ORDER BY rowid LIMIT 1",
            "SELECT rowid FROM t ORDER BY rowid LIMIT 1",
            vec![i(1)],
        ),
        (
            "SELECT min(oid) FROM w",
            "SELECT min(oid) FROM t",
            vec![i(1)],
        ),
    ] {
        assert_eq!(
            outcome(&db, excluded),
            Err(ResultCode::Corrupt),
            "{excluded}"
        );
        assert_eq!(outcome(&db, control), Ok(vec![expected]), "{control}");
    }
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
