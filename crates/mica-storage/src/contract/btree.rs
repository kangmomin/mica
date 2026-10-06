//! B-tree and cursor contract (T0c suite ②): ordering, seeks, table and index payload sizes across
//! overflow boundaries, numeric boundary keys, bookmark semantics of concurrent cursors under
//! deletes/inserts/splits/page reuse/savepoint rollback, cursor lifetime and tree identity, index
//! ordering under collations and directions, header meta fields, transactions and savepoints.

use std::cmp::Ordering;

use mica_types::{Collation, ResultCode, Value};

use super::SplitMix64;
use crate::btree::{Btree, KeyField, KeySpec, Meta, SeekOp, TreeKind};
use crate::model::{ModelBtree, ModelCursor};
use crate::pager::{Pgno, SavepointId, TxnState};

/// Creates and reopens the B-tree layer under test.
pub trait BtreeHarness {
    /// Implementation under test.
    type B: Btree;
    /// A fresh empty database with the given page geometry and clean-page cache size.
    fn create(&mut self, page_size: usize, reserved: usize, cache_pages: usize) -> Self::B;
    /// Closes `btree` (an open transaction is rolled back) and reopens the same database.
    fn reopen(&mut self, btree: Self::B) -> Self::B;
}

/// Harness running the suite against [`ModelBtree`] itself.
pub struct ModelHarness;

impl BtreeHarness for ModelHarness {
    type B = ModelBtree;
    fn create(&mut self, _page_size: usize, _reserved: usize, _cache_pages: usize) -> ModelBtree {
        ModelBtree::new()
    }
    fn reopen(&mut self, btree: ModelBtree) -> ModelBtree {
        btree.reopen()
    }
}

/// Number of randomized differential runs in [`run_all`].
pub const DIFFERENTIAL_SEEDS: u64 = 16;
const DIFFERENTIAL_STEPS: usize = 3000;
const ALL_OPS: [SeekOp; 5] = [SeekOp::Lt, SeekOp::Le, SeekOp::Eq, SeekOp::Ge, SeekOp::Gt];
const ALL_META: [Meta; 4] = [
    Meta::SchemaCookie,
    Meta::SchemaFormat,
    Meta::TextEncoding,
    Meta::UserVersion,
];

/// Runs every B-tree contract case.
pub fn run_all<H: BtreeHarness>(h: &mut H) {
    empty_schema_table(h);
    table_scan_and_seek(h);
    payload_sizes(h);
    overwrite_changes_size_class(h);
    delete_during_scan(h);
    concurrent_cursors(h);
    bookmarks_survive_restructuring(h);
    index_order_and_seek(h);
    index_collation_and_duplicates(h);
    index_entry_seek(h);
    transactions_and_savepoints(h);
    begin_read_inside_transactions(h);
    drop_and_clear(h);
    misuse_errors(h);
    writes_need_a_write_transaction(h);
    dead_cursors_reject_every_operation(h);
    meta_fields(h);
    cursor_lifetime_and_tree_identity(h);
    foreign_cursor_database_identity(h);
    foreign_index_cursor_database_identity(h);
    savepoint_handles_are_unique_across_reopen(h);
    index_cursor_survives_savepoint_rollback(h);
    keyspec_survives_full_rollback(h);
    keyspec_survives_reopen_rollback(h);
    index_overflow_keys(h);
    numeric_boundary_keys(h);
    nocase_nul_keys(h);
    non_utf8_text_keys(h);
    foreign_table_seek_database_identity(h);
    for rollback_snapshots in [true, false] {
        begin_write_error_preserves_transaction(h, rollback_snapshots);
    }
    unpositioned_table_payload(h);
    unpositioned_index_key(h);
    unpositioned_cursor_reads(h);
    savepoint_descendants_are_invalidated(h);
    for seed in 0..DIFFERENTIAL_SEEDS {
        differential(h, seed);
    }
}

fn code<T>(result: mica_types::Result<T>) -> Option<ResultCode> {
    result.err().map(|e| e.code)
}

fn payload_for(rowid: i64, len: usize) -> Vec<u8> {
    let mut rng = SplitMix64::new(rowid as u64 ^ ((len as u64) << 40));
    (0..len).map(|_| rng.next_u64() as u8).collect()
}

fn scan_rowids<B: Btree>(b: &mut B, root: Pgno, forward: bool) -> Vec<i64> {
    let mut c = b.table_cursor(root).unwrap();
    let mut out = Vec::new();
    let mut ok = if forward {
        b.first(&mut c).unwrap()
    } else {
        b.last(&mut c).unwrap()
    };
    while ok {
        out.push(b.rowid(&mut c).unwrap());
        ok = if forward {
            b.next(&mut c).unwrap()
        } else {
            b.prev(&mut c).unwrap()
        };
    }
    out
}

fn expected_seek(sorted: &[i64], probe: i64, op: SeekOp) -> Option<i64> {
    match op {
        SeekOp::Eq => sorted.binary_search(&probe).ok().map(|_| probe),
        SeekOp::Ge => sorted.iter().copied().find(|&r| r >= probe),
        SeekOp::Gt => sorted.iter().copied().find(|&r| r > probe),
        SeekOp::Le => sorted.iter().rev().copied().find(|&r| r <= probe),
        SeekOp::Lt => sorted.iter().rev().copied().find(|&r| r < probe),
    }
}

fn empty_schema_table<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(4096, 0, 64);
    b.begin_read().unwrap();
    let mut c = b.table_cursor(1).unwrap();
    assert!(
        !b.first(&mut c).unwrap(),
        "an empty database has an empty sqlite_schema"
    );
    assert_eq!(b.max_rowid(1).unwrap(), None);
    b.commit().unwrap();
    b.begin_write().unwrap();
    let mut c = b.table_cursor(1).unwrap();
    b.table_insert(&mut c, 1, b"schema row").unwrap();
    b.commit().unwrap();
    let mut b = h.reopen(b);
    b.begin_read().unwrap();
    assert_eq!(scan_rowids(&mut b, 1, true), vec![1]);
    b.commit().unwrap();
}

fn table_scan_and_seek<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(512, 0, 16);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut rowids: Vec<i64> = (0..600).map(|i| i * 3 - 700).collect();
    rowids.extend([i64::MIN, i64::MAX, i64::MIN + 1, i64::MAX - 1]);
    let mut rng = SplitMix64::new(42);
    for i in (1..rowids.len()).rev() {
        rowids.swap(i, rng.index(i + 1));
    }
    let mut c = b.table_cursor(root).unwrap();
    for &r in &rowids {
        b.table_insert(&mut c, r, &payload_for(r, (r.unsigned_abs() % 40) as usize))
            .unwrap();
        assert_eq!(
            b.rowid(&mut c).unwrap(),
            r,
            "insert positions the cursor on the new row"
        );
    }
    rowids.sort_unstable();
    assert_eq!(scan_rowids(&mut b, root, true), rowids);
    let mut reversed = rowids.clone();
    reversed.reverse();
    assert_eq!(scan_rowids(&mut b, root, false), reversed);
    assert_eq!(b.max_rowid(root).unwrap(), Some(i64::MAX));
    // max_rowid of a table holding only negative rowids (the next implicit rowid is then -4).
    let neg = b.create_tree(TreeKind::Table).unwrap();
    let mut n = b.table_cursor(neg).unwrap();
    b.table_insert(&mut n, -5, b"").unwrap();
    assert_eq!(b.max_rowid(neg).unwrap(), Some(-5));
    b.table_insert(&mut n, -9, b"").unwrap();
    assert_eq!(b.max_rowid(neg).unwrap(), Some(-5));
    let probes = [
        i64::MIN,
        i64::MIN + 1,
        -701,
        -700,
        -699,
        -1,
        0,
        1,
        2,
        1096,
        1097,
        1100,
        i64::MAX - 1,
        i64::MAX,
    ];
    for probe in probes {
        for op in ALL_OPS {
            let found = b.seek_rowid(&mut c, probe, op).unwrap();
            let want = expected_seek(&rowids, probe, op);
            assert_eq!(found, want.is_some(), "seek {op:?} {probe}");
            if let Some(w) = want {
                assert_eq!(b.rowid(&mut c).unwrap(), w, "seek {op:?} {probe}");
                let mut payload = Vec::new();
                b.payload(&mut c, &mut payload).unwrap();
                assert_eq!(payload, payload_for(w, (w.unsigned_abs() % 40) as usize));
            } else {
                assert!(!b.is_valid(&mut c).unwrap());
                assert!(!b.next(&mut c).unwrap(), "EOF is sticky");
            }
        }
    }
    b.commit().unwrap();
}

fn payload_sizes<H: BtreeHarness>(h: &mut H) {
    for (page_size, reserved) in [(512usize, 0usize), (1024, 8), (4096, 0), (65536, 0)] {
        let usable = page_size - reserved;
        // Table-leaf local payload limits (fileformat2 §1.6) and overflow page capacity.
        let max_local = usable - 35;
        let min_local = (usable - 12) * 32 / 255 - 23;
        let overflow = usable - 4;
        let mut lengths = vec![
            0,
            1,
            2,
            127,
            128,
            129,
            min_local - 1,
            min_local,
            min_local + 1,
        ];
        lengths.extend([max_local - 1, max_local, max_local + 1, max_local + 2]);
        lengths.extend([
            min_local + overflow - 1,
            min_local + overflow,
            min_local + overflow + 1,
        ]);
        lengths.extend([max_local + 3 * overflow, 3 * page_size + 17]);
        let mut b = h.create(page_size, reserved, 8);
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Table).unwrap();
        let mut c = b.table_cursor(root).unwrap();
        for (i, &len) in lengths.iter().enumerate() {
            b.table_insert(&mut c, i as i64, &payload_for(i as i64, len))
                .unwrap();
        }
        b.commit().unwrap();
        let mut b = h.reopen(b);
        b.begin_read().unwrap();
        let mut c = b.table_cursor(root).unwrap();
        let mut payload = Vec::new();
        for (i, &len) in lengths.iter().enumerate() {
            assert!(b.seek_rowid(&mut c, i as i64, SeekOp::Eq).unwrap());
            b.payload(&mut c, &mut payload).unwrap();
            assert_eq!(
                payload,
                payload_for(i as i64, len),
                "page {page_size} payload length {len}"
            );
        }
        b.commit().unwrap();
    }
}

fn overwrite_changes_size_class<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 16);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    let mut payload = Vec::new();
    for len in [10, 5000, 3, 1100, 0, 20_000, 7] {
        b.table_insert(&mut c, 5, &payload_for(5, len)).unwrap();
        b.payload(&mut c, &mut payload).unwrap();
        assert_eq!(payload, payload_for(5, len), "overwrite to length {len}");
    }
    assert_eq!(scan_rowids(&mut b, root, true), vec![5]);
    b.commit().unwrap();
}

fn delete_during_scan<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(512, 0, 8);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    for r in 1..=400 {
        b.table_insert(&mut c, r, &payload_for(r, 30)).unwrap();
    }
    let mut ok = b.first(&mut c).unwrap();
    while ok {
        let r = b.rowid(&mut c).unwrap();
        if r % 3 == 0 {
            b.delete(&mut c).unwrap();
            assert!(
                !b.is_valid(&mut c).unwrap(),
                "a deleted row leaves the cursor between entries"
            );
        }
        ok = b.next(&mut c).unwrap();
        if ok {
            let next = b.rowid(&mut c).unwrap();
            assert_eq!(next, r + 1, "next after deleting {r} is the following row");
        }
    }
    let want: Vec<i64> = (1..=400).filter(|r| r % 3 != 0).collect();
    assert_eq!(scan_rowids(&mut b, root, true), want);
    // Backward deletion of everything.
    let mut ok = b.last(&mut c).unwrap();
    while ok {
        b.delete(&mut c).unwrap();
        ok = b.prev(&mut c).unwrap();
    }
    assert!(scan_rowids(&mut b, root, true).is_empty());
    b.commit().unwrap();
}

