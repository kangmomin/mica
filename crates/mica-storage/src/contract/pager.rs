//! Pager contract (T0c suite ①): transaction-local changes, rollback, nested savepoints,
//! freelist reuse (across several freelist trunk pages), pager-owned header counters and geometry,
//! and operation with a tiny clean-page cache.

use std::collections::{BTreeMap, BTreeSet};

use mica_types::ResultCode;

use super::SplitMix64;
use crate::model::ModelPager;
use crate::pager::{
    HEADER_DB_SIZE, HEADER_FREELIST_COUNT, PAGER_OWNED_HEADER, Pager, Pgno, SavepointId, TxnState,
};

/// Creates and reopens the pager under test.
pub trait PagerHarness {
    /// Implementation under test.
    type P: Pager;
    /// A fresh empty database. `cache_pages` bounds the clean-page cache; dirty pages and
    /// savepoint before-images are never evicted.
    fn create(&mut self, page_size: usize, reserved: usize, cache_pages: usize) -> Self::P;
    /// Closes `pager` (an open transaction is rolled back) and reopens the same database.
    fn reopen(&mut self, pager: Self::P) -> Self::P;
}

/// Harness running the suite against [`ModelPager`] itself.
pub struct ModelHarness;

impl PagerHarness for ModelHarness {
    type P = ModelPager;
    fn create(&mut self, page_size: usize, reserved: usize, _cache_pages: usize) -> ModelPager {
        ModelPager::new(page_size, reserved)
    }
    fn reopen(&mut self, pager: ModelPager) -> ModelPager {
        pager.reopen()
    }
}

/// Number of randomized differential runs in [`run_all`].
pub const DIFFERENTIAL_SEEDS: u64 = 16;
const DIFFERENTIAL_STEPS: usize = 1500;

/// Runs every pager contract case.
pub fn run_all<H: PagerHarness>(h: &mut H) {
    empty_database(h);
    commit_and_reopen(h);
    rollback_discards(h);
    begin_read_inside_transactions(h);
    savepoints_nest(h);
    savepoint_handles_are_unique_across_reopen(h);
    freelist_head_is_free(h);
    freelist_reuse(h);
    header_counters(h);
    page1_owned_bytes(h);
    page1_geometry(h);
    misuse_errors(h);
    large_transaction_small_cache(h);
    freelist_many_trunks(h);
    for seed in 0..DIFFERENTIAL_SEEDS {
        differential(h, seed);
    }
}

fn content(page_size: usize, tag: u64) -> Vec<u8> {
    let mut rng = SplitMix64::new(tag);
    (0..page_size).map(|_| rng.next_u64() as u8).collect()
}

fn header_u32(page: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        page[offset],
        page[offset + 1],
        page[offset + 2],
        page[offset + 3],
    ])
}

/// Offset of the big-endian first freelist trunk page number.
const HEADER_FREELIST_HEAD: usize = 32;

/// The freelist header fields describe a freelist: a trunk head exactly when pages are free, and
/// the head is a free page (the trunk layout itself is implementation-defined, fileformat2 §1.5).
fn check_freelist_header(page1: &[u8], free: &BTreeSet<Pgno>, ctx: &str) {
    let head = header_u32(page1, HEADER_FREELIST_HEAD);
    let count = header_u32(page1, HEADER_FREELIST_COUNT);
    assert_eq!(
        head == 0,
        count == 0,
        "{ctx}: freelist head {head} vs count {count}"
    );
    assert!(
        head <= header_u32(page1, HEADER_DB_SIZE) && head != 1,
        "{ctx}: freelist head {head} outside the file"
    );
    assert!(
        head == 0 || free.contains(&head),
        "{ctx}: freelist head {head} must belong to the known free-page set"
    );
    assert_eq!(
        count as usize,
        free.len(),
        "{ctx}: header count matches the known free-page set"
    );
}

fn code<T>(result: mica_types::Result<T>) -> Option<ResultCode> {
    result.err().map(|e| e.code)
}

/// Creates a database with pages `1..=n` committed, page `k ≥ 2` holding `content(ps, k)`.
fn with_pages<H: PagerHarness>(h: &mut H, page_size: usize, n: Pgno) -> H::P {
    let mut p = h.create(page_size, 0, 64);
    p.begin_write().unwrap();
    for expected in 1..=n {
        assert_eq!(
            p.allocate().unwrap(),
            expected,
            "growth allocates the next page number"
        );
        if expected >= 2 {
            p.write(expected, &content(page_size, expected as u64))
                .unwrap();
        }
    }
    p.commit().unwrap();
    p
}

