use crate::contract::{btree::BtreeHarness, pager::PagerHarness};
use crate::paged_btree::PagedBtree;
use crate::pager::Pager;
use crate::txn_pager::TxnPager;
use crate::vfs::MemoryVfs;

#[derive(Default)]
struct Harness {
    vfs: MemoryVfs,
    next: usize,
    path: String,
}
impl PagerHarness for Harness {
    type P = TxnPager<MemoryVfs>;
    fn create(&mut self, ps: usize, reserved: usize, cache: usize) -> Self::P {
        self.next += 1;
        self.path = format!("db{}", self.next);
        TxnPager::open(self.vfs.clone(), &self.path, true, ps, reserved, cache).unwrap()
    }
    fn reopen(&mut self, p: Self::P) -> Self::P {
        let ps = p.page_size();
        let reserved = ps - p.usable_size();
        let path = p.path().to_owned();
        drop(p);
        TxnPager::open(self.vfs.clone(), &path, false, ps, reserved, 4).unwrap()
    }
}
impl BtreeHarness for Harness {
    type B = PagedBtree<TxnPager<MemoryVfs>>;
    fn create(&mut self, ps: usize, reserved: usize, cache: usize) -> Self::B {
        PagedBtree::new(PagerHarness::create(self, ps, reserved, cache))
    }
    fn reopen(&mut self, b: Self::B) -> Self::B {
        b.reopen_with(|p| Ok(PagerHarness::reopen(self, p)))
            .unwrap()
    }
}

#[test]
fn real_pager_contract() {
    crate::contract::pager::run_all(&mut Harness::default());
}
#[test]
fn real_btree_contract() {
    crate::contract::btree::run_all(&mut Harness::default());
}
#[test]
fn real_pager_randomized() {
    for seed in 0..crate::contract::pager::DIFFERENTIAL_SEEDS {
        crate::contract::pager::differential(&mut Harness::default(), seed);
    }
}

#[test]
fn table_leaf_split_can_need_three_children() {
    use crate::btree::{Btree, Diagnostics, TreeKind};
    let mut h = Harness::default();
    let mut b = BtreeHarness::create(&mut h, 512, 0, 1);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    for (rowid, len) in [(1, 20), (3, 20), (2, 477)] {
        b.table_insert(&mut c, rowid, &vec![rowid as u8; len])
            .unwrap();
        assert!(b.integrity_check(&[1, root], 10).unwrap().is_empty());
    }
    assert_eq!(b.page_stats(root).unwrap().len(), 4);
}

#[test]
fn zero_payloads_zero_field_indexes_and_root_one_wrapper() {
    use crate::btree::{Btree, Diagnostics, KeySpec, Meta, SeekOp, TreeKind};
    let mut h = Harness::default();
    let mut b = BtreeHarness::create(&mut h, 512, 0, 1);
    b.begin_write().unwrap();
    b.set_meta(Meta::SchemaFormat, 4).unwrap();
    let index = b.create_tree(TreeKind::Index).unwrap();
    let mut table = b.table_cursor(1).unwrap();
    let mut ix = b.index_cursor(index, &KeySpec::default()).unwrap();
    for r in -120..120 {
        b.table_insert(&mut table, r, b"").unwrap();
        b.index_insert(&mut ix, &[], r).unwrap();
    }
    assert!(b.integrity_check(&[1, index], 10).unwrap().is_empty());
    b.commit().unwrap();
    let mut b = BtreeHarness::reopen(&mut h, b);
    b.begin_write().unwrap();
    let mut table = b.table_cursor(1).unwrap();
    b.clear_tree(1).unwrap();
    b.table_insert(&mut table, 1, &[0xaa; 450]).unwrap();
    let stats = b.page_stats(1).unwrap();
    assert_eq!(stats.len(), 2);
    assert_eq!(stats[0].ncell, 0);
    assert!(b.integrity_check(&[1, index], 10).unwrap().is_empty());
    assert!(b.seek_rowid(&mut table, 1, SeekOp::Eq).unwrap());
    let mut p = Vec::new();
    b.payload(&mut table, &mut p).unwrap();
    assert_eq!(p, vec![0xaa; 450]);
}