fn concurrent_cursors<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(4096, 0, 64);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut w = b.table_cursor(root).unwrap();
    for r in [10, 20, 30, 40, 50] {
        b.table_insert(&mut w, r, &payload_for(r, 8)).unwrap();
    }
    let mut c = b.table_cursor(root).unwrap();
    assert!(b.seek_rowid(&mut c, 20, SeekOp::Eq).unwrap());
    assert!(b.seek_rowid(&mut w, 20, SeekOp::Eq).unwrap());
    b.delete(&mut w).unwrap();
    assert!(!b.is_valid(&mut c).unwrap(), "row deleted under the cursor");
    assert!(b.next(&mut c).unwrap());
    assert_eq!(b.rowid(&mut c).unwrap(), 30);
    b.table_insert(&mut w, 25, &payload_for(25, 8)).unwrap();
    assert!(
        b.is_valid(&mut c).unwrap(),
        "insert elsewhere keeps the cursor on its row"
    );
    assert!(b.prev(&mut c).unwrap());
    assert_eq!(
        b.rowid(&mut c).unwrap(),
        25,
        "rows inserted by another cursor are visible"
    );
    assert!(b.seek_rowid(&mut w, 25, SeekOp::Eq).unwrap());
    b.delete(&mut w).unwrap();
    assert!(b.next(&mut c).unwrap());
    assert_eq!(
        b.rowid(&mut c).unwrap(),
        30,
        "next from a deleted bookmark is the next larger key"
    );
    b.table_insert(&mut w, 30, &payload_for(30, 999)).unwrap();
    let mut payload = Vec::new();
    b.payload(&mut c, &mut payload).unwrap();
    assert_eq!(
        payload,
        payload_for(30, 999),
        "reads see the current payload of the bookmarked row"
    );
    assert!(b.last(&mut c).unwrap());
    assert!(!b.next(&mut c).unwrap());
    b.table_insert(&mut w, 60, &payload_for(60, 8)).unwrap();
    assert!(!b.next(&mut c).unwrap(), "an EOF cursor stays at EOF");
    // Delete the bookmarked row and re-insert the same key: the cursor is on it again.
    assert!(b.seek_rowid(&mut c, 40, SeekOp::Eq).unwrap());
    assert!(b.seek_rowid(&mut w, 40, SeekOp::Eq).unwrap());
    b.delete(&mut w).unwrap();
    b.table_insert(&mut w, 40, b"again").unwrap();
    assert!(b.is_valid(&mut c).unwrap());
    assert_eq!(b.rowid(&mut c).unwrap(), 40);
    b.commit().unwrap();
}

fn bookmarks_survive_restructuring<H: BtreeHarness>(h: &mut H) {
    // Small pages and many cursors: splits, merges and freed-page reuse happen under the cursors.
    let mut b = h.create(512, 0, 4);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let other = b.create_tree(TreeKind::Table).unwrap();
    let mut w = b.table_cursor(root).unwrap();
    for r in (0..2000).step_by(2) {
        b.table_insert(&mut w, r, &payload_for(r, 60)).unwrap();
    }
    let mut cursors: Vec<_> = (0..8).map(|_| b.table_cursor(root).unwrap()).collect();
    let marks = [0i64, 250, 500, 998, 1000, 1500, 1998, 1200];
    for (c, &m) in cursors.iter_mut().zip(&marks) {
        assert!(b.seek_rowid(c, m, SeekOp::Eq).unwrap());
    }
    // Heavy restructuring: delete most rows, grow another tree into the freed pages, insert odd rows.
    for r in (0..2000).step_by(2) {
        if r % 10 != 0 && b.seek_rowid(&mut w, r, SeekOp::Eq).unwrap() {
            b.delete(&mut w).unwrap();
        }
    }
    let mut o = b.table_cursor(other).unwrap();
    for r in 0..800 {
        b.table_insert(&mut o, r, &payload_for(r, 90)).unwrap();
    }
    for r in (1..2000).step_by(2) {
        b.table_insert(&mut w, r, &payload_for(r, 200)).unwrap();
    }
    for (c, &m) in cursors.iter_mut().zip(&marks) {
        let survived = m % 10 == 0;
        assert_eq!(b.is_valid(c).unwrap(), survived, "bookmark {m}");
        assert!(b.next(c).unwrap());
        assert_eq!(b.rowid(c).unwrap(), m + 1, "next after bookmark {m}");
        assert!(b.prev(c).unwrap());
        let want = if survived { m } else { m - 1 };
        assert_eq!(
            b.rowid(c).unwrap(),
            want,
            "prev from {} after bookmark {m}",
            m + 1
        );
    }
    b.commit().unwrap();
}

fn int_text_spec(collation: Collation, descending_second: bool) -> KeySpec {
    KeySpec {
        fields: vec![
            KeyField {
                collation,
                descending: false,
            },
            KeyField {
                collation: Collation::Binary,
                descending: descending_second,
            },
        ],
    }
}

fn sample_keys() -> Vec<(Vec<Value>, i64)> {
    let firsts = [
        Value::Null,
        Value::Integer(-3),
        Value::Real(-2.5),
        Value::Integer(2),
        Value::Real(2.0),
        Value::text("B"),
        Value::text("a"),
        Value::text("b"),
        Value::text("b "),
        Value::blob(b"\x00"),
    ];
    let seconds = [
        Value::Null,
        Value::Integer(1),
        Value::text("x"),
        Value::Integer(-1),
    ];
    let mut keys = Vec::new();
    let mut rowid = 100;
    for f in &firsts {
        for s in &seconds {
            keys.push((vec![f.clone(), s.clone()], rowid));
            rowid -= 1;
        }
    }
    keys
}

fn index_order_and_seek<H: BtreeHarness>(h: &mut H) {
    for (collation, desc) in [
        (Collation::Binary, false),
        (Collation::NoCase, true),
        (Collation::RTrim, true),
    ] {
        let spec = int_text_spec(collation, desc);
        let mut b = h.create(512, 0, 8);
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Index).unwrap();
        let mut c = b.index_cursor(root, &spec).unwrap();
        let mut keys = sample_keys();
        for (k, r) in keys.iter().rev() {
            b.index_insert(&mut c, k, *r).unwrap();
        }
        keys.sort_by(|(a, ra), (x, rx)| spec.compare_entries(a, *ra, x, *rx));
        keys.dedup_by(|(a, ra), (x, rx)| spec.compare_entries(a, *ra, x, *rx) == Ordering::Equal);
        let mut seen = Vec::new();
        let mut ok = b.first(&mut c).unwrap();
        let mut key = Vec::new();
        while ok {
            b.index_key(&mut c, &mut key).unwrap();
            seen.push((key.clone(), b.rowid(&mut c).unwrap()));
            ok = b.next(&mut c).unwrap();
        }
        assert_eq!(seen.len(), keys.len(), "{collation:?}");
        for ((k, r), (sk, sr)) in keys.iter().zip(&seen) {
            assert_eq!(r, sr, "{collation:?} order");
            assert_eq!(
                spec.compare_entries(k, *r, sk, *sr),
                Ordering::Equal,
                "{collation:?} key at rowid {r}"
            );
        }
        let probes: Vec<Vec<Value>> = vec![
            vec![Value::Integer(2)],
            vec![Value::text("A")],
            vec![Value::text("b")],
            vec![Value::Null],
            vec![Value::Integer(7)],
            vec![Value::text("b"), Value::Integer(1)],
            vec![Value::Real(2.0), Value::text("x")],
            vec![Value::blob(b"\x00"), Value::Null],
        ];
        for probe in &probes {
            for op in ALL_OPS {
                let below =
                    keys.partition_point(|(k, _)| spec.compare_prefix(k, probe) == Ordering::Less);
                let not_above = keys
                    .partition_point(|(k, _)| spec.compare_prefix(k, probe) != Ordering::Greater);
                let want = match op {
                    SeekOp::Ge => (below < keys.len()).then_some(below),
                    SeekOp::Eq => (below < not_above).then_some(below),
                    SeekOp::Gt => (not_above < keys.len()).then_some(not_above),
                    SeekOp::Le => not_above.checked_sub(1),
                    SeekOp::Lt => below.checked_sub(1),
                };
                let found = b.seek_index(&mut c, probe, op).unwrap();
                assert_eq!(found, want.is_some(), "{collation:?} seek {op:?} {probe:?}");
                if let Some(i) = want {
                    assert_eq!(
                        b.rowid(&mut c).unwrap(),
                        keys[i].1,
                        "{collation:?} seek {op:?} {probe:?}"
                    );
                }
            }
        }
        b.commit().unwrap();
    }
}

fn index_collation_and_duplicates<H: BtreeHarness>(h: &mut H) {
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::NoCase,
            descending: false,
        }],
    };
    let mut b = h.create(1024, 0, 8);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Index).unwrap();
    let mut c = b.index_cursor(root, &spec).unwrap();
    for r in [5, 3, 9] {
        b.index_insert(&mut c, &[Value::text("Key")], r).unwrap();
    }
    let mut rowids = Vec::new();
    let mut ok = b.first(&mut c).unwrap();
    while ok {
        rowids.push(b.rowid(&mut c).unwrap());
        ok = b.next(&mut c).unwrap();
    }
    assert_eq!(rowids, vec![3, 5, 9], "equal keys are ordered by rowid");
    b.index_insert(&mut c, &[Value::text("KEY")], 5).unwrap();
    assert!(
        b.seek_index(&mut c, &[Value::text("key")], SeekOp::Eq)
            .unwrap()
    );
    assert!(b.next(&mut c).unwrap());
    assert_eq!(b.rowid(&mut c).unwrap(), 5);
    let mut key = Vec::new();
    b.index_key(&mut c, &mut key).unwrap();
    assert_eq!(
        key,
        vec![Value::text("KEY")],
        "an equal (key, rowid) entry is replaced"
    );
    let mut all = 0;
    let mut ok = b.first(&mut c).unwrap();
    while ok {
        all += 1;
        ok = b.next(&mut c).unwrap();
    }
    assert_eq!(all, 3);
    b.commit().unwrap();
}

fn index_entry_seek<H: BtreeHarness>(h: &mut H) {
    // A NOCASE field, a descending field and many rowids per key, over several pages:
    // seek_index_entry finds exactly (key, rowid) under the KeySpec, and nothing else.
    let spec = KeySpec {
        fields: vec![
            KeyField {
                collation: Collation::NoCase,
                descending: false,
            },
            KeyField {
                collation: Collation::Binary,
                descending: true,
            },
        ],
    };
    let stored = ["Alpha", "beta", "GAMMA"];
    let probes = ["alpha", "BETA", "gamma"];
    let mut b = h.create(512, 0, 8);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Index).unwrap();
    let mut c = b.index_cursor(root, &spec).unwrap();
    for r in 1..=300 {
        let key = [Value::text(stored[r as usize % 3]), Value::Integer(r % 2)];
        b.index_insert(&mut c, &key, r).unwrap();
    }
    let table = b.create_tree(TreeKind::Table).unwrap();
    let mut key = Vec::new();
    for r in (1..=300).rev() {
        let probe = [Value::text(probes[r as usize % 3]), Value::Integer(r % 2)];
        assert!(
            b.seek_index_entry(&mut c, &probe, r).unwrap(),
            "seek_index_entry finds entry {r}"
        );
        assert_eq!(
            b.rowid(&mut c).unwrap(),
            r,
            "seek_index_entry lands on rowid {r}"
        );
        b.index_key(&mut c, &mut key).unwrap();
        assert_eq!(
            key,
            vec![Value::text(stored[r as usize % 3]), Value::Integer(r % 2)],
            "the stored fields, not the probe's"
        );
    }
    for (probe, r, what) in [
        (
            [Value::text("alpha"), Value::Integer(0)],
            3,
            "other second field",
        ),
        (
            [Value::text("alpha"), Value::Integer(1)],
            301,
            "absent rowid",
        ),
        (
            [Value::text("alpha"), Value::Integer(1)],
            4,
            "rowid of another key",
        ),
        ([Value::text("delta"), Value::Integer(0)], 2, "absent key"),
        (
            [Value::Integer(1), Value::Integer(1)],
            1,
            "other storage class",
        ),
    ] {
        assert!(
            b.seek_index_entry(&mut c, &[Value::text("alpha"), Value::Integer(1)], 3)
                .unwrap()
        );
        assert!(!b.seek_index_entry(&mut c, &probe, r).unwrap(), "{what}");
        assert!(!b.is_valid(&mut c).unwrap(), "{what}: unpositioned");
        assert!(!b.next(&mut c).unwrap(), "{what}: next after a miss");
        assert!(!b.prev(&mut c).unwrap(), "{what}: prev after a miss");
    }
    // Deleting a found entry removes exactly that entry.
    assert!(
        b.seek_index_entry(&mut c, &[Value::text("BETA"), Value::Integer(0)], 100)
            .unwrap()
    );
    b.delete(&mut c).unwrap();
    assert!(
        !b.seek_index_entry(&mut c, &[Value::text("beta"), Value::Integer(0)], 100)
            .unwrap()
    );
    for r in [94, 106] {
        assert!(
            b.seek_index_entry(&mut c, &[Value::text("beta"), Value::Integer(0)], r)
                .unwrap(),
            "neighbor {r}"
        );
    }
    let mut count = 0;
    let mut ok = b.first(&mut c).unwrap();
    while ok {
        count += 1;
        ok = b.next(&mut c).unwrap();
    }
    assert_eq!(count, 299);
    assert_eq!(
        code(b.seek_index_entry(&mut c, &[Value::text("beta")], 100)),
        Some(ResultCode::Misuse),
        "a key with the wrong number of fields"
    );
    let mut t = b.table_cursor(table).unwrap();
    assert_eq!(
        code(b.seek_index_entry(&mut t, &[Value::text("beta"), Value::Integer(0)], 100)),
        Some(ResultCode::Misuse),
        "a table cursor"
    );
    // BINARY and RTRIM fields, and a NaN stored as NULL.
    let spec2 = KeySpec {
        fields: vec![
            KeyField {
                collation: Collation::Binary,
                descending: false,
            },
            KeyField {
                collation: Collation::RTrim,
                descending: true,
            },
        ],
    };
    let root2 = b.create_tree(TreeKind::Index).unwrap();
    let mut d = b.index_cursor(root2, &spec2).unwrap();
    for (k, r) in [("Key", 1), ("key", 2), ("Key", 3)] {
        let key = [Value::text(k), Value::text("pad  ")];
        b.index_insert(&mut d, &key, r).unwrap();
    }
    b.index_insert(&mut d, &[Value::Real(f64::NAN), Value::Null], 4)
        .unwrap();
    for (probe, r, found) in [
        (["Key", "pad"], 3, true),
        (["key", "pad "], 2, true),
        (["key", "pad"], 1, false),
        (["KEY", "pad  "], 1, false),
        (["Key", "Pad"], 1, false),
    ] {
        let key = probe.map(Value::text);
        assert_eq!(
            b.seek_index_entry(&mut d, &key, r).unwrap(),
            found,
            "{probe:?} {r}"
        );
    }
    // index_insert may keep the NaN or store NULL; either way it orders as NULL.
    for k in [Value::Real(f64::NAN), Value::Null] {
        assert!(b.seek_index_entry(&mut d, &[k, Value::Null], 4).unwrap());
        assert_eq!(b.rowid(&mut d).unwrap(), 4);
    }
    b.commit().unwrap();
    // A read transaction finds committed entries; a rolled-back delete leaves the entry.
    let probe = [Value::text("ALPHA"), Value::Integer(1)];
    b.begin_read().unwrap();
    let mut c = b.index_cursor(root, &spec).unwrap();
    assert!(b.seek_index_entry(&mut c, &probe, 9).unwrap());
    b.commit().unwrap();
    b.begin_write().unwrap();
    let mut c = b.index_cursor(root, &spec).unwrap();
    assert!(b.seek_index_entry(&mut c, &probe, 9).unwrap());
    b.delete(&mut c).unwrap();
    assert!(!b.seek_index_entry(&mut c, &probe, 9).unwrap());
    b.rollback().unwrap();
    b.begin_read().unwrap();
    let mut c = b.index_cursor(root, &spec).unwrap();
    assert!(b.seek_index_entry(&mut c, &probe, 9).unwrap());
    assert_eq!(b.rowid(&mut c).unwrap(), 9);
    b.commit().unwrap();
    // Extreme rowids under one key, INTEGER/REAL-equal probes, and a bookmark through a peer
    // delete and rollback_to.
    let spec3 = KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    };
    b.begin_write().unwrap();
    let root3 = b.create_tree(TreeKind::Index).unwrap();
    let mut e = b.index_cursor(root3, &spec3).unwrap();
    let rowids = [i64::MIN, -1, 0, 1, i64::MAX];
    for r in rowids {
        b.index_insert(&mut e, &[Value::Integer(5)], r).unwrap();
    }
    for r in rowids {
        assert!(
            b.seek_index_entry(&mut e, &[Value::Real(5.0)], r).unwrap(),
            "5.0 finds the entry 5 with rowid {r}"
        );
        assert_eq!(b.rowid(&mut e).unwrap(), r);
    }
    assert!(!b.seek_index_entry(&mut e, &[Value::Integer(5)], 2).unwrap());
    assert!(!b.seek_index_entry(&mut e, &[Value::Real(5.5)], 0).unwrap());
    let mut keep = b.index_cursor(root3, &spec3).unwrap();
    assert!(
        b.seek_index_entry(&mut keep, &[Value::Integer(5)], 0)
            .unwrap()
    );
    let sp = b.savepoint().unwrap();
    assert!(b.seek_index_entry(&mut e, &[Value::Integer(5)], 0).unwrap());
    b.delete(&mut e).unwrap();
    assert!(
        !b.is_valid(&mut keep).unwrap(),
        "a peer deleted the bookmarked entry"
    );
    b.rollback_to(sp).unwrap();
    assert!(
        b.is_valid(&mut keep).unwrap(),
        "rollback_to restores the bookmarked entry"
    );
    assert_eq!(b.rowid(&mut keep).unwrap(), 0);
    assert!(b.next(&mut keep).unwrap());
    assert_eq!(b.rowid(&mut keep).unwrap(), 1);
    b.rollback().unwrap();
}