fn empty_database<H: PagerHarness>(h: &mut H) {
    let mut p = h.create(4096, 0, 64);
    assert_eq!(p.txn_state(), TxnState::None);
    assert_eq!(p.page_size(), 4096);
    assert_eq!(p.usable_size(), 4096);
    p.begin_read().unwrap();
    assert_eq!(p.txn_state(), TxnState::Read);
    assert_eq!(p.page_count().unwrap(), 0);
    assert_eq!(p.freelist_count().unwrap(), 0);
    assert_eq!(code(p.read(1)), Some(ResultCode::Corrupt));
    p.commit().unwrap();
    assert_eq!(p.txn_state(), TxnState::None);
    let r = h.create(1024, 8, 64);
    assert_eq!(r.usable_size(), 1016);
}

fn commit_and_reopen<H: PagerHarness>(h: &mut H) {
    let p = with_pages(h, 4096, 4);
    let mut p = h.reopen(p);
    p.begin_read().unwrap();
    assert_eq!(p.page_count().unwrap(), 4);
    let page1 = p.read(1).unwrap();
    assert_eq!(&page1[..16], b"SQLite format 3\0");
    assert_eq!(header_u32(&page1, HEADER_DB_SIZE), 4);
    for pgno in 2..=4 {
        assert_eq!(
            &*p.read(pgno).unwrap(),
            &content(4096, pgno as u64)[..],
            "page {pgno}"
        );
    }
    p.commit().unwrap();
}

fn rollback_discards<H: PagerHarness>(h: &mut H) {
    let mut p = with_pages(h, 1024, 3);
    p.begin_write().unwrap();
    p.write(2, &content(1024, 99)).unwrap();
    assert_eq!(
        &*p.read(2).unwrap(),
        &content(1024, 99)[..],
        "read your own write"
    );
    assert_eq!(p.allocate().unwrap(), 4);
    p.free(3).unwrap();
    p.rollback().unwrap();
    for reopen in [false, true] {
        if reopen {
            p = h.reopen(p);
        }
        p.begin_read().unwrap();
        assert_eq!(p.page_count().unwrap(), 3);
        assert_eq!(p.freelist_count().unwrap(), 0);
        assert_eq!(&*p.read(2).unwrap(), &content(1024, 2)[..]);
        assert_eq!(&*p.read(3).unwrap(), &content(1024, 3)[..]);
        p.rollback().unwrap();
    }
}

/// `begin_read` is a no-op in `Read` and `Write`: it keeps the transaction, its changes and its
/// savepoints (SR27a F1: a pager that restarts the snapshot loses the write transaction).
fn begin_read_inside_transactions<H: PagerHarness>(h: &mut H) {
    let mut p = with_pages(h, 1024, 3);
    p.begin_read().unwrap();
    p.begin_read().unwrap();
    assert_eq!(
        p.txn_state(),
        TxnState::Read,
        "begin_read in Read is a no-op"
    );
    p.commit().unwrap();
    p.begin_write().unwrap();
    p.write(2, &content(1024, 77)).unwrap();
    assert_eq!(p.allocate().unwrap(), 4);
    let sp = p.savepoint().unwrap();
    p.free(3).unwrap();
    p.begin_read().unwrap();
    assert_eq!(
        p.txn_state(),
        TxnState::Write,
        "begin_read in Write is a no-op"
    );
    assert_eq!(
        &*p.read(2).unwrap(),
        &content(1024, 77)[..],
        "begin_read in Write keeps the transaction's writes"
    );
    assert_eq!(
        p.page_count().unwrap(),
        4,
        "begin_read in Write keeps growth"
    );
    assert_eq!(
        p.freelist_count().unwrap(),
        1,
        "begin_read in Write keeps the freelist"
    );
    p.rollback_to(sp).unwrap();
    assert_eq!(
        p.freelist_count().unwrap(),
        0,
        "begin_read in Write keeps savepoints"
    );
    p.commit().unwrap();
    let mut p = h.reopen(p);
    p.begin_read().unwrap();
    assert_eq!(&*p.read(2).unwrap(), &content(1024, 77)[..]);
    assert_eq!(p.page_count().unwrap(), 4);
    p.commit().unwrap();
}