#[test]
fn lazy_root_identity_survives_savepoints_and_reopen() {
    use crate::btree::{Btree, KeyField, KeySpec, TreeKind};
    use mica_types::{Collation, ResultCode, Value};
    let mut h = Harness::default();
    let mut b = BtreeHarness::create(&mut h, 512, 0, 1);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Index).unwrap();
    b.commit().unwrap();
    let mut b = PagedBtree::new(PagerHarness::reopen(&mut h, b.into_pager()));
    b.begin_write().unwrap();
    let sp = b.savepoint().unwrap();
    let spec = KeySpec {
        fields: vec![KeyField {
            collation: Collation::NoCase,
            descending: true,
        }],
    };
    let mut c = b.index_cursor(root, &spec).unwrap();
    b.index_insert(&mut c, &[Value::text("a")], 1).unwrap();
    b.rollback_to(sp).unwrap();
    assert!(!b.is_valid(&mut c).unwrap());
    b.index_insert(&mut c, &[Value::text("b")], 2).unwrap();
    b.rollback().unwrap();
    b.begin_read().unwrap();
    assert!(b.index_cursor(root, &KeySpec::default()).is_err());
    b.commit().unwrap();
    let mut b = BtreeHarness::reopen(&mut h, b);
    b.begin_read().unwrap();
    assert_eq!(
        b.index_cursor(root, &KeySpec::default())
            .err()
            .unwrap()
            .code,
        ResultCode::Misuse
    );
    let mut c = b.index_cursor(root, &spec).unwrap();
    assert!(!b.first(&mut c).unwrap());
}

#[test]
fn pager_reuses_multiple_trunks() {
    use crate::txn_pager::u32_at;
    let mut h = Harness::default();
    let mut p = PagerHarness::create(&mut h, 512, 32, 1);
    p.begin_write().unwrap();
    for n in 1..=450 {
        assert_eq!(p.allocate().unwrap(), n);
    }
    for n in 2..=440 {
        p.free(n).unwrap();
    }
    assert_eq!(p.freelist_count().unwrap(), 439);
    p.commit().unwrap();
    let mut p = PagerHarness::reopen(&mut h, p);
    p.begin_write().unwrap();
    let mut head = u32_at(&p.read(1).unwrap(), 32).unwrap();
    let mut trunks = 0;
    while head != 0 {
        trunks += 1;
        let page = p.read(head).unwrap();
        assert!(u32_at(&page, 4).unwrap() <= 112);
        head = u32_at(&page, 0).unwrap();
    }
    assert_eq!(trunks, 4);
    let sp = p.savepoint().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 2..=440 {
        let n = p.allocate().unwrap();
        assert!((2..=440).contains(&n));
        assert!(seen.insert(n));
        assert!(p.read(n).unwrap().iter().all(|b| *b == 0));
    }
    assert_eq!(p.page_count().unwrap(), 450);
    p.rollback_to(sp).unwrap();
    assert_eq!(p.freelist_count().unwrap(), 439);
    p.commit().unwrap();
}

#[test]
fn corrupt_pages_overflow_and_freelist_are_errors() {
    use crate::btree::{Btree, Diagnostics, TreeKind};
    use crate::txn_pager::{set_u32, u32_at};
    use mica_types::ResultCode;
    let vfs = MemoryVfs::new();
    let mut b = PagedBtree::new(TxnPager::open(vfs.clone(), "db", true, 512, 0, 1).unwrap());
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    b.table_insert(&mut c, 1, &vec![8; 2002]).unwrap();
    b.commit().unwrap();
    drop(b);
    let original = vfs.file_bytes("db").unwrap();
    let start = (root as usize - 1) * 512;
    let pointer = u16::from_be_bytes([original[start + 8], original[start + 9]]) as usize;
    let overflow = u32_at(&original, start + pointer + 2 + 1 + 39).unwrap(); // P=2002, U=512: local=39.
    for variant in 0..8 {
        let mut image = original.clone();
        match variant {
            0 => image[start] = 0xff,
            1 => image[start + 3..start + 5].copy_from_slice(&u16::MAX.to_be_bytes()),
            2 => image[start + 8..start + 10].copy_from_slice(&1u16.to_be_bytes()),
            3 => image[start + pointer..start + pointer + 9].fill(255),
            4 => set_u32(&mut image, (overflow as usize - 1) * 512, overflow),
            5 => set_u32(&mut image, start + pointer + 2 + 1 + 39, root),
            6 => image[start + 7] = 61,
            _ => {
                image[start + 1..start + 3].copy_from_slice(&(pointer as u16).to_be_bytes());
                image[start + pointer..start + pointer + 2]
                    .copy_from_slice(&(pointer as u16).to_be_bytes());
            }
        }
        vfs.set_file_bytes("bad", image);
        let mut b = PagedBtree::new(TxnPager::open(vfs.clone(), "bad", false, 512, 0, 1).unwrap());
        b.begin_read().unwrap();
        assert_eq!(
            b.table_cursor(root).err().unwrap().code,
            ResultCode::Corrupt,
            "variant {variant}"
        );
        assert!(!b.integrity_check(&[root], 1).unwrap().is_empty());
    }
    let mut p = TxnPager::open(vfs.clone(), "free", true, 512, 0, 1).unwrap();
    p.begin_write().unwrap();
    for _ in 0..4 {
        p.allocate().unwrap();
    }
    p.free(3).unwrap();
    p.commit().unwrap();
    drop(p);
    let mut image = vfs.file_bytes("free").unwrap();
    set_u32(&mut image, 1024, 3);
    vfs.set_file_bytes("free", image);
    assert_eq!(
        TxnPager::open(vfs, "free", false, 512, 0, 1)
            .err()
            .unwrap()
            .code,
        ResultCode::Corrupt
    );
}