fn transactions_and_savepoints<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(512, 0, 8);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    for r in 1..=50 {
        b.table_insert(&mut c, r, &payload_for(r, 100)).unwrap();
    }
    b.commit().unwrap();

    b.begin_write().unwrap();
    let mut c = b.table_cursor(root).unwrap();
    let mut keep = b.table_cursor(root).unwrap();
    assert!(b.seek_rowid(&mut keep, 20, SeekOp::Eq).unwrap());
    let sp = b.savepoint().unwrap();
    for r in 10..=30 {
        assert!(b.seek_rowid(&mut c, r, SeekOp::Eq).unwrap());
        b.delete(&mut c).unwrap();
    }
    b.table_insert(&mut c, 1000, &payload_for(1000, 5000))
        .unwrap();
    let new_root = b.create_tree(TreeKind::Table).unwrap();
    assert!(!b.is_valid(&mut keep).unwrap());
    b.rollback_to(sp).unwrap();
    assert!(
        b.is_valid(&mut keep).unwrap(),
        "rollback_to restores the bookmarked row"
    );
    assert_eq!(b.rowid(&mut keep).unwrap(), 20);
    assert_eq!(
        scan_rowids(&mut b, root, true),
        (1..=50).collect::<Vec<_>>()
    );
    assert_eq!(
        code(b.table_cursor(new_root)),
        Some(ResultCode::Misuse),
        "trees created after sp are gone"
    );
    b.release(sp).unwrap();
    b.table_insert(&mut c, 51, b"kept").unwrap();
    b.commit().unwrap();

    b.begin_write().unwrap();
    let mut c = b.table_cursor(root).unwrap();
    b.table_insert(&mut c, 52, b"discarded").unwrap();
    b.rollback().unwrap();
    let mut b = h.reopen(b);
    b.begin_read().unwrap();
    assert_eq!(
        scan_rowids(&mut b, root, true),
        (1..=51).collect::<Vec<_>>()
    );
    b.commit().unwrap();

    // Closing with an open write transaction rolls it back.
    b.begin_write().unwrap();
    let mut c = b.table_cursor(root).unwrap();
    b.table_insert(&mut c, 53, b"lost").unwrap();
    let mut b = h.reopen(b);
    b.begin_read().unwrap();
    assert_eq!(b.max_rowid(root).unwrap(), Some(51));
    b.commit().unwrap();
}

/// `begin_read` is a no-op inside a transaction: rows, cursors and savepoints survive it (SR27a F1).
fn begin_read_inside_transactions<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 8);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    b.table_insert(&mut c, 7, b"seven").unwrap();
    let sp = b.savepoint().unwrap();
    b.table_insert(&mut c, 8, b"eight").unwrap();
    assert!(b.seek_rowid(&mut c, 7, SeekOp::Eq).unwrap());
    b.begin_read().unwrap();
    assert_eq!(
        b.txn_state(),
        TxnState::Write,
        "begin_read in Write is a no-op"
    );
    assert_eq!(
        b.max_rowid(root).unwrap(),
        Some(8),
        "begin_read in Write keeps the rows"
    );
    assert_eq!(
        b.rowid(&mut c).unwrap(),
        7,
        "begin_read in Write keeps cursors"
    );
    b.rollback_to(sp).unwrap();
    assert_eq!(
        b.max_rowid(root).unwrap(),
        Some(7),
        "begin_read in Write keeps savepoints"
    );
    b.commit().unwrap();
    b.begin_read().unwrap();
    b.begin_read().unwrap();
    assert_eq!(
        b.txn_state(),
        TxnState::Read,
        "begin_read in Read is a no-op"
    );
    b.commit().unwrap();
    let mut b = h.reopen(b);
    b.begin_read().unwrap();
    assert_eq!(scan_rowids(&mut b, root, true), vec![7]);
    b.commit().unwrap();
}

/// Every operation that changes the database needs a write transaction; in `Read` it is `Misuse`
/// and changes nothing (SR27a F3: only `table_insert`, `create_tree` and `set_meta` were checked).
fn writes_need_a_write_transaction<H: BtreeHarness>(h: &mut H) {
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    };
    let mut b = h.create(1024, 0, 8);
    b.begin_write().unwrap();
    let t = b.create_tree(TreeKind::Table).unwrap();
    let i = b.create_tree(TreeKind::Index).unwrap();
    let mut tc = b.table_cursor(t).unwrap();
    b.table_insert(&mut tc, 1, b"row").unwrap();
    let mut ic = b.index_cursor(i, &spec).unwrap();
    b.index_insert(&mut ic, &[Value::Integer(5)], 1).unwrap();
    b.commit().unwrap();
    b.begin_read().unwrap();
    let mut tc = b.table_cursor(t).unwrap();
    let mut ic = b.index_cursor(i, &spec).unwrap();
    assert_eq!(
        code(b.index_insert(&mut ic, &[Value::Integer(6)], 2)),
        Some(ResultCode::Misuse),
        "index_insert needs a write transaction"
    );
    assert!(b.first(&mut tc).unwrap());
    assert_eq!(
        code(b.delete(&mut tc)),
        Some(ResultCode::Misuse),
        "table delete needs a write transaction"
    );
    assert!(b.first(&mut ic).unwrap());
    assert_eq!(
        code(b.delete(&mut ic)),
        Some(ResultCode::Misuse),
        "index delete needs a write transaction"
    );
    for root in [t, i] {
        assert_eq!(
            code(b.clear_tree(root)),
            Some(ResultCode::Misuse),
            "clear_tree needs a write transaction"
        );
        assert_eq!(
            code(b.drop_tree(root)),
            Some(ResultCode::Misuse),
            "drop_tree needs a write transaction"
        );
    }
    assert_eq!(
        code(b.savepoint()),
        Some(ResultCode::Misuse),
        "savepoint needs a write transaction"
    );
    assert_eq!(
        b.txn_state(),
        TxnState::Read,
        "refused writes leave the read transaction"
    );
    assert_eq!(
        scan_rowids(&mut b, t, true),
        vec![1],
        "refused writes leave the table"
    );
    check_index(
        &mut b,
        i,
        &spec,
        &[(vec![Value::Integer(5)], 1)],
        "refused writes leave the index",
    );
    b.commit().unwrap();
}

/// Every operation on a table cursor that is not alive (ended transaction, dropped tree, another
/// database) is `Misuse` (module docs, "Cursor lifetime and tree identity"). The refused insert
/// uses rowid 7, which no tree of the callers holds, so an insert that lands anyway shows in a scan.
fn table_cursor_is_dead<B: Btree>(b: &mut B, c: &mut B::Cursor, ctx: &str) {
    let mut out = Vec::new();
    for (op, result) in [
        ("first", code(b.first(c))),
        ("last", code(b.last(c))),
        ("next", code(b.next(c))),
        ("prev", code(b.prev(c))),
        ("is_valid", code(b.is_valid(c))),
        ("rowid", code(b.rowid(c))),
        ("payload", code(b.payload(c, &mut out))),
    ] {
        assert_eq!(result, Some(ResultCode::Misuse), "{ctx}: {op}");
    }
    for op in ALL_OPS {
        assert_eq!(
            code(b.seek_rowid(c, 1, op)),
            Some(ResultCode::Misuse),
            "{ctx}: seek_rowid {op:?}"
        );
    }
    if b.txn_state() == TxnState::Write {
        assert_eq!(
            code(b.table_insert(c, 7, b"dead")),
            Some(ResultCode::Misuse),
            "{ctx}: table_insert"
        );
        assert_eq!(code(b.delete(c)), Some(ResultCode::Misuse), "{ctx}: delete");
    }
}

/// [`table_cursor_is_dead`] for index cursors (one-field `spec`).
fn index_cursor_is_dead<B: Btree>(b: &mut B, c: &mut B::Cursor, ctx: &str) {
    let mut key = Vec::new();
    for (op, result) in [
        ("first", code(b.first(c))),
        ("last", code(b.last(c))),
        ("next", code(b.next(c))),
        ("prev", code(b.prev(c))),
        ("is_valid", code(b.is_valid(c))),
        ("rowid", code(b.rowid(c))),
        ("index_key", code(b.index_key(c, &mut key))),
    ] {
        assert_eq!(result, Some(ResultCode::Misuse), "{ctx}: {op}");
    }
    for op in ALL_OPS {
        assert_eq!(
            code(b.seek_index(c, &[Value::Integer(1)], op)),
            Some(ResultCode::Misuse),
            "{ctx}: seek_index {op:?}"
        );
    }
    assert_eq!(
        code(b.seek_index_entry(c, &[Value::Integer(1)], 1)),
        Some(ResultCode::Misuse),
        "{ctx}: seek_index_entry"
    );
    if b.txn_state() == TxnState::Write {
        assert_eq!(
            code(b.index_insert(c, &[Value::Integer(9)], 9)),
            Some(ResultCode::Misuse),
            "{ctx}: index_insert"
        );
        assert_eq!(code(b.delete(c)), Some(ResultCode::Misuse), "{ctx}: delete");
    }
}