fn savepoints_nest<H: PagerHarness>(h: &mut H) {
    let mut p = with_pages(h, 512, 3);
    p.begin_write().unwrap();
    let sp1 = p.savepoint().unwrap();
    p.write(2, &content(512, 1001)).unwrap();
    let sp2 = p.savepoint().unwrap();
    p.write(2, &content(512, 1002)).unwrap();
    let grown = p.allocate().unwrap();
    assert_eq!(grown, 4);
    p.free(3).unwrap();
    assert_eq!(p.freelist_count().unwrap(), 1);
    p.rollback_to(sp2).unwrap();
    assert_eq!(&*p.read(2).unwrap(), &content(512, 1001)[..]);
    assert_eq!(p.page_count().unwrap(), 3);
    assert_eq!(p.freelist_count().unwrap(), 0);
    assert_eq!(&*p.read(3).unwrap(), &content(512, 3)[..]);
    p.rollback_to(sp1).unwrap();
    assert_eq!(&*p.read(2).unwrap(), &content(512, 2)[..]);
    assert_eq!(
        code(p.release(sp2)),
        Some(ResultCode::Misuse),
        "sp2 was released by rollback_to(sp1)"
    );
    p.write(2, &content(512, 1003)).unwrap();
    let sp3 = p.savepoint().unwrap();
    p.write(3, &content(512, 1004)).unwrap();
    p.release(sp1).unwrap();
    assert_eq!(
        code(p.rollback_to(sp3)),
        Some(ResultCode::Misuse),
        "sp3 was released with sp1"
    );
    p.commit().unwrap();
    let mut p = h.reopen(p);
    p.begin_read().unwrap();
    assert_eq!(&*p.read(2).unwrap(), &content(512, 1003)[..]);
    assert_eq!(&*p.read(3).unwrap(), &content(512, 1004)[..]);
    p.commit().unwrap();
}

fn savepoint_handles_are_unique_across_reopen<H: PagerHarness>(h: &mut H) {
    for release in [false, true] {
        let mut p = with_pages(h, 512, 3);
        p.begin_write().unwrap();
        // No earlier savepoint: resetting the counter on reopen must collide with this handle.
        let stale = p.savepoint().unwrap();
        p.write(2, &content(512, 7)).unwrap();
        let mut p = h.reopen(p);
        p.begin_write().unwrap();
        assert_eq!(&*p.read(2).unwrap(), &content(512, 2)[..]);
        p.write(2, &content(512, 9)).unwrap();
        let fresh = p.savepoint().unwrap();
        p.write(2, &content(512, 10)).unwrap();
        assert_eq!(p.allocate().unwrap(), 4);
        p.free(3).unwrap();
        let op = if release { "release" } else { "rollback_to" };
        let result = if release {
            p.release(stale)
        } else {
            p.rollback_to(stale)
        };
        assert_eq!(
            code(result),
            Some(ResultCode::Misuse),
            "pager {op} rejects a stale first savepoint after reopen"
        );
        assert_eq!(
            p.txn_state(),
            TxnState::Write,
            "stale {op} leaves the transaction open"
        );
        assert_eq!(
            &*p.read(2).unwrap(),
            &content(512, 10)[..],
            "stale {op} leaves new changes intact"
        );
        assert_eq!(
            p.page_count().unwrap(),
            4,
            "stale {op} leaves allocation intact"
        );
        assert_eq!(
            p.freelist_count().unwrap(),
            1,
            "stale {op} leaves the freelist intact"
        );
        assert_eq!(
            code(p.rollback_to(fresh)),
            None,
            "stale {op} leaves the fresh savepoint open"
        );
        assert_eq!(
            &*p.read(2).unwrap(),
            &content(512, 9)[..],
            "fresh savepoint restores its own snapshot"
        );
        assert_eq!(p.page_count().unwrap(), 3);
        assert_eq!(p.freelist_count().unwrap(), 0);
        assert_eq!(&*p.read(3).unwrap(), &content(512, 3)[..]);
        assert_eq!(
            code(p.release(fresh)),
            None,
            "fresh savepoint can still be released"
        );
        p.rollback().unwrap();
    }
}