#[test]
fn arbitrary_pages_do_not_panic() {
    use crate::btree::{Btree, Diagnostics};
    let vfs = MemoryVfs::new();
    let mut p = TxnPager::open(vfs.clone(), "base", true, 512, 0, 0).unwrap();
    p.begin_write().unwrap();
    p.allocate().unwrap();
    p.commit().unwrap();
    drop(p);
    let original = vfs.file_bytes("base").unwrap();
    for seed in 0..300u64 {
        let mut image = original.clone();
        let mut rng = crate::contract::SplitMix64::new(seed);
        for b in &mut image[100..] {
            *b = rng.next_u64() as u8;
        }
        image[100] = [2, 5, 10, 13][seed as usize % 4];
        vfs.set_file_bytes("bad", image);
        let mut b = PagedBtree::new(TxnPager::open(vfs.clone(), "bad", false, 512, 0, 0).unwrap());
        b.begin_read().unwrap();
        let _ = b.table_cursor(1);
        let _ = b.integrity_check(&[1], 10);
        let _ = b.page_stats(1);
    }
}

#[test]
fn empty_index_needs_no_keyspec_for_physical_diagnostics() {
    use crate::btree::{Btree, Diagnostics, TreeKind};
    let mut h = Harness::default();
    let mut b = BtreeHarness::create(&mut h, 65536, 0, 1);
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Index).unwrap();
    assert!(b.integrity_check(&[1, root], 10).unwrap().is_empty());
    let stats = b.page_stats(root).unwrap();
    assert_eq!(stats[0].unused, 65528);
}

#[test]
fn empty_interior_roots_and_empty_descendant_leaves_are_corrupt() {
    use crate::btree::{Btree, SeekOp, TreeKind};
    use crate::txn_pager::set_u32;
    use mica_types::ResultCode;
    let vfs = MemoryVfs::new();
    let mut b = PagedBtree::new(TxnPager::open(vfs.clone(), "db", true, 512, 0, 0).unwrap());
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    for rowid in 0..20 {
        b.table_insert(&mut c, rowid, &[1; 100]).unwrap();
    }
    b.commit().unwrap();
    drop(b);
    let original = vfs.file_bytes("db").unwrap();
    let start = (root as usize - 1) * 512;
    let ptr = u16::from_be_bytes([original[start + 12], original[start + 13]]) as usize;
    let child = u32::from_be_bytes(original[start + ptr..start + ptr + 4].try_into().unwrap());
    for interior_root in [true, false] {
        let mut bytes = original.clone();
        let at = if interior_root {
            start
        } else {
            (child as usize - 1) * 512
        };
        bytes[at..at + 512].fill(0);
        bytes[at] = if interior_root { 5 } else { 13 };
        bytes[at + 5..at + 7].copy_from_slice(&512u16.to_be_bytes());
        if interior_root {
            set_u32(&mut bytes, at + 8, child);
        }
        vfs.set_file_bytes("bad", bytes);
        let mut b = PagedBtree::new(TxnPager::open(vfs.clone(), "bad", false, 512, 0, 0).unwrap());
        b.begin_read().unwrap();
        if interior_root {
            assert_eq!(
                b.table_cursor(root).err().unwrap().code,
                ResultCode::Corrupt
            );
        } else {
            let mut c = b.table_cursor(root).unwrap();
            assert_eq!(b.first(&mut c).unwrap_err().code, ResultCode::Corrupt);
            assert_eq!(
                b.seek_rowid(&mut c, 0, SeekOp::Eq).unwrap_err().code,
                ResultCode::Corrupt
            );
        }
    }
}