/// Dead cursors reject every operation, seeks included (SR27a guard sweep: `seek_rowid` was the one
/// cursor operation whose cursor check no case reached).
fn dead_cursors_reject_every_operation<H: BtreeHarness>(h: &mut H) {
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    };
    let mut b = h.create(1024, 0, 16);
    b.begin_write().unwrap();
    let t = b.create_tree(TreeKind::Table).unwrap();
    let i = b.create_tree(TreeKind::Index).unwrap();
    let mut tc = b.table_cursor(t).unwrap();
    let mut ic = b.index_cursor(i, &spec).unwrap();
    b.table_insert(&mut tc, 1, b"one").unwrap();
    b.index_insert(&mut ic, &[Value::Integer(1)], 1).unwrap();
    b.commit().unwrap();
    let entries = [(vec![Value::Integer(1)], 1)];
    for ended in ["commit", "rollback"] {
        b.begin_write().unwrap();
        table_cursor_is_dead(&mut b, &mut tc, &format!("table cursor after {ended}"));
        index_cursor_is_dead(&mut b, &mut ic, &format!("index cursor after {ended}"));
        assert_eq!(
            scan_rowids(&mut b, t, true),
            vec![1],
            "dead cursors after {ended} leave the table"
        );
        check_index(
            &mut b,
            i,
            &spec,
            &entries,
            &format!("dead cursors after {ended} leave the index"),
        );
        tc = b.table_cursor(t).unwrap();
        ic = b.index_cursor(i, &spec).unwrap();
        assert!(b.first(&mut tc).unwrap() && b.first(&mut ic).unwrap());
        if ended == "commit" {
            b.rollback().unwrap();
        } else {
            b.commit().unwrap();
        }
    }
    // Dropped trees whose root pages may go to new trees of the same kinds.
    b.begin_write().unwrap();
    let mut tc = b.table_cursor(t).unwrap();
    let mut ic = b.index_cursor(i, &spec).unwrap();
    assert!(b.first(&mut tc).unwrap() && b.first(&mut ic).unwrap());
    b.drop_tree(t).unwrap();
    b.drop_tree(i).unwrap();
    let t2 = b.create_tree(TreeKind::Table).unwrap();
    let i2 = b.create_tree(TreeKind::Index).unwrap();
    let mut c = b.table_cursor(t2).unwrap();
    b.table_insert(&mut c, 1, b"new").unwrap();
    let mut c = b.index_cursor(i2, &spec).unwrap();
    b.index_insert(&mut c, &[Value::Integer(1)], 1).unwrap();
    table_cursor_is_dead(
        &mut b,
        &mut tc,
        &format!("cursor of dropped table {t} (new {t2})"),
    );
    index_cursor_is_dead(
        &mut b,
        &mut ic,
        &format!("cursor of dropped index {i} (new {i2})"),
    );
    assert_eq!(
        scan_rowids(&mut b, t2, true),
        vec![1],
        "dead cursors leave the new table"
    );
    check_index(
        &mut b,
        i2,
        &spec,
        &entries,
        "dead cursors leave the new index",
    );
    // Cursors of another database.
    let mut other = h.create(1024, 0, 16);
    other.begin_write().unwrap();
    let ot = other.create_tree(TreeKind::Table).unwrap();
    let oi = other.create_tree(TreeKind::Index).unwrap();
    let mut otc = other.table_cursor(ot).unwrap();
    let mut oic = other.index_cursor(oi, &spec).unwrap();
    other.table_insert(&mut otc, 1, b"o").unwrap();
    other
        .index_insert(&mut oic, &[Value::Integer(1)], 1)
        .unwrap();
    table_cursor_is_dead(&mut b, &mut otc, "table cursor of another database");
    index_cursor_is_dead(&mut b, &mut oic, "index cursor of another database");
    assert_eq!(
        scan_rowids(&mut b, t2, true),
        vec![1],
        "foreign cursors leave the table"
    );
    check_index(
        &mut b,
        i2,
        &spec,
        &entries,
        "foreign cursors leave the index",
    );
    other.rollback().unwrap();
    b.rollback().unwrap();
}

fn drop_and_clear<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(512, 0, 8);
    b.begin_write().unwrap();
    let t = b.create_tree(TreeKind::Table).unwrap();
    let i = b.create_tree(TreeKind::Index).unwrap();
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    };
    let mut tc = b.table_cursor(t).unwrap();
    let mut ic = b.index_cursor(i, &spec).unwrap();
    for r in 0..300 {
        b.table_insert(&mut tc, r, &payload_for(r, 700)).unwrap();
        b.index_insert(&mut ic, &[Value::Integer(r * 7 % 300)], r)
            .unwrap();
    }
    b.clear_tree(t).unwrap();
    assert!(!b.first(&mut tc).unwrap(), "cleared table is empty");
    b.table_insert(&mut tc, 5, b"after clear").unwrap();
    assert_eq!(scan_rowids(&mut b, t, true), vec![5]);
    b.drop_tree(i).unwrap();
    assert_eq!(
        code(b.first(&mut ic)),
        Some(ResultCode::Misuse),
        "cursor on a dropped tree"
    );
    assert_eq!(
        code(b.drop_tree(1)),
        Some(ResultCode::Misuse),
        "sqlite_schema cannot be dropped"
    );
    let t2 = b.create_tree(TreeKind::Table).unwrap();
    let mut c2 = b.table_cursor(t2).unwrap();
    assert!(
        !b.first(&mut c2).unwrap(),
        "a new tree is empty even if it reuses freed pages"
    );
    b.commit().unwrap();
}

fn misuse_errors<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 8);
    assert_eq!(
        code(b.table_cursor(1)),
        Some(ResultCode::Misuse),
        "cursor needs a transaction"
    );
    b.begin_read().unwrap();
    let mut c = b.table_cursor(1).unwrap();
    assert_eq!(
        code(b.table_insert(&mut c, 1, b"x")),
        Some(ResultCode::Misuse),
        "insert needs a write txn"
    );
    assert_eq!(
        code(b.create_tree(TreeKind::Table)),
        Some(ResultCode::Misuse)
    );
    assert_eq!(
        code(b.rowid(&mut c)),
        Some(ResultCode::Misuse),
        "unpositioned cursor"
    );
    b.commit().unwrap();
    b.begin_write().unwrap();
    assert_eq!(
        code(b.begin_write()),
        Some(ResultCode::Misuse),
        "begin_write inside a write transaction"
    );
    assert_eq!(b.txn_state(), TxnState::Write);
    assert_eq!(
        code(b.first(&mut c)),
        Some(ResultCode::Misuse),
        "cursor from an ended transaction"
    );
    let root = b.create_tree(TreeKind::Index).unwrap();
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    };
    let mut ic = b.index_cursor(root, &spec).unwrap();
    let other = KeySpec {
        fields: vec![KeyField {
            collation: Collation::NoCase,
            descending: false,
        }],
    };
    assert_eq!(
        code(b.index_cursor(root, &other)),
        Some(ResultCode::Misuse),
        "KeySpec mismatch"
    );
    assert_eq!(
        code(b.index_insert(&mut ic, &[], 1)),
        Some(ResultCode::Misuse),
        "key arity"
    );
    let mut tc = b.table_cursor(1).unwrap();
    assert_eq!(
        code(b.delete(&mut tc)),
        Some(ResultCode::Misuse),
        "delete needs a valid cursor"
    );
    assert_eq!(code(b.release(SavepointId(999))), Some(ResultCode::Misuse));
    b.rollback().unwrap();
}

fn meta_fields<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 16);
    assert_eq!(
        code(b.meta(Meta::UserVersion)),
        Some(ResultCode::Misuse),
        "meta needs a transaction"
    );
    b.begin_write().unwrap();
    for field in ALL_META {
        assert_eq!(b.meta(field).unwrap(), 0, "{field:?} of a new database");
    }
    b.set_meta(Meta::SchemaFormat, 4).unwrap();
    b.set_meta(Meta::TextEncoding, 1).unwrap();
    b.set_meta(Meta::SchemaCookie, 1).unwrap();
    let sp = b.savepoint().unwrap();
    b.set_meta(Meta::SchemaCookie, 2).unwrap();
    b.set_meta(Meta::UserVersion, 0xdead_beef).unwrap();
    assert_eq!(b.meta(Meta::UserVersion).unwrap(), 0xdead_beef);
    b.rollback_to(sp).unwrap();
    assert_eq!(
        b.meta(Meta::SchemaCookie).unwrap(),
        1,
        "rollback_to restores"
    );
    assert_eq!(
        b.meta(Meta::UserVersion).unwrap(),
        0,
        "rollback_to restores"
    );
    b.release(sp).unwrap();
    b.set_meta(Meta::UserVersion, 7).unwrap();
    b.commit().unwrap();
    b.begin_write().unwrap();
    b.set_meta(Meta::UserVersion, 8).unwrap();
    b.set_meta(Meta::SchemaCookie, 9).unwrap();
    b.rollback().unwrap();
    let mut b = h.reopen(b);
    b.begin_read().unwrap();
    assert_eq!(
        code(b.set_meta(Meta::UserVersion, 9)),
        Some(ResultCode::Misuse),
        "set_meta needs a write transaction"
    );
    let values: Vec<u32> = ALL_META.iter().map(|&f| b.meta(f).unwrap()).collect();
    assert_eq!(values, [1, 4, 1, 7], "committed meta fields survive reopen");
    b.commit().unwrap();
}

fn cursor_lifetime_and_tree_identity<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 16);
    b.begin_write().unwrap();
    let t = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(t).unwrap();
    b.table_insert(&mut c, 1, b"one").unwrap();
    b.commit().unwrap();
    b.begin_read().unwrap();
    assert_eq!(
        code(b.first(&mut c)),
        Some(ResultCode::Misuse),
        "a cursor does not outlive its transaction (commit)"
    );
    let mut r = b.table_cursor(t).unwrap();
    assert!(b.first(&mut r).unwrap());
    b.rollback().unwrap();
    b.begin_write().unwrap();
    assert_eq!(
        code(b.is_valid(&mut r)),
        Some(ResultCode::Misuse),
        "a cursor does not outlive its transaction (rollback)"
    );
    // A tree rolled back out of existence; a new tree may reuse its root page.
    let sp = b.savepoint().unwrap();
    let gone = b.create_tree(TreeKind::Table).unwrap();
    let mut old = b.table_cursor(gone).unwrap();
    b.table_insert(&mut old, 5, b"x").unwrap();
    b.rollback_to(sp).unwrap();
    let fresh = b.create_tree(TreeKind::Table).unwrap();
    assert_eq!(
        code(b.table_insert(&mut old, 6, b"y")),
        Some(ResultCode::Misuse),
        "cursor of a rolled-back tree (old root {gone}, new tree at {fresh})"
    );
    assert_eq!(code(b.first(&mut old)), Some(ResultCode::Misuse));
    // A dropped tree whose root page may be reused.
    let mut f = b.table_cursor(fresh).unwrap();
    b.table_insert(&mut f, 1, b"f").unwrap();
    b.drop_tree(fresh).unwrap();
    let again = b.create_tree(TreeKind::Table).unwrap();
    assert_eq!(
        code(b.first(&mut f)),
        Some(ResultCode::Misuse),
        "cursor of a dropped tree (new tree at {again})"
    );
    let mut g = b.table_cursor(again).unwrap();
    assert!(!b.first(&mut g).unwrap(), "the new tree starts empty");
    // Also reject a cursor of another database with a different transaction/tree history.
    let mut other = h.create(1024, 0, 16);
    other.begin_write().unwrap();
    let ot = other.create_tree(TreeKind::Table).unwrap();
    let mut oc = other.table_cursor(ot).unwrap();
    other.table_insert(&mut oc, 1, b"o").unwrap();
    assert_eq!(
        code(b.table_insert(&mut oc, 2, b"foreign")),
        Some(ResultCode::Misuse),
        "a cursor of another database (its root {ot})"
    );
    assert_eq!(code(b.first(&mut oc)), Some(ResultCode::Misuse));
    other.rollback().unwrap();
    b.release(sp).unwrap();
    b.commit().unwrap();
    // A savepoint handle that expired with its transaction never names a later savepoint, not
    // even after reopening.
    b.begin_write().unwrap();
    let stale = b.savepoint().unwrap();
    b.set_meta(Meta::UserVersion, 7).unwrap();
    let mut b = h.reopen(b);
    b.begin_write().unwrap();
    b.set_meta(Meta::UserVersion, 9).unwrap();
    let _fresh = b.savepoint().unwrap();
    b.set_meta(Meta::UserVersion, 10).unwrap();
    assert_eq!(
        code(b.rollback_to(stale)),
        Some(ResultCode::Misuse),
        "an expired savepoint handle"
    );
    assert_eq!(b.meta(Meta::UserVersion).unwrap(), 10);
    b.rollback().unwrap();
}

fn index_cursor_survives_savepoint_rollback<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 16);
    b.begin_write().unwrap();
    let ix = b.create_tree(TreeKind::Index).unwrap();
    let spec = int_text_spec(Collation::Binary, false);
    let sp = b.savepoint().unwrap();
    // The first cursor ever opened on the index is opened inside the savepoint.
    let mut c = b.index_cursor(ix, &spec).unwrap();
    b.index_insert(&mut c, &[Value::Integer(1), Value::text("a")], 10)
        .unwrap();
    b.rollback_to(sp).unwrap();
    // The rolled-back first use still fixed the index's KeySpec.
    let other = int_text_spec(Collation::Binary, true);
    assert_eq!(
        code(b.index_cursor(ix, &other)),
        Some(ResultCode::Misuse),
        "a different KeySpec after the first use was rolled back"
    );
    assert!(!b.first(&mut c).unwrap(), "rolled back to an empty index");
    b.index_insert(&mut c, &[Value::Integer(2), Value::text("b")], 20)
        .unwrap();
    assert!(b.first(&mut c).unwrap());
    assert_eq!(b.rowid(&mut c).unwrap(), 20);
    b.release(sp).unwrap();
    b.commit().unwrap();
}