fn freelist_head_is_free<H: PagerHarness>(h: &mut H) {
    let mut p = with_pages(h, 512, 3);
    p.begin_write().unwrap();
    p.free(3).unwrap();
    let mut free = BTreeSet::from([3]);
    check_freelist_header(&p.read(1).unwrap(), &free, "only page 3 is free");
    assert_eq!(
        &*p.read(2).unwrap(),
        &content(512, 2)[..],
        "the live page keeps its payload"
    );
    p.commit().unwrap();
    let mut p = h.reopen(p);
    p.begin_write().unwrap();
    check_freelist_header(
        &p.read(1).unwrap(),
        &free,
        "only page 3 is free after reopen",
    );
    assert_eq!(p.allocate().unwrap(), 3);
    free.clear();
    check_freelist_header(&p.read(1).unwrap(), &free, "the only free page was reused");
    assert_eq!(
        &*p.read(2).unwrap(),
        &content(512, 2)[..],
        "reuse leaves the live page intact"
    );
    p.commit().unwrap();
}

fn freelist_reuse<H: PagerHarness>(h: &mut H) {
    let mut p = with_pages(h, 1024, 10);
    p.begin_write().unwrap();
    let mut free = BTreeSet::new();
    for pgno in [3, 5, 7] {
        p.free(pgno).unwrap();
        free.insert(pgno);
        check_freelist_header(&p.read(1).unwrap(), &free, "freelist reuse after free");
    }
    assert_eq!(p.freelist_count().unwrap(), 3);
    p.commit().unwrap();
    let mut p = h.reopen(p);
    p.begin_write().unwrap();
    assert_eq!(p.freelist_count().unwrap(), 3);
    check_freelist_header(&p.read(1).unwrap(), &free, "freelist reuse after reopen");
    let mut reused = BTreeSet::new();
    for _ in 0..3 {
        let pgno = p.allocate().unwrap();
        assert!(free.remove(&pgno), "reuse allocates a known free page");
        check_freelist_header(&p.read(1).unwrap(), &free, "freelist reuse after allocate");
        assert!(
            p.read(pgno).unwrap().iter().all(|&b| b == 0),
            "allocated page {pgno} is zero-filled"
        );
        reused.insert(pgno);
    }
    assert_eq!(
        reused,
        BTreeSet::from([3, 5, 7]),
        "freelist pages are reused before growing"
    );
    assert_eq!(p.page_count().unwrap(), 10);
    assert_eq!(p.freelist_count().unwrap(), 0);
    assert_eq!(p.allocate().unwrap(), 11);
    check_freelist_header(
        &p.read(1).unwrap(),
        &free,
        "freelist stays empty after growth",
    );
    p.commit().unwrap();
}

fn header_counters<H: PagerHarness>(h: &mut H) {
    let mut p = with_pages(h, 4096, 6);
    p.begin_write().unwrap();
    p.free(4).unwrap();
    p.free(6).unwrap();
    let page1 = p.read(1).unwrap();
    assert_eq!(header_u32(&page1, HEADER_DB_SIZE), 6);
    assert_eq!(
        header_u32(&page1, HEADER_FREELIST_COUNT),
        2,
        "freelist count is current inside the transaction"
    );
    check_freelist_header(
        &page1,
        &BTreeSet::from([4, 6]),
        "header counters after free",
    );
    p.commit().unwrap();
    let mut p = h.reopen(p);
    p.begin_read().unwrap();
    let page1 = p.read(1).unwrap();
    assert_eq!(header_u32(&page1, HEADER_DB_SIZE), p.page_count().unwrap());
    assert_eq!(
        header_u32(&page1, HEADER_FREELIST_COUNT),
        p.freelist_count().unwrap()
    );
    check_freelist_header(
        &page1,
        &BTreeSet::from([4, 6]),
        "header counters after reopen",
    );
    p.commit().unwrap();
}

fn page1_owned_bytes<H: PagerHarness>(h: &mut H) {
    let mut p = with_pages(h, 1024, 2);
    p.begin_write().unwrap();
    let before = p.read(1).unwrap();
    p.write(1, &vec![0xab; 1024]).unwrap();
    let after = p.read(1).unwrap();
    for range in PAGER_OWNED_HEADER {
        assert_eq!(
            &after[range.clone()],
            &before[range.clone()],
            "pager-owned bytes {range:?} are preserved"
        );
    }
    assert!(
        after[40..92]
            .iter()
            .chain(&after[100..])
            .all(|&b| b == 0xab),
        "caller-owned bytes are written"
    );
    p.commit().unwrap();
}