fn foreign_cursor_database_identity<H: BtreeHarness>(h: &mut H) {
    let mut a = h.create(1024, 0, 16);
    let mut b = h.create(1024, 0, 16);
    // Both databases have their first transaction and the initial schema tree at root 1.
    // Neither transaction nor tree identity can mask a missing database-identity check.
    a.begin_write().unwrap();
    b.begin_write().unwrap();
    let ar = 1;
    let br = 1;
    let mut ac = a.table_cursor(ar).unwrap();
    let mut bc = b.table_cursor(br).unwrap();
    a.table_insert(&mut ac, 1, b"source").unwrap();
    b.table_insert(&mut bc, 1, b"receiver").unwrap();
    assert_eq!(
        code(b.first(&mut ac)),
        Some(ResultCode::Misuse),
        "foreign cursor reads require database identity even with matching histories"
    );
    assert_eq!(
        code(b.rowid(&mut ac)),
        Some(ResultCode::Misuse),
        "foreign cursor rowid reads require database identity"
    );
    let mut payload = Vec::new();
    assert_eq!(
        code(b.payload(&mut ac, &mut payload)),
        Some(ResultCode::Misuse),
        "foreign cursor payload reads require database identity"
    );
    for rowid in [1, 2] {
        assert_eq!(
            code(b.table_insert(&mut ac, rowid, b"foreign")),
            Some(ResultCode::Misuse),
            "foreign cursor writes require database identity even with matching histories"
        );
    }
    assert_eq!(
        code(b.delete(&mut ac)),
        Some(ResultCode::Misuse),
        "foreign cursor deletion requires database identity even with matching histories"
    );
    for (db, root, expected) in [
        (&mut a, ar, b"source".as_slice()),
        (&mut b, br, b"receiver".as_slice()),
    ] {
        assert_eq!(
            db.txn_state(),
            TxnState::Write,
            "foreign calls leave transactions unchanged"
        );
        assert_eq!(
            scan_rowids(db, root, true),
            [1],
            "foreign cursor writes leave both databases' rows unchanged"
        );
        let mut c = db.table_cursor(root).unwrap();
        assert!(db.first(&mut c).unwrap());
        db.payload(&mut c, &mut payload).unwrap();
        assert_eq!(
            payload, expected,
            "foreign cursor writes leave both databases' payloads unchanged"
        );
        db.rollback().unwrap();
    }
}

fn foreign_index_cursor_database_identity<H: BtreeHarness>(h: &mut H) {
    let mut a = h.create(1024, 0, 16);
    let mut b = h.create(1024, 0, 16);
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::NoCase,
            descending: false,
        }],
    };
    let source = [("a-source", 10), ("shared", 20), ("z-source", 30)]
        .map(|(key, rowid)| (vec![Value::text(key)], rowid));
    let receiver = [("a-target", 10), ("shared", 20), ("z-target", 30)]
        .map(|(key, rowid)| (vec![Value::text(key)], rowid));
    // Matching transaction/tree histories and KeySpecs leave only database identity to check.
    a.begin_write().unwrap();
    b.begin_write().unwrap();
    let ar = a.create_tree(TreeKind::Index).unwrap();
    let mut br = b.create_tree(TreeKind::Index).unwrap();
    // Root numbers are the implementation's choice (SR27a F4): look for an index of `b` at `a`'s
    // root. Without one, `foreign_cursor_database_identity` (root 1) still checks the identity.
    for _ in 0..64 {
        if br == ar {
            break;
        }
        br = b.create_tree(TreeKind::Index).unwrap();
    }
    if br != ar {
        a.rollback().unwrap();
        b.rollback().unwrap();
        return;
    }
    for (db, root, entries) in [(&mut a, ar, &source), (&mut b, br, &receiver)] {
        let mut c = db.index_cursor(root, &spec).unwrap();
        for (key, rowid) in entries {
            db.index_insert(&mut c, key, *rowid).unwrap();
        }
        db.commit().unwrap();
        db.begin_write().unwrap();
    }
    let mut foreign = a.index_cursor(ar, &spec).unwrap();
    let shared = [Value::text("shared")];
    // The bookmark exists in both indexes, so reads/deletes cannot fail as unpositioned.
    assert!(a.seek_index(&mut foreign, &shared, SeekOp::Eq).unwrap());
    for (key, rowid) in [([Value::text("SHARED")], 20), ([Value::text("new")], 40)] {
        // The NOCASE replacement changes stored bytes; the other write adds an entry.
        assert_eq!(
            code(b.index_insert(&mut foreign, &key, rowid)),
            Some(ResultCode::Misuse),
            "foreign index cursor writes require database identity even with matching histories"
        );
    }
    assert_eq!(
        code(b.delete(&mut foreign)),
        Some(ResultCode::Misuse),
        "foreign index cursor deletion requires database identity even with matching histories"
    );
    let mut key = Vec::new();
    for (op, result) in [
        ("rowid", code(b.rowid(&mut foreign))),
        ("index_key", code(b.index_key(&mut foreign, &mut key))),
        ("is_valid", code(b.is_valid(&mut foreign))),
        ("first", code(b.first(&mut foreign))),
        ("last", code(b.last(&mut foreign))),
        ("next", code(b.next(&mut foreign))),
        ("prev", code(b.prev(&mut foreign))),
    ] {
        assert_eq!(
            result,
            Some(ResultCode::Misuse),
            "foreign index cursor {op} requires database identity even with matching histories"
        );
    }
    for op in ALL_OPS {
        assert_eq!(
            code(b.seek_index(&mut foreign, &shared, op)),
            Some(ResultCode::Misuse),
            "foreign index cursor seek {op:?} requires database identity even with matching histories"
        );
    }
    assert_eq!(
        code(b.seek_index_entry(&mut foreign, &shared, 20)),
        Some(ResultCode::Misuse),
        "foreign index cursor entry seek requires database identity even with matching histories"
    );
    for (db, root, entries, name) in [
        (&mut a, ar, &source, "source"),
        (&mut b, br, &receiver, "receiver"),
    ] {
        assert_eq!(
            db.txn_state(),
            TxnState::Write,
            "foreign index cursor calls leave the {name} transaction unchanged"
        );
        check_index(
            db,
            root,
            &spec,
            entries,
            &format!("foreign index cursor calls leave the {name} contents unchanged"),
        );
        db.rollback().unwrap();
    }
}

fn savepoint_handles_are_unique_across_reopen<H: BtreeHarness>(h: &mut H) {
    for release in [false, true] {
        let mut b = h.create(1024, 0, 16);
        b.begin_write().unwrap();
        // This must be the first savepoint, so resetting the counter on reopen collides.
        let stale = b.savepoint().unwrap();
        b.set_meta(Meta::UserVersion, 7).unwrap();
        let mut b = h.reopen(b);
        b.begin_write().unwrap();
        assert_eq!(b.meta(Meta::UserVersion).unwrap(), 0);
        b.set_meta(Meta::UserVersion, 9).unwrap();
        let fresh = b.savepoint().unwrap();
        b.set_meta(Meta::UserVersion, 10).unwrap();
        let op = if release { "release" } else { "rollback_to" };
        let result = if release {
            b.release(stale)
        } else {
            b.rollback_to(stale)
        };
        assert_eq!(
            code(result),
            Some(ResultCode::Misuse),
            "btree {op} rejects a stale first savepoint after reopen"
        );
        assert_eq!(
            b.txn_state(),
            TxnState::Write,
            "stale {op} leaves the transaction open"
        );
        assert_eq!(
            b.meta(Meta::UserVersion).unwrap(),
            10,
            "stale {op} leaves new changes intact"
        );
        assert_eq!(
            code(b.rollback_to(fresh)),
            None,
            "stale {op} leaves the fresh savepoint open"
        );
        assert_eq!(
            b.meta(Meta::UserVersion).unwrap(),
            9,
            "fresh savepoint restores its own snapshot"
        );
        assert_eq!(
            code(b.release(fresh)),
            None,
            "fresh savepoint can still be released"
        );
        b.rollback().unwrap();
    }
}

fn keyspec_survives_full_rollback<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 16);
    b.begin_write().unwrap();
    let ix = b.create_tree(TreeKind::Index).unwrap();
    b.commit().unwrap();
    // The index survives rollback, but its first KeySpec is registered in the later transaction.
    b.begin_write().unwrap();
    let spec = int_text_spec(Collation::Binary, false);
    b.index_cursor(ix, &spec).unwrap();
    b.rollback().unwrap();
    b.begin_read().unwrap();
    let other = int_text_spec(Collation::NoCase, false);
    // Try the different spec first: reopening with the original could hide a lost registration.
    assert_eq!(
        code(b.index_cursor(ix, &other)),
        Some(ResultCode::Misuse),
        "a different KeySpec after the first use was fully rolled back"
    );
    let cursor = b.index_cursor(ix, &spec);
    assert!(
        cursor.is_ok(),
        "the first KeySpec remains accepted after full rollback"
    );
    let mut cursor = cursor.unwrap();
    assert!(
        !b.first(&mut cursor).unwrap(),
        "the committed empty index survives full rollback"
    );
    b.commit().unwrap();
}

fn keyspec_survives_reopen_rollback<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 16);
    b.begin_write().unwrap();
    let ix = b.create_tree(TreeKind::Index).unwrap();
    b.commit().unwrap();
    // First use registers the KeySpec after the index was committed, in a new transaction.
    b.begin_write().unwrap();
    let spec = int_text_spec(Collation::Binary, false);
    let mut c = b.index_cursor(ix, &spec).unwrap();
    b.index_insert(&mut c, &[Value::Integer(1), Value::text("uncommitted")], 10)
        .unwrap();
    // Reopen itself must roll back the pending write without losing the first KeySpec.
    let mut b = h.reopen(b);
    b.begin_read().unwrap();
    let other = int_text_spec(Collation::NoCase, false);
    // Trying the original spec first could register it again and hide a lost registration.
    assert_eq!(
        code(b.index_cursor(ix, &other)),
        Some(ResultCode::Misuse),
        "a different KeySpec after the first use was implicitly rolled back by reopen"
    );
    let cursor = b.index_cursor(ix, &spec);
    assert!(
        cursor.is_ok(),
        "the first KeySpec remains accepted after reopen rollback"
    );
    let mut cursor = cursor.unwrap();
    assert!(
        !b.first(&mut cursor).unwrap(),
        "reopen rolls back the uncommitted entry in the committed index"
    );
    b.commit().unwrap();
}

/// Checks that a forward and a backward scan of `ix` return exactly `want` (sorted by `spec`)
/// and that an equality seek finds every key with its stored bytes.
fn check_index<B: Btree>(
    b: &mut B,
    ix: Pgno,
    spec: &KeySpec,
    want: &[(Vec<Value>, i64)],
    ctx: &str,
) {
    let mut c = b.index_cursor(ix, spec).unwrap();
    let mut got = Vec::new();
    let mut key = Vec::new();
    let mut ok = b.first(&mut c).unwrap();
    while ok {
        b.index_key(&mut c, &mut key).unwrap();
        got.push((key.clone(), b.rowid(&mut c).unwrap()));
        ok = b.next(&mut c).unwrap();
    }
    assert!(got == want, "{ctx}: forward scan");
    let mut back = Vec::new();
    let mut ok = b.last(&mut c).unwrap();
    while ok {
        back.push(b.rowid(&mut c).unwrap());
        ok = b.prev(&mut c).unwrap();
    }
    back.reverse();
    let rowids: Vec<i64> = want.iter().map(|(_, r)| *r).collect();
    assert_eq!(back, rowids, "{ctx}: backward scan");
    for (k, r) in want {
        assert!(b.seek_index(&mut c, k, SeekOp::Eq).unwrap(), "{ctx}: seek");
        // Equal keys (under the collation) are ordered by rowid; walk to this entry.
        while b.rowid(&mut c).unwrap() != *r {
            assert!(
                b.next(&mut c).unwrap(),
                "{ctx}: entry {r} after its seek position"
            );
        }
        b.index_key(&mut c, &mut key).unwrap();
        assert!(&key == k, "{ctx}: stored key bytes of entry {r}");
        assert!(
            b.seek_index_entry(&mut c, k, *r).unwrap(),
            "{ctx}: seek_index_entry {r}"
        );
        assert_eq!(b.rowid(&mut c).unwrap(), *r, "{ctx}: entry seek rowid");
        b.index_key(&mut c, &mut key).unwrap();
        assert!(&key == k, "{ctx}: entry seek key bytes of entry {r}");
    }
}