fn page1_geometry<H: PagerHarness>(h: &mut H) {
    for (page_size, reserved) in [(512usize, 0usize), (1024, 8), (4096, 0), (65536, 32)] {
        let mut p = h.create(page_size, reserved, 16);
        p.begin_write().unwrap();
        assert_eq!(p.allocate().unwrap(), 1);
        p.commit().unwrap();
        let mut p = h.reopen(p);
        p.begin_read().unwrap();
        let page1 = p.read(1).unwrap();
        let ctx = format!("page size {page_size}, reserved {reserved}");
        assert_eq!(&page1[..16], b"SQLite format 3\0", "{ctx}: magic");
        let encoded = u16::from_be_bytes([page1[16], page1[17]]);
        let want = if page_size == 65536 {
            1
        } else {
            page_size as u16
        };
        assert_eq!(
            encoded, want,
            "{ctx}: page size field (65536 is stored as 1)"
        );
        assert_eq!(
            (page1[18], page1[19]),
            (2, 2),
            "{ctx}: WAL file format versions"
        );
        assert_eq!(
            page1[20] as usize, reserved,
            "{ctx}: reserved bytes per page"
        );
        assert_eq!(&page1[21..24], &[64, 32, 32], "{ctx}: payload fractions");
        assert!(
            page1[40..92].iter().all(|&b| b == 0),
            "{ctx}: caller-owned header fields start zeroed"
        );
        assert!(
            page1[100..].iter().all(|&b| b == 0),
            "{ctx}: page 1 body starts zeroed"
        );
        p.commit().unwrap();
    }
}

fn freelist_many_trunks<H: PagerHarness>(h: &mut H) {
    // A 512-byte freelist trunk page holds at most 512/4 - 8 = 120 leaf numbers when written, so
    // 300 free pages need at least three trunks (fileformat2 §1.5).
    const PAGES: Pgno = 400;
    let mut p = with_pages(h, 512, PAGES);
    let freed: BTreeSet<Pgno> = (2..=PAGES).filter(|n| n % 4 != 1).collect();
    assert_eq!(freed.len(), 300);
    // Pages that stay in use keep their content through every trunk boundary.
    let live: Vec<Pgno> = (2..=PAGES).filter(|n| n % 4 == 1).collect();
    let check_live = |p: &mut H::P, free: &BTreeSet<Pgno>, ctx: &str| {
        for &n in &live {
            assert!(
                *p.read(n).unwrap() == *content(512, n as u64),
                "{ctx}: live page {n} unchanged"
            );
        }
        check_freelist_header(&p.read(1).unwrap(), free, ctx);
    };
    p.begin_write().unwrap();
    let sp = p.savepoint().unwrap();
    let mut free = BTreeSet::new();
    for (i, &n) in freed.iter().enumerate() {
        p.free(n).unwrap();
        free.insert(n);
        check_freelist_header(&p.read(1).unwrap(), &free, "multi-trunk free");
        if i % 40 == 39 {
            check_live(&mut p, &free, &format!("after freeing {} pages", i + 1));
        }
    }
    assert_eq!(p.freelist_count().unwrap(), 300);
    p.rollback_to(sp).unwrap();
    assert_eq!(
        p.freelist_count().unwrap(),
        0,
        "rollback_to undoes trunk creation"
    );
    free.clear();
    check_live(&mut p, &free, "after rolling back trunk creation");
    for &n in &freed {
        p.free(n).unwrap();
        free.insert(n);
        check_freelist_header(
            &p.read(1).unwrap(),
            &free,
            "multi-trunk free after rollback",
        );
    }
    p.release(sp).unwrap();
    p.commit().unwrap();
    let mut p = h.reopen(p);
    p.begin_write().unwrap();
    assert_eq!(p.freelist_count().unwrap(), 300);
    check_live(&mut p, &free, "after reopen");
    let mut got = BTreeSet::new();
    for i in 0..150 {
        let n = p.allocate().unwrap();
        assert!(
            free.remove(&n),
            "multi-trunk reuse allocates a known free page"
        );
        got.insert(n);
        check_freelist_header(&p.read(1).unwrap(), &free, "multi-trunk reuse");
        if i % 40 == 39 {
            check_live(&mut p, &free, &format!("after {} reuses", i + 1));
        }
    }
    let sp = p.savepoint().unwrap();
    let saved_free = free.clone();
    let mut drained = BTreeSet::new();
    for _ in 0..150 {
        let n = p.allocate().unwrap();
        assert!(
            free.remove(&n),
            "draining trunks allocates a known free page"
        );
        drained.insert(n);
        check_freelist_header(&p.read(1).unwrap(), &free, "multi-trunk drain");
    }
    assert_eq!(p.freelist_count().unwrap(), 0, "freelist exhausted");
    p.rollback_to(sp).unwrap();
    free = saved_free;
    assert_eq!(
        p.freelist_count().unwrap(),
        150,
        "rollback_to restores the drained trunks"
    );
    check_live(&mut p, &free, "after restoring drained trunks");
    for _ in 0..150 {
        let n = p.allocate().unwrap();
        assert!(
            free.remove(&n),
            "restored trunks allocate a known free page"
        );
        check_freelist_header(
            &p.read(1).unwrap(),
            &free,
            "multi-trunk reuse after rollback",
        );
        assert!(
            p.read(n).unwrap().iter().all(|&b| b == 0),
            "reused page {n} is zero-filled"
        );
        got.insert(n);
    }
    assert_eq!(
        got, freed,
        "every freed page is reused before the file grows"
    );
    assert_eq!(p.page_count().unwrap(), PAGES);
    assert_eq!(p.freelist_count().unwrap(), 0);
    check_live(&mut p, &free, "freelist drained");
    assert_eq!(p.allocate().unwrap(), PAGES + 1);
    p.release(sp).unwrap();
    p.commit().unwrap();
}

fn misuse_errors<H: PagerHarness>(h: &mut H) {
    let mut p = with_pages(h, 1024, 2);
    assert_eq!(
        code(p.read(1)),
        Some(ResultCode::Misuse),
        "read needs a transaction"
    );
    assert_eq!(code(p.page_count()), Some(ResultCode::Misuse));
    p.begin_read().unwrap();
    assert_eq!(
        code(p.write(2, &[0; 1024])),
        Some(ResultCode::Misuse),
        "write needs a write transaction"
    );
    assert_eq!(code(p.allocate()), Some(ResultCode::Misuse));
    assert_eq!(code(p.savepoint()), Some(ResultCode::Misuse));
    assert_eq!(
        code(p.free(2)),
        Some(ResultCode::Misuse),
        "free needs a write transaction"
    );
    assert_eq!(
        p.freelist_count().unwrap(),
        0,
        "a refused free leaves the freelist"
    );
    assert_eq!(code(p.read(0)), Some(ResultCode::Corrupt));
    assert_eq!(code(p.read(3)), Some(ResultCode::Corrupt));
    p.begin_write().unwrap();
    assert_eq!(code(p.begin_write()), Some(ResultCode::Misuse));
    assert_eq!(
        code(p.write(2, &[0; 100])),
        Some(ResultCode::Misuse),
        "buffer must be page_size bytes"
    );
    assert_eq!(
        code(p.free(1)),
        Some(ResultCode::Misuse),
        "page 1 is never freed"
    );
    // Page numbers outside 1..=page_count are Corrupt for writes and frees as for reads, and change
    // nothing (SR27a guard sweep: neither was ever called out of range).
    assert_eq!(
        code(p.write(0, &[0; 1024])),
        Some(ResultCode::Corrupt),
        "write of page 0"
    );
    assert_eq!(
        code(p.write(3, &[0; 1024])),
        Some(ResultCode::Corrupt),
        "write past the end"
    );
    assert_eq!(code(p.free(0)), Some(ResultCode::Corrupt), "free of page 0");
    assert_eq!(
        code(p.free(3)),
        Some(ResultCode::Corrupt),
        "free past the end"
    );
    assert_eq!(
        p.page_count().unwrap(),
        2,
        "refused writes and frees leave the size"
    );
    assert_eq!(
        p.freelist_count().unwrap(),
        0,
        "refused frees leave the freelist"
    );
    assert_eq!(
        code(p.release(SavepointId(12345))),
        Some(ResultCode::Misuse)
    );
    p.rollback().unwrap();
}