fn index_overflow_keys<H: BtreeHarness>(h: &mut H) {
    // With 512-byte pages an index cell keeps at most (U-12)*64/255-23 = 102 payload bytes on its
    // page and at least (U-12)*32/255-23 = 39 (fileformat2 §1.6); longer keys use overflow pages.
    let mut b = h.create(512, 0, 4);
    b.begin_write().unwrap();
    let ix = b.create_tree(TreeKind::Index).unwrap();
    let spec = KeySpec {
        fields: vec![
            KeyField {
                collation: Collation::Binary,
                descending: false,
            },
            KeyField {
                collation: Collation::NoCase,
                descending: true,
            },
        ],
    };
    let mut want: Vec<(Vec<Value>, i64)> = Vec::new();
    let sizes = [
        0usize, 1, 30, 37, 38, 39, 40, 41, 90, 95, 98, 99, 100, 101, 102, 103, 104, 110, 200, 480,
        500, 1000, 3000, 9000,
    ];
    let mut c = b.index_cursor(ix, &spec).unwrap();
    for (i, &n) in sizes.iter().enumerate() {
        // A long shared prefix with a distinct tail, as TEXT and as BLOB.
        let text = format!("{}{i:04}", "p".repeat(n));
        let blob: Vec<u8> = (0..n).map(|k| (k % 251) as u8).chain([i as u8]).collect();
        let entries = [
            (
                vec![Value::text(&text), Value::text(&text.to_uppercase())],
                2 * i as i64,
            ),
            (
                vec![Value::blob(&blob), Value::Integer(i as i64)],
                2 * i as i64 + 1,
            ),
        ];
        for (key, rowid) in entries {
            b.index_insert(&mut c, &key, rowid).unwrap();
            want.push((key, rowid));
        }
    }
    want.sort_by(|a, z| spec.compare_entries(&a.0, a.1, &z.0, z.1));
    check_index(&mut b, ix, &spec, &want, "index overflow keys");
    // Delete every third entry inside a savepoint, roll back, then delete them for real.
    let sp = b.savepoint().unwrap();
    for (key, rowid) in want.iter().step_by(3) {
        assert!(b.seek_index(&mut c, key, SeekOp::Eq).unwrap());
        while b.rowid(&mut c).unwrap() != *rowid {
            assert!(b.next(&mut c).unwrap());
        }
        b.delete(&mut c).unwrap();
    }
    b.rollback_to(sp).unwrap();
    check_index(&mut b, ix, &spec, &want, "after rollback_to");
    for (key, rowid) in want.iter().step_by(3) {
        assert!(b.seek_index(&mut c, key, SeekOp::Eq).unwrap());
        while b.rowid(&mut c).unwrap() != *rowid {
            assert!(b.next(&mut c).unwrap());
        }
        b.delete(&mut c).unwrap();
    }
    let kept: Vec<(Vec<Value>, i64)> = want
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 3 != 0)
        .map(|(_, e)| e.clone())
        .collect();
    b.release(sp).unwrap();
    b.commit().unwrap();
    let mut b = h.reopen(b);
    b.begin_read().unwrap();
    check_index(&mut b, ix, &spec, &kept, "after reopen");
    b.commit().unwrap();
}

fn numeric_boundary_keys<H: BtreeHarness>(h: &mut H) {
    let two53 = 9_007_199_254_740_992_i64;
    let keys = [
        Value::Integer(i64::MIN),
        Value::Real(-9_223_372_036_854_775_808.0),
        Value::Real(f64::NEG_INFINITY),
        Value::Integer(-two53 - 1),
        Value::Integer(-two53),
        Value::Real(-two53 as f64),
        Value::Integer(-1),
        Value::Real(-0.0),
        Value::Integer(0),
        Value::Real(0.0),
        Value::Real(0.5),
        Value::Integer(two53),
        Value::Real(two53 as f64),
        Value::Integer(two53 + 1),
        Value::Real((two53 + 2) as f64),
        Value::Integer(i64::MAX - 1),
        Value::Integer(i64::MAX),
        Value::Real(9_223_372_036_854_775_808.0),
        Value::Real(f64::INFINITY),
        Value::Null,
        Value::text("1"),
        Value::blob(b"1"),
    ];
    for descending in [false, true] {
        let spec = KeySpec {
            fields: vec![KeyField {
                collation: Collation::Binary,
                descending,
            }],
        };
        let mut b = h.create(512, 0, 4);
        b.begin_write().unwrap();
        let ix = b.create_tree(TreeKind::Index).unwrap();
        let mut c = b.index_cursor(ix, &spec).unwrap();
        let mut want = Vec::new();
        // Insert in a scrambled order.
        for i in (0..keys.len()).map(|i| (i * 7) % keys.len()) {
            b.index_insert(&mut c, std::slice::from_ref(&keys[i]), i as i64)
                .unwrap();
            want.push((vec![keys[i].clone()], i as i64));
        }
        want.sort_by(|a, z| spec.compare_entries(&a.0, a.1, &z.0, z.1));
        check_index(&mut b, ix, &spec, &want, "numeric boundary keys");
        // INTEGER and REAL probes meet the equal key of the other class.
        assert!(
            b.seek_index(&mut c, &[Value::Real(two53 as f64)], SeekOp::Eq)
                .unwrap()
        );
        let first = b.rowid(&mut c).unwrap();
        assert_eq!(
            first, 11,
            "2^53 as INTEGER (rowid 11) and REAL (rowid 12) are equal keys"
        );
        assert!(
            b.seek_index(&mut c, &[Value::Integer(two53 + 1)], SeekOp::Eq)
                .unwrap()
        );
        assert_eq!(
            b.rowid(&mut c).unwrap(),
            13,
            "2^53+1 differs from the REAL 2^53"
        );
        let gt = b
            .seek_index(&mut c, &[Value::Integer(i64::MAX)], SeekOp::Gt)
            .unwrap();
        if descending {
            assert!(gt);
            assert_eq!(
                b.rowid(&mut c).unwrap(),
                15,
                "descending: after i64::MAX comes i64::MAX-1"
            );
        } else {
            assert!(gt);
            assert_eq!(
                b.rowid(&mut c).unwrap(),
                17,
                "2^63 as REAL is above i64::MAX"
            );
        }
        b.commit().unwrap();
    }
}

fn nocase_nul_keys<H: BtreeHarness>(h: &mut H) {
    // NOCASE stops comparing at a NUL shared by both values; then the shorter value is smaller
    // (sqlite3StrNICmp, checked against O2).
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::NoCase,
            descending: false,
        }],
    };
    let mut b = h.create(1024, 0, 16);
    b.begin_write().unwrap();
    let ix = b.create_tree(TreeKind::Index).unwrap();
    let mut c = b.index_cursor(ix, &spec).unwrap();
    let texts: [&[u8]; 5] = [b"a\0zz", b"A\0b", b"a\0a", b"a", b"aB"];
    for (i, t) in texts.iter().enumerate() {
        b.index_insert(
            &mut c,
            &[Value::Text(mica_types::Bytes::from(*t))],
            i as i64,
        )
        .unwrap();
    }
    let order: Vec<i64> = {
        let mut out = Vec::new();
        let mut ok = b.first(&mut c).unwrap();
        while ok {
            out.push(b.rowid(&mut c).unwrap());
            ok = b.next(&mut c).unwrap();
        }
        out
    };
    // "a" < "a\0b" = "a\0a" (equal: ordered by rowid) < "a\0zz" < "aB".
    assert_eq!(order, [3, 1, 2, 0, 4], "NOCASE order with embedded NUL");
    let probe = Value::Text(mica_types::Bytes::from(&b"A\0x"[..]));
    assert!(b.seek_index(&mut c, &[probe], SeekOp::Eq).unwrap());
    assert_eq!(
        b.rowid(&mut c).unwrap(),
        1,
        "equal under NOCASE: first by rowid"
    );
    b.commit().unwrap();
}

// ---------------------------------------------------------------------------------------------
// Randomized differential run against the model.

#[derive(Clone)]
struct TreeInfo {
    real: Pgno,
    model: Pgno,
    kind: TreeKind,
    spec: KeySpec,
}

struct CursorPair<C> {
    real: C,
    model: ModelCursor,
    tree: usize,
    kind: TreeKind,
}

struct Frame {
    real: SavepointId,
    model: SavepointId,
    trees: Vec<Option<TreeInfo>>,
}

/// TEXT is a byte string: keys that are not valid UTF-8 keep their bytes, order and identity under
/// every collation (SR27a F2: a lossy UTF-8 decoding merged `x'ff'` with U+FFFD and lost an entry;
/// O2 keeps both, as `CAST(x'ff' AS TEXT)` and `char(65533)` in an index show).
fn non_utf8_text_keys<H: BtreeHarness>(h: &mut H) {
    let raw = |b: &[u8]| Value::Text(mica_types::Bytes::copy_from(b));
    let keys = [
        raw(b"\xff"),
        raw("\u{fffd}".as_bytes()),
        raw(b"\xfe"),
        raw(b"\xc3"),
        raw(b"a\xff "),
        raw(b"A\xff"),
        raw(b"\xed\xa0\x80"),
    ];
    for collation in [Collation::Binary, Collation::NoCase, Collation::RTrim] {
        let spec = KeySpec {
            fields: vec![KeyField {
                collation,
                descending: false,
            }],
        };
        let mut b = h.create(1024, 0, 8);
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Index).unwrap();
        let mut c = b.index_cursor(root, &spec).unwrap();
        let mut want: Vec<(Vec<Value>, i64)> = Vec::new();
        for (n, key) in keys.iter().enumerate() {
            // Rowid 1 for every key: only the key bytes keep the entries apart.
            for rowid in [1, 2 + n as i64] {
                b.index_insert(&mut c, std::slice::from_ref(key), rowid)
                    .unwrap();
                want.push((vec![key.clone()], rowid));
            }
        }
        want.sort_by(|(a, ra), (b, rb)| spec.compare_entries(a, *ra, b, *rb));
        want.dedup_by(|(a, ra), (b, rb)| spec.compare_entries(a, *ra, b, *rb) == Ordering::Equal);
        let ctx = format!("non-UTF-8 TEXT keys under {collation:?}");
        check_index(&mut b, root, &spec, &want, &ctx);
        b.commit().unwrap();
        let mut b = h.reopen(b);
        b.begin_read().unwrap();
        check_index(&mut b, root, &spec, &want, &format!("{ctx} after reopen"));
        b.commit().unwrap();
    }
}

fn foreign_table_seek_database_identity<H: BtreeHarness>(h: &mut H) {
    let mut a = h.create(1024, 0, 16);
    let mut b = h.create(1024, 0, 16);
    // The first transaction and schema tree at root 1 have matching histories, so neither
    // transaction nor tree identity can mask a missing database-identity check.
    a.begin_write().unwrap();
    b.begin_write().unwrap();
    let mut source = a.table_cursor(1).unwrap();
    let mut receiver = b.table_cursor(1).unwrap();
    for rowid in [10, 20, 30] {
        a.table_insert(&mut source, rowid, b"source").unwrap();
        b.table_insert(&mut receiver, rowid, b"receiver").unwrap();
    }
    for op in ALL_OPS {
        assert_eq!(
            code(b.seek_rowid(&mut source, 20, op)),
            Some(ResultCode::Misuse),
            "foreign table cursor seek {op:?} requires database identity even with matching histories"
        );
    }
    a.rollback().unwrap();
    b.rollback().unwrap();
}

fn begin_write_error_preserves_transaction<H: BtreeHarness>(h: &mut H, rollback_snapshots: bool) {
    let mut b = h.create(1024, 0, 8);
    b.begin_write().unwrap();
    let mut c = b.table_cursor(1).unwrap();
    // ALL_META order; keep text encoding UTF-8 while distinguishing the other snapshots.
    let outer_meta = [17, 2, 1, 7];
    let inner_meta = [18, 3, 1, 8];
    let pending_meta = [19, 4, 1, 9];
    b.table_insert(&mut c, 7, b"seven").unwrap();
    for (field, value) in ALL_META.into_iter().zip(outer_meta) {
        b.set_meta(field, value).unwrap();
    }
    let outer = b.savepoint().unwrap();
    b.table_insert(&mut c, 7, b"seven-middle").unwrap();
    b.table_insert(&mut c, 8, b"eight").unwrap();
    for (field, value) in ALL_META.into_iter().zip(inner_meta) {
        b.set_meta(field, value).unwrap();
    }
    let inner = b.savepoint().unwrap();
    b.table_insert(&mut c, 7, b"seven-pending").unwrap();
    b.table_insert(&mut c, 9, b"nine").unwrap();
    for (field, value) in ALL_META.into_iter().zip(pending_meta) {
        b.set_meta(field, value).unwrap();
    }
    assert!(b.seek_rowid(&mut c, 7, SeekOp::Eq).unwrap());

    assert_eq!(
        code(b.begin_write()),
        Some(ResultCode::Misuse),
        "begin_write error reports Misuse inside a write transaction"
    );
    let mut payload = Vec::new();
    if !rollback_snapshots {
        // Observe the pending payload before any other read can refresh cached state.
        b.payload(&mut c, &mut payload).unwrap();
        assert_eq!(
            payload, b"seven-pending",
            "begin_write error preserves the payload immediately after rejection"
        );
    }
    assert_eq!(
        b.txn_state(),
        TxnState::Write,
        "begin_write error preserves Write state"
    );
    assert_eq!(
        scan_rowids(&mut b, 1, true),
        [7, 8, 9],
        "begin_write error preserves pending rows"
    );
    for (field, value) in ALL_META.into_iter().zip(pending_meta) {
        assert_eq!(
            b.meta(field),
            Ok(value),
            "begin_write error preserves pending meta {field:?}"
        );
    }
    assert_eq!(
        b.rowid(&mut c),
        Ok(7),
        "begin_write error preserves the cursor bookmark"
    );
    assert_eq!(
        b.payload(&mut c, &mut payload),
        Ok(()),
        "begin_write error keeps the cursor readable"
    );
    assert_eq!(
        payload, b"seven-pending",
        "begin_write error preserves the payload"
    );

    if rollback_snapshots {
        for (sp, rows, meta, saved_payload, name) in [
            (
                inner,
                &[7, 8][..],
                inner_meta,
                &b"seven-middle"[..],
                "inner",
            ),
            (outer, &[7][..], outer_meta, &b"seven"[..], "outer"),
        ] {
            assert_eq!(
                b.rollback_to(sp),
                Ok(()),
                "begin_write error preserves the {name} savepoint"
            );
            assert_eq!(
                scan_rowids(&mut b, 1, true),
                rows,
                "begin_write error preserves the {name} savepoint rows"
            );
            for (field, value) in ALL_META.into_iter().zip(meta) {
                assert_eq!(
                    b.meta(field),
                    Ok(value),
                    "begin_write error preserves the {name} savepoint meta {field:?}"
                );
            }
            assert_eq!(
                b.rowid(&mut c),
                Ok(7),
                "begin_write error keeps the cursor usable after rollback_to {name}"
            );
            b.payload(&mut c, &mut payload).unwrap();
            assert_eq!(
                payload, saved_payload,
                "begin_write error preserves the {name} savepoint payload"
            );
            assert_eq!(
                b.release(sp),
                Ok(()),
                "begin_write error keeps the {name} savepoint releasable"
            );
        }
    }
    // The second path commits the pending state without any intervening rollback_to.
    let (rows, meta, saved_payload) = if rollback_snapshots {
        (&[7][..], outer_meta, &b"seven"[..])
    } else {
        (&[7, 8, 9][..], pending_meta, &b"seven-pending"[..])
    };
    b.commit().unwrap();
    let mut b = h.reopen(b);
    b.begin_read().unwrap();
    assert_eq!(
        scan_rowids(&mut b, 1, true),
        rows,
        "begin_write error preserves rows through commit and reopen"
    );
    for (field, value) in ALL_META.into_iter().zip(meta) {
        assert_eq!(
            b.meta(field),
            Ok(value),
            "begin_write error preserves meta through commit and reopen: {field:?}"
        );
    }
    let mut c = b.table_cursor(1).unwrap();
    assert!(b.first(&mut c).unwrap());
    b.payload(&mut c, &mut payload).unwrap();
    assert_eq!(
        payload, saved_payload,
        "begin_write error preserves payload through commit and reopen"
    );
    b.commit().unwrap();
}

fn unpositioned_table_payload<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 8);
    b.begin_write().unwrap();
    let mut c = b.table_cursor(1).unwrap();
    let mut payload = Vec::new();
    assert_eq!(
        b.is_valid(&mut c),
        Ok(false),
        "unpositioned table payload: fresh cursor is live and unpositioned"
    );
    assert_eq!(
        code(b.payload(&mut c, &mut payload)),
        Some(ResultCode::Misuse),
        "unpositioned table payload: fresh cursor requires Misuse"
    );
    b.table_insert(&mut c, 1, b"row").unwrap();
    assert!(
        !b.next(&mut c).unwrap(),
        "unpositioned table payload: next reaches EOF"
    );
    assert_eq!(
        b.is_valid(&mut c),
        Ok(false),
        "unpositioned table payload: EOF cursor is live and unpositioned"
    );
    assert_eq!(
        code(b.payload(&mut c, &mut payload)),
        Some(ResultCode::Misuse),
        "unpositioned table payload: EOF cursor requires Misuse"
    );
    assert!(b.first(&mut c).unwrap());
    b.delete(&mut c).unwrap();
    assert_eq!(
        code(b.payload(&mut c, &mut payload)),
        Some(ResultCode::Misuse),
        "unpositioned table payload: immediate read after delete requires Misuse"
    );
    assert_eq!(
        b.is_valid(&mut c),
        Ok(false),
        "unpositioned table payload: deleted entry cursor is live and unpositioned"
    );
    assert_eq!(
        code(b.payload(&mut c, &mut payload)),
        Some(ResultCode::Misuse),
        "unpositioned table payload: deleted entry cursor requires Misuse"
    );
    b.rollback().unwrap();
}

fn unpositioned_index_key<H: BtreeHarness>(h: &mut H) {
    let mut b = h.create(1024, 0, 8);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Index).unwrap();
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    };
    let mut c = b.index_cursor(root, &spec).unwrap();
    let mut key = Vec::new();
    assert_eq!(
        b.is_valid(&mut c),
        Ok(false),
        "unpositioned index key: fresh cursor is live and unpositioned"
    );
    assert_eq!(
        code(b.index_key(&mut c, &mut key)),
        Some(ResultCode::Misuse),
        "unpositioned index key: fresh cursor requires Misuse"
    );
    b.index_insert(&mut c, &[Value::Integer(1)], 1).unwrap();
    assert!(
        !b.next(&mut c).unwrap(),
        "unpositioned index key: next reaches EOF"
    );
    assert_eq!(
        b.is_valid(&mut c),
        Ok(false),
        "unpositioned index key: EOF cursor is live and unpositioned"
    );
    assert_eq!(
        code(b.index_key(&mut c, &mut key)),
        Some(ResultCode::Misuse),
        "unpositioned index key: EOF cursor requires Misuse"
    );
    assert!(b.first(&mut c).unwrap());
    b.delete(&mut c).unwrap();
    assert_eq!(
        code(b.index_key(&mut c, &mut key)),
        Some(ResultCode::Misuse),
        "unpositioned index key: immediate read after delete requires Misuse"
    );
    assert_eq!(
        b.is_valid(&mut c),
        Ok(false),
        "unpositioned index key: deleted entry cursor is live and unpositioned"
    );
    assert_eq!(
        code(b.index_key(&mut c, &mut key)),
        Some(ResultCode::Misuse),
        "unpositioned index key: deleted entry cursor requires Misuse"
    );
    b.rollback().unwrap();
}

fn unpositioned_cursor_reads<H: BtreeHarness>(h: &mut H) {
    // Each accessor is the first read in its own fixture: another read (including is_valid)
    // must not get a chance to repair a stale cursor cache before the assertion.
    for kind in [TreeKind::Table, TreeKind::Index] {
        for accessor in ["rowid", "fields"] {
            for position in ["fresh", "EOF", "own delete", "peer delete"] {
                let mut b = h.create(1024, 0, 8);
                b.begin_write().unwrap();
                let root = b.create_tree(kind).unwrap();
                let spec = KeySpec {
                    fields: vec![KeyField {
                        collation: Collation::Binary,
                        descending: false,
                    }],
                };
                let mut c = match kind {
                    TreeKind::Table => b.table_cursor(root).unwrap(),
                    TreeKind::Index => b.index_cursor(root, &spec).unwrap(),
                };
                let mut payload = Vec::new();
                let mut key = Vec::new();
                if position != "fresh" {
                    match kind {
                        TreeKind::Table => {
                            b.table_insert(&mut c, 5, b"five").unwrap();
                            b.payload(&mut c, &mut payload).unwrap();
                        }
                        TreeKind::Index => {
                            b.index_insert(&mut c, &[Value::Integer(5)], 5).unwrap();
                            b.index_key(&mut c, &mut key).unwrap();
                        }
                    }
                    assert_eq!(b.rowid(&mut c), Ok(5));
                    match position {
                        "EOF" => assert!(!b.next(&mut c).unwrap()),
                        "own delete" => b.delete(&mut c).unwrap(),
                        _ => {
                            let mut peer = match kind {
                                TreeKind::Table => b.table_cursor(root).unwrap(),
                                TreeKind::Index => b.index_cursor(root, &spec).unwrap(),
                            };
                            assert!(b.first(&mut peer).unwrap());
                            b.delete(&mut peer).unwrap();
                        }
                    }
                }
                let result = if accessor == "rowid" {
                    code(b.rowid(&mut c))
                } else if kind == TreeKind::Table {
                    code(b.payload(&mut c, &mut payload))
                } else {
                    code(b.index_key(&mut c, &mut key))
                };
                assert_eq!(
                    result,
                    Some(ResultCode::Misuse),
                    "unpositioned {kind:?} {accessor} after {position} requires Misuse"
                );
                assert_eq!(b.is_valid(&mut c), Ok(false));
                b.rollback().unwrap();
            }
        }
    }
}

fn savepoint_descendants_are_invalidated<H: BtreeHarness>(h: &mut H) {
    for outer_op in ["release", "rollback_to"] {
        for (descendant, name) in [(1, "middle"), (2, "inner")] {
            for stale_op in ["release", "rollback_to"] {
                let mut b = h.create(1024, 0, 8);
                b.begin_write().unwrap();
                let mut c = b.table_cursor(1).unwrap();
                let payloads = [&b"outer"[..], b"middle", b"inner", b"pending"];
                let mut savepoints = Vec::new();
                for (stage, payload) in payloads.into_iter().enumerate() {
                    b.table_insert(&mut c, 7, payload).unwrap();
                    if stage > 0 {
                        b.table_insert(&mut c, 7 + stage as i64, b"added").unwrap();
                    }
                    let meta = [17 + stage as u32, 1 + stage as u32, 1, 7 + stage as u32];
                    for (field, value) in ALL_META.into_iter().zip(meta) {
                        b.set_meta(field, value).unwrap();
                    }
                    if stage < 3 {
                        savepoints.push(b.savepoint().unwrap());
                    }
                }
                assert!(b.seek_rowid(&mut c, 7, SeekOp::Eq).unwrap());
                let stage = if outer_op == "release" { 3 } else { 0 };
                let ctx = format!("{outer_op} outer invalidates {name}: {stale_op}");
                let check = |b: &mut H::B, c: &mut <H::B as Btree>::Cursor, state| {
                    assert_eq!(b.txn_state(), state, "{ctx}: transaction state");
                    assert_eq!(
                        scan_rowids(b, 1, true),
                        (7..=7 + stage as i64).collect::<Vec<_>>(),
                        "{ctx}: surviving rows"
                    );
                    assert_eq!(b.rowid(c), Ok(7), "{ctx}: cursor bookmark");
                    let mut payload = Vec::new();
                    b.payload(c, &mut payload).unwrap();
                    assert_eq!(payload, payloads[stage], "{ctx}: surviving payload");
                    let meta = [17 + stage as u32, 1 + stage as u32, 1, 7 + stage as u32];
                    for (field, value) in ALL_META.into_iter().zip(meta) {
                        assert_eq!(b.meta(field), Ok(value), "{ctx}: surviving meta {field:?}");
                    }
                };
                if outer_op == "release" {
                    b.release(savepoints[0]).unwrap();
                } else {
                    b.rollback_to(savepoints[0]).unwrap();
                }
                check(&mut b, &mut c, TxnState::Write);
                let result = if stale_op == "release" {
                    b.release(savepoints[descendant])
                } else {
                    b.rollback_to(savepoints[descendant])
                };
                assert_eq!(
                    code(result),
                    Some(ResultCode::Misuse),
                    "{ctx} requires Misuse"
                );
                check(&mut b, &mut c, TxnState::Write);
                if outer_op == "release" {
                    let result = if stale_op == "release" {
                        b.release(savepoints[0])
                    } else {
                        b.rollback_to(savepoints[0])
                    };
                    assert_eq!(
                        code(result),
                        Some(ResultCode::Misuse),
                        "{ctx}: target released"
                    );
                } else {
                    // The target remains usable, even after the descendant calls were rejected.
                    b.table_insert(&mut c, 99, b"discarded").unwrap();
                    b.table_insert(&mut c, 7, b"overwritten again").unwrap();
                    b.set_meta(Meta::SchemaCookie, 999).unwrap();
                    b.rollback_to(savepoints[0]).unwrap();
                    b.release(savepoints[0]).unwrap();
                }
                check(&mut b, &mut c, TxnState::Write);
                b.commit().unwrap();
                let mut b = h.reopen(b);
                b.begin_read().unwrap();
                let mut c = b.table_cursor(1).unwrap();
                assert!(b.seek_rowid(&mut c, 7, SeekOp::Eq).unwrap());
                check(&mut b, &mut c, TxnState::Read);
                b.commit().unwrap();
            }
        }
    }
}