fn large_transaction_small_cache<H: PagerHarness>(h: &mut H) {
    const PAGES: Pgno = 600;
    let mut p = h.create(512, 0, 8);
    p.begin_write().unwrap();
    for pgno in 1..=PAGES {
        assert_eq!(p.allocate().unwrap(), pgno);
        if pgno >= 2 {
            p.write(pgno, &content(512, 7000 + pgno as u64)).unwrap();
        }
    }
    for pgno in 2..=PAGES {
        assert_eq!(
            &*p.read(pgno).unwrap(),
            &content(512, 7000 + pgno as u64)[..],
            "page {pgno} in txn"
        );
    }
    let sp = p.savepoint().unwrap();
    for pgno in (2..=PAGES).step_by(2) {
        p.write(pgno, &content(512, 9000 + pgno as u64)).unwrap();
    }
    p.rollback_to(sp).unwrap();
    p.release(sp).unwrap();
    p.commit().unwrap();
    let mut p = h.reopen(p);
    p.begin_read().unwrap();
    assert_eq!(p.page_count().unwrap(), PAGES);
    for pgno in 2..=PAGES {
        assert_eq!(
            &*p.read(pgno).unwrap(),
            &content(512, 7000 + pgno as u64)[..],
            "page {pgno} after reopen"
        );
    }
    p.commit().unwrap();
}

/// Savepoint pair plus the page mapping at the time it was opened.
struct SpFrame {
    real: SavepointId,
    model: SavepointId,
    map: BTreeMap<Pgno, Pgno>,
}

/// Randomized differential run against [`ModelPager`]. Page numbers chosen by `allocate` may
/// differ between implementations, so pages are tracked through a real→model mapping.
pub fn differential<H: PagerHarness>(h: &mut H, seed: u64) {
    let mut rng = SplitMix64::new(seed);
    let page_size = [512, 1024, 4096][rng.index(3)];
    let reserved = if rng.chance(30) { 8 } else { 0 };
    let cache_pages = [4, 8, 64][rng.index(3)];
    let mut real = h.create(page_size, reserved, cache_pages);
    let mut model = ModelPager::new(page_size, reserved);
    let mut map: BTreeMap<Pgno, Pgno> = BTreeMap::new();
    let mut committed_map = map.clone();
    let mut frames: Vec<SpFrame> = Vec::new();
    let mut tag = seed << 32;

    for step in 0..DIFFERENTIAL_STEPS {
        let ctx = format!("pager differential seed {seed} step {step}");
        match real.txn_state() {
            TxnState::None => match rng.below(10) {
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
                    map = committed_map.clone();
                }
            },
            state => {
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
                let roll = rng.below(100);
                let pages: Vec<Pgno> = map.keys().copied().collect();
                if roll < 30 && !pages.is_empty() {
                    let rp = pages[rng.index(pages.len())];
                    compare_page(&mut real, &mut model, rp, &map, &ctx);
                } else if roll < 32 && state == TxnState::Read {
                    real.begin_write().unwrap();
                    model.begin_write().unwrap();
                } else if roll < 36 {
                    if rng.chance(70) {
                        real.commit().unwrap();
                        model.commit().unwrap();
                        if writable {
                            committed_map = map.clone();
                        }
                    } else {
                        real.rollback().unwrap();
                        model.rollback().unwrap();
                        map = committed_map.clone();
                    }
                    frames.clear();
                } else if roll < 38 {
                    real = h.reopen(real);
                    model = model.reopen();
                    map = committed_map.clone();
                    frames.clear();
                } else if !writable {
                    continue;
                } else if roll < 58 {
                    let rp = real.allocate().unwrap();
                    let mp = model.allocate().unwrap();
                    assert!(
                        !map.contains_key(&rp),
                        "{ctx}: allocate returned in-use page {rp}"
                    );
                    if rp != 1 {
                        assert!(
                            real.read(rp).unwrap().iter().all(|&b| b == 0),
                            "{ctx}: page {rp} not zeroed"
                        );
                    }
                    map.insert(rp, mp);
                } else if roll < 68 {
                    let candidates: Vec<Pgno> = pages.iter().copied().filter(|&p| p != 1).collect();
                    if !candidates.is_empty() {
                        let rp = candidates[rng.index(candidates.len())];
                        real.free(rp).unwrap();
                        model.free(map[&rp]).unwrap();
                        map.remove(&rp);
                    }
                } else if roll < 90 && !pages.is_empty() {
                    let rp = pages[rng.index(pages.len())];
                    tag += 1;
                    let data = content(page_size, tag);
                    real.write(rp, &data).unwrap();
                    model.write(map[&rp], &data).unwrap();
                } else if roll < 95 {
                    let real_sp = real.savepoint().unwrap();
                    let model_sp = model.savepoint().unwrap();
                    frames.push(SpFrame {
                        real: real_sp,
                        model: model_sp,
                        map: map.clone(),
                    });
                } else if !frames.is_empty() {
                    let i = rng.index(frames.len());
                    if rng.chance(50) {
                        real.release(frames[i].real).unwrap();
                        model.release(frames[i].model).unwrap();
                        frames.truncate(i);
                    } else {
                        real.rollback_to(frames[i].real).unwrap();
                        model.rollback_to(frames[i].model).unwrap();
                        frames.truncate(i + 1);
                        map = frames[i].map.clone();
                    }
                }
            }
        }
        if real.txn_state() != TxnState::None {
            assert_eq!(
                real.page_count().unwrap(),
                model.page_count().unwrap(),
                "{ctx}: page_count"
            );
            assert_eq!(
                real.freelist_count().unwrap(),
                model.freelist_count().unwrap(),
                "{ctx}: freelist_count"
            );
            check_mapped_freelist(&mut real, &map, &ctx);
        }
        assert_eq!(real.txn_state(), model.txn_state(), "{ctx}: txn_state");
    }
    // Every committed page survives a final reopen.
    let _ = real.rollback();
    let _ = model.rollback();
    let mut real = h.reopen(real);
    let mut model = model.reopen();
    real.begin_read().unwrap();
    model.begin_read().unwrap();
    check_mapped_freelist(
        &mut real,
        &committed_map,
        &format!("pager differential seed {seed} final"),
    );
    for &rp in committed_map.keys() {
        compare_page(
            &mut real,
            &mut model,
            rp,
            &committed_map,
            &format!("pager differential seed {seed} final"),
        );
    }
}