fn random_value(rng: &mut SplitMix64) -> Value {
    match rng.below(11) {
        0 => Value::Null,
        1 | 2 => Value::Integer(rng.below(9) as i64 - 4),
        3 => Value::Real((rng.below(17) as f64 - 8.0) / 2.0),
        4..=6 => Value::text(["a", "A", "b", "B", "ab", "b ", "", "z"][rng.index(8)]),
        7 | 8 => Value::blob([&b""[..], b"\x00", b"a", b"\xff"][rng.index(4)]),
        // Overflow-sized keys: long shared prefixes with a short varying tail.
        9 => Value::text(&format!(
            "{}{}",
            "q".repeat([90, 101, 102, 103, 400, 1500][rng.index(6)]),
            ["a", "A", "b"][rng.index(3)]
        )),
        _ => Value::blob(
            &[
                [0x11u8; 1].repeat([97, 104, 700][rng.index(3)]),
                vec![rng.index(3) as u8],
            ]
            .concat(),
        ),
    }
}

fn random_spec(rng: &mut SplitMix64) -> KeySpec {
    let n = 1 + rng.index(3);
    KeySpec {
        fields: (0..n)
            .map(|_| KeyField {
                collation: [Collation::Binary, Collation::NoCase, Collation::RTrim][rng.index(3)],
                descending: rng.chance(30),
            })
            .collect(),
    }
}

fn random_rowid(rng: &mut SplitMix64) -> i64 {
    match rng.below(20) {
        0 => i64::MIN,
        1 => i64::MAX,
        _ => rng.below(120) as i64 - 60,
    }
}

fn random_len(rng: &mut SplitMix64, page_size: usize) -> usize {
    match rng.below(10) {
        0 => rng.index(3 * page_size + 1),
        1 => rng.index(page_size),
        _ => rng.index(64),
    }
}

/// Randomized differential run against [`ModelBtree`]; roots are tracked through a mapping and
/// every observation (return values, rowids, payloads, keys, validity, errors) must agree.
pub fn differential<H: BtreeHarness>(h: &mut H, seed: u64) {
    let mut rng = SplitMix64::new(seed ^ 0x5eed_b7ee);
    let page_size = [512, 1024, 4096][rng.index(3)];
    let reserved = if rng.chance(20) { 8 } else { 0 };
    let mut real = h.create(page_size, reserved, [4, 16][rng.index(2)]);
    let mut model = ModelBtree::new();
    let schema = TreeInfo {
        real: 1,
        model: 1,
        kind: TreeKind::Table,
        spec: KeySpec::default(),
    };
    let mut trees: Vec<Option<TreeInfo>> = vec![Some(schema)];
    let mut committed_trees = trees.clone();
    let mut frames: Vec<Frame> = Vec::new();
    let mut cursors: Vec<CursorPair<<H::B as Btree>::Cursor>> = Vec::new();
    let (mut real_buf, mut model_buf) = (Vec::new(), Vec::new());
    let (mut real_key, mut model_key) = (Vec::new(), Vec::new());

    for step in 0..DIFFERENTIAL_STEPS {
        let ctx = format!("btree differential seed {seed} step {step}");
        let state = real.txn_state();
        assert_eq!(state, model.txn_state(), "{ctx}: txn_state");
        if state == TxnState::None {
            match rng.below(10) {
                0..=2 => {
                    real.begin_read().unwrap();
                    model.begin_read().unwrap();
                }
                3..=8 => {
                    real.begin_write().unwrap();
                    model.begin_write().unwrap();
                }
                _ => {
                    real = h.reopen(real);
                    model = model.reopen();
                    trees = committed_trees.clone();
                }
            }
            continue;
        }
        if step % 5 == 0 {
            // A redundant begin_read is a no-op (no random draw: the seeds keep their histories).
            real.begin_read().unwrap();
            model.begin_read().unwrap();
            assert_eq!(
                real.txn_state(),
                state,
                "{ctx}: begin_read inside a transaction"
            );
        }
        let writable = state == TxnState::Write;
        let live: Vec<usize> = (0..trees.len()).filter(|&i| trees[i].is_some()).collect();
        let roll = rng.below(100);
        if roll < 4 {
            // End the transaction.
            if rng.chance(70) {
                real.commit().unwrap();
                model.commit().unwrap();
                if writable {
                    committed_trees = trees.clone();
                }
            } else {
                real.rollback().unwrap();
                model.rollback().unwrap();
                trees = committed_trees.clone();
            }
            frames.clear();
            cursors.clear();
        } else if roll < 5 {
            real = h.reopen(real);
            model = model.reopen();
            trees = committed_trees.clone();
            frames.clear();
            cursors.clear();
        } else if roll >= 97 {
            // Header meta fields.
            let field = ALL_META[rng.index(ALL_META.len())];
            if writable && rng.chance(50) {
                let v = [0u32, 1, 7, u32::MAX][rng.index(4)].wrapping_add(rng.below(3) as u32);
                assert_eq!(
                    code(real.set_meta(field, v)),
                    code(model.set_meta(field, v)),
                    "{ctx}: set_meta"
                );
            }
            assert_eq!(
                code_or(&real.meta(field)),
                code_or(&model.meta(field)),
                "{ctx}: meta {field:?}"
            );
        } else if roll < 12 || cursors.is_empty() {
            // Open a cursor on a live tree.
            let t = live[rng.index(live.len())];
            let info = trees[t].clone().unwrap();
            let pair = match info.kind {
                TreeKind::Table => (real.table_cursor(info.real), model.table_cursor(info.model)),
                TreeKind::Index => (
                    real.index_cursor(info.real, &info.spec),
                    model.index_cursor(info.model, &info.spec),
                ),
            };
            match pair {
                (Ok(rc), Ok(mc)) => cursors.push(CursorPair {
                    real: rc,
                    model: mc,
                    tree: t,
                    kind: info.kind,
                }),
                (a, b) => assert_eq!(code(a), code(b), "{ctx}: open cursor"),
            }
        } else if writable && roll < 15 {
            let kind = if rng.chance(50) {
                TreeKind::Table
            } else {
                TreeKind::Index
            };
            let r = real.create_tree(kind).unwrap();
            let m = model.create_tree(kind).unwrap();
            let spec = if kind == TreeKind::Index {
                random_spec(&mut rng)
            } else {
                KeySpec::default()
            };
            trees.push(Some(TreeInfo {
                real: r,
                model: m,
                kind,
                spec,
            }));
        } else if writable && roll < 16 && live.len() > 1 {
            let t = live[1 + rng.index(live.len() - 1)];
            let info = trees[t].clone().unwrap();
            if rng.chance(50) {
                assert_eq!(
                    code(real.clear_tree(info.real)),
                    code(model.clear_tree(info.model)),
                    "{ctx}: clear"
                );
            } else {
                assert_eq!(
                    code(real.drop_tree(info.real)),
                    code(model.drop_tree(info.model)),
                    "{ctx}: drop"
                );
                trees[t] = None;
            }
        } else if writable && roll < 19 {
            let r = real.savepoint().unwrap();
            let m = model.savepoint().unwrap();
            frames.push(Frame {
                real: r,
                model: m,
                trees: trees.clone(),
            });
        } else if writable && roll < 21 && !frames.is_empty() {
            let i = rng.index(frames.len());
            if rng.chance(50) {
                real.release(frames[i].real).unwrap();
                model.release(frames[i].model).unwrap();
                frames.truncate(i);
            } else {
                real.rollback_to(frames[i].real).unwrap();
                model.rollback_to(frames[i].model).unwrap();
                frames.truncate(i + 1);
                trees = frames[i].trees.clone();
            }
        } else {
            // Cursor operation.
            let ci = rng.index(cursors.len());
            let tree = trees.get(cursors[ci].tree).cloned().flatten();
            let kind = cursors[ci].kind;
            let spec = tree.as_ref().map(|t| t.spec.clone()).unwrap_or_default();
            let pair = &mut cursors[ci];
            let op = rng.below(100);
            let (a, b): (mica_types::Result<bool>, mica_types::Result<bool>) = if op < 8 {
                (real.first(&mut pair.real), model.first(&mut pair.model))
            } else if op < 14 {
                (real.last(&mut pair.real), model.last(&mut pair.model))
            } else if op < 30 {
                (real.next(&mut pair.real), model.next(&mut pair.model))
            } else if op < 42 {
                (real.prev(&mut pair.real), model.prev(&mut pair.model))
            } else if op < 55 {
                let seek = ALL_OPS[rng.index(5)];
                if kind == TreeKind::Table {
                    let r = random_rowid(&mut rng);
                    (
                        real.seek_rowid(&mut pair.real, r, seek),
                        model.seek_rowid(&mut pair.model, r, seek),
                    )
                } else if rng.chance(30) {
                    // An entry seek, half the time for the entry the model cursor is on or
                    // for its key with the next rowid.
                    let mut key: Vec<Value> = (0..spec.fields.len())
                        .map(|_| random_value(&mut rng))
                        .collect();
                    let mut r = random_rowid(&mut rng);
                    if rng.chance(50) && model.is_valid(&mut pair.model).unwrap_or(false) {
                        model.index_key(&mut pair.model, &mut key).unwrap();
                        r = model.rowid(&mut pair.model).unwrap();
                        if rng.chance(30) {
                            r = r.wrapping_add(1);
                        }
                    }
                    (
                        real.seek_index_entry(&mut pair.real, &key, r),
                        model.seek_index_entry(&mut pair.model, &key, r),
                    )
                } else {
                    let n = rng.index(spec.fields.len() + 1);
                    let probe: Vec<Value> = (0..n).map(|_| random_value(&mut rng)).collect();
                    (
                        real.seek_index(&mut pair.real, &probe, seek),
                        model.seek_index(&mut pair.model, &probe, seek),
                    )
                }
            } else if op < 80 && writable {
                if kind == TreeKind::Table {
                    let r = random_rowid(&mut rng);
                    let payload = payload_for(r, random_len(&mut rng, page_size));
                    let a = real.table_insert(&mut pair.real, r, &payload).map(|_| true);
                    let b = model
                        .table_insert(&mut pair.model, r, &payload)
                        .map(|_| true);
                    (a, b)
                } else {
                    let key: Vec<Value> = (0..spec.fields.len())
                        .map(|_| random_value(&mut rng))
                        .collect();
                    let r = random_rowid(&mut rng);
                    (
                        real.index_insert(&mut pair.real, &key, r).map(|_| true),
                        model.index_insert(&mut pair.model, &key, r).map(|_| true),
                    )
                }
            } else if op < 92 && writable {
                (
                    real.delete(&mut pair.real).map(|_| true),
                    model.delete(&mut pair.model).map(|_| true),
                )
            } else {
                (
                    real.is_valid(&mut pair.real),
                    model.is_valid(&mut pair.model),
                )
            };
            match (&a, &b) {
                (Ok(x), Ok(y)) => assert_eq!(x, y, "{ctx}: cursor op result"),
                _ => assert_eq!(code(a), code(b), "{ctx}: cursor op error"),
            }
            // Observe the cursor.
            let valid = model.is_valid(&mut pair.model);
            assert_eq!(
                code_or(&real.is_valid(&mut pair.real)),
                code_or(&valid),
                "{ctx}: is_valid"
            );
            if let Ok(true) = valid {
                assert_eq!(
                    real.rowid(&mut pair.real).unwrap(),
                    model.rowid(&mut pair.model).unwrap(),
                    "{ctx}: rowid"
                );
                if kind == TreeKind::Table {
                    real.payload(&mut pair.real, &mut real_buf).unwrap();
                    model.payload(&mut pair.model, &mut model_buf).unwrap();
                    assert!(real_buf == model_buf, "{ctx}: payload");
                } else {
                    real.index_key(&mut pair.real, &mut real_key).unwrap();
                    model.index_key(&mut pair.model, &mut model_key).unwrap();
                    assert_eq!(real_key, model_key, "{ctx}: index key");
                }
            }
        }
        // The tree set as of now (the operation above may have ended the transaction).
        let tables: Vec<usize> = (0..trees.len())
            .filter(|&t| trees[t].as_ref().is_some_and(|i| i.kind == TreeKind::Table))
            .collect();
        if let Some(t) = trees[tables[rng.index(tables.len())]].clone() {
            assert_eq!(
                code_or(&real.max_rowid(t.real)),
                code_or(&model.max_rowid(t.model)),
                "{ctx}: max_rowid"
            );
        }
    }
}

fn code_or<T: PartialEq + Clone>(r: &mica_types::Result<T>) -> Result<T, ResultCode> {
    match r {
        Ok(v) => Ok(v.clone()),
        Err(e) => Err(e.code),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn foreign_cursor_database_identity() {
        super::foreign_cursor_database_identity(&mut super::ModelHarness);
    }

    #[test]
    fn foreign_index_cursor_database_identity() {
        super::foreign_index_cursor_database_identity(&mut super::ModelHarness);
    }

    #[test]
    fn savepoint_handles_are_unique_across_reopen() {
        super::savepoint_handles_are_unique_across_reopen(&mut super::ModelHarness);
    }

    #[test]
    fn keyspec_survives_full_rollback() {
        super::keyspec_survives_full_rollback(&mut super::ModelHarness);
    }

    #[test]
    fn keyspec_survives_reopen_rollback() {
        super::keyspec_survives_reopen_rollback(&mut super::ModelHarness);
    }

    #[test]
    fn model_satisfies_btree_contract() {
        super::run_all(&mut super::ModelHarness);
    }
}