/// Page allocation order may differ, so derive free pages from the real live-page mapping.
fn check_mapped_freelist<P: Pager>(p: &mut P, map: &BTreeMap<Pgno, Pgno>, ctx: &str) {
    let count = p.page_count().unwrap();
    if count != 0 {
        let free = (2..=count).filter(|n| !map.contains_key(n)).collect();
        check_freelist_header(&p.read(1).unwrap(), &free, ctx);
    }
}

fn compare_page<P: Pager>(
    real: &mut P,
    model: &mut ModelPager,
    rp: Pgno,
    map: &BTreeMap<Pgno, Pgno>,
    ctx: &str,
) {
    let mp = map[&rp];
    let a = real.read(rp).unwrap();
    let b = model.read(mp).unwrap();
    if rp == 1 {
        assert_eq!(mp, 1, "{ctx}: page 1 maps to page 1");
        assert_eq!(&a[..24], &b[..24], "{ctx}: page 1 magic and geometry");
        assert_eq!(&a[40..92], &b[40..92], "{ctx}: page 1 caller-owned header");
        assert_eq!(&a[100..], &b[100..], "{ctx}: page 1 body");
        assert_eq!(
            header_u32(&a, HEADER_DB_SIZE),
            header_u32(&b, HEADER_DB_SIZE),
            "{ctx}: db size field"
        );
        assert_eq!(
            header_u32(&a, HEADER_FREELIST_COUNT),
            header_u32(&b, HEADER_FREELIST_COUNT),
            "{ctx}: freelist count field"
        );
        let free = (2..=real.page_count().unwrap())
            .filter(|n| !map.contains_key(n))
            .collect();
        check_freelist_header(&a, &free, ctx);
    } else {
        assert!(*a == *b, "{ctx}: content of page {rp} (model page {mp})");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn savepoint_handles_are_unique_across_reopen() {
        super::savepoint_handles_are_unique_across_reopen(&mut super::ModelHarness);
    }

    #[test]
    fn freelist_head_is_free() {
        super::freelist_head_is_free(&mut super::ModelHarness);
    }

    #[test]
    fn model_satisfies_pager_contract() {
        super::run_all(&mut super::ModelHarness);
    }
}
