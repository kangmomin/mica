use super::*;
use crate::vfs::{MemoryFile, MemoryVfs};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn with_pending_byte(offset: u32, test: impl FnOnce()) {
    struct Restore(u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            PENDING_BYTE.set(self.0);
        }
    }
    let _restore = Restore(PENDING_BYTE.replace(offset));
    test();
}

#[test]
fn lock_byte_page_is_skipped_zero_and_never_accessible_or_free() {
    with_pending_byte(262144, || {
        for ps in [512, 1024, 2048, 4096, 8192, 16384, 32768, 65536] {
            let vfs = MemoryVfs::new();
            let mut p = TxnPager::open(vfs.clone(), "db", true, ps, 0, 1).unwrap();
            let pending = pending_byte_page(ps);
            p.begin_write().unwrap();
            for pg in 1..pending {
                assert_eq!(p.allocate().unwrap(), pg);
            }
            let sp = p.savepoint().unwrap();
            assert_eq!(p.allocate().unwrap(), pending + 1);
            assert_eq!(p.page_count().unwrap(), pending + 1);
            p.rollback_to(sp).unwrap();
            assert_eq!(p.page_count().unwrap(), pending - 1);
            assert_eq!(p.allocate().unwrap(), pending + 1);
            for result in [
                p.read(pending).map(|_| ()),
                p.write(pending, &vec![0; ps]),
                p.free(pending),
            ] {
                assert_eq!(result.unwrap_err().code, ResultCode::Corrupt);
            }
            p.commit().unwrap();
            drop(p);
            let bytes = vfs.file_bytes("db").unwrap();
            assert_eq!(bytes.len(), (pending as usize + 1) * ps);
            assert!(bytes[262144..262144 + ps].iter().all(|b| *b == 0));
            // Reject both trunk and leaf references, even though the reserved
            // page is in range and could contain a syntactically valid trunk.
            for leaf in [false, true] {
                let mut bad = bytes.clone();
                set_u32(&mut bad, 32, if leaf { 2 } else { pending });
                set_u32(&mut bad, 36, if leaf { 2 } else { 1 });
                if leaf {
                    set_u32(&mut bad, ps + 4, 1);
                    set_u32(&mut bad, ps + 8, pending);
                }
                vfs.set_file_bytes("db", bad);
                assert_eq!(
                    TxnPager::open(vfs.clone(), "db", false, ps, 0, 1)
                        .err()
                        .unwrap()
                        .code,
                    ResultCode::Corrupt
                );
            }
        }
    });
}

#[test]
fn lock_byte_page_integrity_reserves_gap_and_rejects_tree_references() {
    use crate::btree::{Btree, Diagnostics, TreeKind};
    use crate::paged_btree::PagedBtree;
    with_pending_byte(32768, || {
        let vfs = MemoryVfs::new();
        let mut b = PagedBtree::new(TxnPager::open(vfs.clone(), "db", true, 512, 0, 1).unwrap());
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Table).unwrap();
        let mut c = b.table_cursor(root).unwrap();
        b.table_insert(&mut c, 1, &vec![3; 50000]).unwrap();
        assert!(b.integrity_check(&[root], 10).unwrap().is_empty());
        b.commit().unwrap();
        drop(b);
        let mut bytes = vfs.file_bytes("db").unwrap();
        let pending = pending_byte_page(512);
        // Make the reserved page look like an empty, valid table root.
        bytes[32768..32768 + 512].fill(0);
        bytes[32768] = 13;
        bytes[32773..32775].copy_from_slice(&512u16.to_be_bytes());
        vfs.set_file_bytes("db", bytes);
        let mut b = PagedBtree::new(TxnPager::open(vfs, "db", false, 512, 0, 1).unwrap());
        b.begin_read().unwrap();
        assert_eq!(
            b.table_cursor(pending).err().unwrap().code,
            ResultCode::Corrupt
        );
        assert!(!b.integrity_check(&[root, pending], 10).unwrap().is_empty());
    });
}

#[test]
fn lock_byte_page_is_excluded_from_sector_journal_and_recovery_continues() {
    with_pending_byte(32768, || {
        for ps in [512, 1024, 4096] {
            let memory = MemoryVfs::new();
            let faults = Rc::new(Faults::default());
            let mut p = TxnPager::open(
                FaultVfs {
                    memory: memory.clone(),
                    faults: faults.clone(),
                },
                "db",
                true,
                ps,
                0,
                1,
            )
            .unwrap();
            let pending = pending_byte_page(ps);
            p.begin_write().unwrap();
            while p.page_count().unwrap() < pending + 10 {
                let pg = p.allocate().unwrap();
                if pg != 1 {
                    p.write(pg, &vec![7; ps]).unwrap();
                }
            }
            p.commit().unwrap();
            let before = memory.file_bytes("db").unwrap();
            p.begin_write().unwrap();
            p.write(pending + 1, &vec![8; ps]).unwrap();
            p.write(pending + 10, &vec![9; ps]).unwrap();
            p.commit().unwrap();
            let journal = faults.journal.borrow().clone().unwrap();
            assert!(
                !journal[SECTOR..]
                    .chunks_exact(ps + 8)
                    .any(|r| u32_at(r, 0).unwrap() == pending)
            );
            drop(p);
            memory.set_file_bytes("db-journal", journal);
            drop(TxnPager::open(memory.clone(), "db", false, ps, 0, 1).unwrap());
            assert_eq!(memory.file_bytes("db").unwrap(), before);
        }
    });
}

#[test]
fn stale_header_size_is_repaired_on_write_and_rollback_restores_it() {
    for declared in [0, 2, 9] {
        let vfs = MemoryVfs::new();
        let mut before = baseline();
        set_u32(&mut before, 28, declared);
        set_u32(&mut before, 92, 99);
        vfs.set_file_bytes("db", before.clone());
        let mut p = TxnPager::open(vfs.clone(), "db", false, 512, 0, 1).unwrap();
        p.begin_read().unwrap();
        assert_eq!(p.page_count().unwrap(), 4);
        assert_eq!(u32_at(&p.read(1).unwrap(), 28).unwrap(), declared);
        p.begin_write().unwrap();
        assert_eq!(u32_at(&p.read(1).unwrap(), 28).unwrap(), 4);
        let sp = p.savepoint().unwrap();
        p.allocate().unwrap();
        p.rollback_to(sp).unwrap();
        assert_eq!(u32_at(&p.read(1).unwrap(), 28).unwrap(), 4);
        p.rollback().unwrap();
        assert_eq!(vfs.file_bytes("db").unwrap(), before);
        p.begin_write().unwrap();
        p.write(2, &[8; 512]).unwrap();
        p.commit().unwrap();
        drop(p);
        let mut reopened = TxnPager::open(vfs, "db", false, 512, 0, 1).unwrap();
        reopened.begin_read().unwrap();
        assert_eq!(reopened.page_count().unwrap(), 4);
        assert_eq!(u32_at(&reopened.read(1).unwrap(), 28).unwrap(), 4);
    }
}

#[test]
fn correct_header_size_does_not_dirty_begin_write() {
    let vfs = MemoryVfs::new();
    let before = baseline();
    vfs.set_file_bytes("db", before.clone());
    let mut p = TxnPager::open(vfs.clone(), "db", false, 512, 0, 1).unwrap();
    p.begin_write().unwrap();
    assert!(p.view.dirty.is_empty());
    p.commit().unwrap();
    assert_eq!(vfs.file_bytes("db").unwrap(), before);
}

#[test]
fn empty_database_discards_stale_journal_without_playback() {
    let before = baseline();
    let mut hot = vec![0; 512];
    hot[..8].copy_from_slice(&MAGIC);
    for (offset, value) in [(8, 4), (12, 42), (16, 4), (20, 512), (24, 512)] {
        set_u32(&mut hot, offset, value);
    }
    for (i, page) in before.chunks_exact(512).enumerate() {
        hot.extend_from_slice(&(i as u32 + 1).to_be_bytes());
        hot.extend_from_slice(page);
        hot.extend_from_slice(&checksum(page, 42).to_be_bytes());
    }
    for journal in [hot, Vec::new(), vec![0; 512]] {
        let empty_journal = journal.is_empty();
        let memory = MemoryVfs::new();
        memory.set_file_bytes("db", Vec::new());
        memory.set_file_bytes("db-journal", journal);
        let faults = Rc::new(Faults::default());
        let mut p = TxnPager::open(
            FaultVfs {
                memory: memory.clone(),
                faults: faults.clone(),
            },
            "db",
            false,
            512,
            0,
            1,
        )
        .unwrap();
        p.begin_read().unwrap();
        assert_eq!(p.page_count().unwrap(), 0);
        assert!(memory.file_bytes("db").unwrap().is_empty());
        assert_eq!(memory.exists("db-journal").unwrap(), empty_journal);
        // Only delete + directory sync: never sync/replay/truncate the journal or DB.
        assert_eq!(faults.event.get(), if empty_journal { 0 } else { 2 });
    }
}

#[test]
fn wal_headers_are_created_and_existing_versions_preserved() {
    let vfs = MemoryVfs::new();
    let mut p = TxnPager::open(vfs.clone(), "db", true, 512, 0, 1).unwrap();
    p.begin_write().unwrap();
    p.allocate().unwrap();
    assert_eq!(&p.read(1).unwrap()[18..20], &[2, 2]);
    p.commit().unwrap();
    drop(p);
    for versions in [[1, 1], [2, 2]] {
        let mut bytes = vfs.file_bytes("db").unwrap();
        bytes[18..20].copy_from_slice(&versions);
        vfs.set_file_bytes("db", bytes);
        let mut p = TxnPager::open(vfs.clone(), "db", false, 512, 0, 1).unwrap();
        p.begin_write().unwrap();
        p.allocate().unwrap();
        p.commit().unwrap();
        assert_eq!(&vfs.file_bytes("db").unwrap()[18..20], &versions);
    }
}

#[test]
fn nonempty_wal_is_refused_before_recovery() {
    let vfs = MemoryVfs::new();
    vfs.set_file_bytes("db", baseline());
    vfs.set_file_bytes("db-wal", vec![0; 32]);
    vfs.set_file_bytes("db-journal", vec![0; 512]);
    let e = TxnPager::open(vfs.clone(), "db", false, 512, 0, 1)
        .err()
        .unwrap();
    assert_eq!(e.code, ResultCode::CantOpen);
    assert!(e.message.contains("db-wal"));
    assert!(vfs.exists("db-journal").unwrap());
    vfs.set_file_bytes("db-wal", Vec::new());
    assert!(TxnPager::open(vfs, "db", false, 512, 0, 1).is_ok());
}

#[test]
fn small_btree_mutations_touch_only_the_search_path() {
    use crate::btree::{Btree, SeekOp, TreeKind};
    use crate::paged_btree::PagedBtree;
    let vfs = MemoryVfs::new();
    let mut b = PagedBtree::new(TxnPager::open(vfs, "db", true, 512, 0, 4).unwrap());
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    for n in 0..1000 {
        b.table_insert(&mut c, n, &[1; 50]).unwrap();
    }
    b.commit().unwrap();
    for action in 0..3 {
        b.begin_write().unwrap();
        let mut c = b.table_cursor(root).unwrap();
        match action {
            0 => b.table_insert(&mut c, 500, &[2; 50]).unwrap(),
            1 => b.table_insert(&mut c, 1001, &[3; 50]).unwrap(),
            _ => {
                assert!(b.seek_rowid(&mut c, 200, SeekOp::Eq).unwrap());
                b.delete(&mut c).unwrap();
            }
        }
        let p = b.into_pager();
        assert!(
            p.view.dirty.len() <= 8,
            "action {action}: {} dirty pages",
            p.view.dirty.len()
        );
        if action == 0 {
            assert_eq!(p.view.dirty.len(), 1);
        }
        b = PagedBtree::new(p);
        b.commit().unwrap();
    }
}

#[test]
fn clean_cache_is_bounded_but_dirty_and_savepoint_images_survive() {
    for limit in [0, 1, 3] {
        let vfs = MemoryVfs::new();
        let mut p = TxnPager::open(vfs.clone(), "db", true, 512, 0, limit).unwrap();
        p.begin_write().unwrap();
        for pg in 1..=30 {
            assert_eq!(p.allocate().unwrap(), pg);
            if pg != 1 {
                p.write(pg, &vec![pg as u8; 512]).unwrap();
            }
        }
        p.commit().unwrap();
        p.begin_write().unwrap();
        let sp = p.savepoint().unwrap();
        for pg in 2..=30 {
            assert_eq!(p.read(pg).unwrap()[0], pg as u8);
            assert!(p.clean.len() <= limit);
            p.write(pg, &vec![99; 512]).unwrap();
        }
        for pg in 2..=30 {
            assert_eq!(p.read(pg).unwrap()[0], 99);
            assert!(p.clean.len() <= limit);
        }
        p.rollback_to(sp).unwrap();
        for pg in 2..=30 {
            assert_eq!(p.read(pg).unwrap()[0], pg as u8);
            assert!(p.clean.len() <= limit);
        }
    }
}

#[test]
fn statement_undo_is_bounded_per_page_and_restores_all_pages() {
    for cache in [0, 1, 3] {
        let mut p = TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, cache).unwrap();
        p.begin_write().unwrap();
        for pg in 1..=9 {
            assert_eq!(p.allocate().unwrap(), pg);
            if pg != 1 {
                p.write(pg, &[pg as u8; 512]).unwrap();
            }
        }
        p.commit().unwrap();
        p.begin_write().unwrap();
        // A statement must restore both clean pages and earlier transaction writes.
        for pg in 2..=5 {
            p.write(pg, &[42; 512]).unwrap();
        }
        let before: Vec<_> = (1..=9).map(|pg| p.read(pg).unwrap()).collect();
        let statement = p.savepoint().unwrap();
        for row in 0u32..10_000 {
            let mut data = [99; 512];
            data[..4].copy_from_slice(&row.to_be_bytes());
            p.write(2 + row % 8, &data).unwrap();
        }
        let images = p
            .undo
            .iter()
            .filter(|u| matches!(u, Undo::Dirty(..)))
            .count();
        assert_eq!(images, 8, "one undo entry per page, not per row");
        p.rollback_to(statement).unwrap();
        assert_eq!(p.page_count().unwrap(), 9);
        for (pg, image) in (1..=9).zip(&before) {
            assert_eq!(p.read(pg).unwrap().as_ref(), image.as_ref());
        }
        // ROLLBACK TO keeps the savepoint active, with a fresh first-write set.
        for pg in 2..=9 {
            p.write(pg, &[77; 512]).unwrap();
        }
        assert_eq!(p.undo.len(), 8);
        p.rollback_to(statement).unwrap();
        for (pg, image) in (1..=9).zip(&before) {
            assert_eq!(p.read(pg).unwrap().as_ref(), image.as_ref());
        }
    }
}

#[test]
fn dirty_writes_reuse_unshared_images_and_preserve_readers() {
    let mut p = TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, 0).unwrap();
    p.begin_write().unwrap();
    p.allocate().unwrap();
    let pg = p.allocate().unwrap();
    let original = Rc::as_ptr(&p.view.dirty[&pg]);
    p.write(pg, &[1; 512]).unwrap();
    assert_eq!(Rc::as_ptr(&p.view.dirty[&pg]), original);
    let sp = p.savepoint().unwrap();
    p.write(pg, &[2; 512]).unwrap();
    let writable = Rc::as_ptr(&p.view.dirty[&pg]);
    assert_ne!(writable, original, "the savepoint still owns the pre-image");
    p.write(pg, &[3; 512]).unwrap();
    assert_eq!(Rc::as_ptr(&p.view.dirty[&pg]), writable);
    let reader = p.read(pg).unwrap();
    p.write(pg, &[4; 512]).unwrap();
    assert_eq!(reader.as_ref(), &[3; 512]);
    assert_ne!(Rc::as_ptr(&p.view.dirty[&pg]), writable);
    p.rollback_to(sp).unwrap();
    assert_eq!(p.read(pg).unwrap().as_ref(), &[1; 512]);
    assert_eq!(reader.as_ref(), &[3; 512]);
}

#[test]
fn nested_savepoints_keep_first_images_across_release_and_rollback() {
    let mut p = TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, 1).unwrap();
    p.begin_write().unwrap();
    for _ in 1..=4 {
        p.allocate().unwrap();
    }
    p.write(2, &[2; 512]).unwrap();
    p.write(3, &[3; 512]).unwrap();
    let outer = p.savepoint().unwrap();
    p.write(2, &[20; 512]).unwrap();
    let inner = p.savepoint().unwrap();
    p.write(2, &[21; 512]).unwrap();
    p.write(3, &[31; 512]).unwrap();
    let deepest = p.savepoint().unwrap();
    p.free(4).unwrap();
    assert_eq!(p.allocate().unwrap(), 4);
    assert_eq!(p.allocate().unwrap(), 5);
    p.write(2, &[22; 512]).unwrap();
    p.release(deepest).unwrap();
    p.release(inner).unwrap();
    p.write(2, &[23; 512]).unwrap();
    p.write(3, &[33; 512]).unwrap();
    let mut pages = BTreeSet::new();
    for undo in &p.undo {
        if let Undo::Dirty(pg, _) = undo {
            assert!(
                pages.insert(*pg),
                "released child retained a redundant image"
            );
        }
    }
    p.rollback_to(outer).unwrap();
    assert_eq!(p.page_count().unwrap(), 4);
    assert_eq!(p.freelist_count().unwrap(), 0);
    assert_eq!(p.read(2).unwrap().as_ref(), &[2; 512]);
    assert_eq!(p.read(3).unwrap().as_ref(), &[3; 512]);
    p.write(3, &[34; 512]).unwrap();
    let inner = p.savepoint().unwrap();
    p.write(3, &[35; 512]).unwrap();
    p.rollback_to(inner).unwrap();
    assert_eq!(p.read(3).unwrap().as_ref(), &[34; 512]);
    p.write(3, &[36; 512]).unwrap();
    p.rollback_to(inner).unwrap();
    assert_eq!(p.read(3).unwrap().as_ref(), &[34; 512]);
    p.release(inner).unwrap();
    p.rollback_to(outer).unwrap();
    assert_eq!(p.read(3).unwrap().as_ref(), &[3; 512]);
}

#[test]
fn statement_undo_ignores_protected_header_only_writes() {
    let mut p = TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, 0).unwrap();
    p.begin_write().unwrap();
    p.allocate().unwrap();
    p.commit().unwrap();
    p.begin_write().unwrap();
    let sp = p.savepoint().unwrap();
    let before = p.read(1).unwrap();
    let mut data = before.to_vec();
    for range in PAGER_OWNED_HEADER {
        data[range].fill(255);
    }
    p.write(1, &data).unwrap();
    assert!(
        p.view.dirty.is_empty(),
        "ignored bytes must not dirty page 1"
    );
    assert!(p.undo.is_empty());
    data[100] = 42;
    p.write(1, &data).unwrap();
    assert_eq!(p.undo.len(), 1);
    p.rollback_to(sp).unwrap();
    assert_eq!(p.read(1).unwrap(), before);
}

#[derive(Default)]
struct Faults {
    event: Cell<usize>,
    fail: Cell<Option<usize>>,
    reads: Cell<usize>,
    journal: RefCell<Option<Vec<u8>>>,
}
impl Faults {
    fn event(&self) -> bool {
        let n = self.event.get();
        self.event.set(n + 1);
        self.fail.get() == Some(n)
    }
}
fn fault() -> Error {
    Error::new(ResultCode::IoErr, "injected I/O error")
}
#[derive(Clone)]
struct FaultVfs {
    memory: MemoryVfs,
    faults: Rc<Faults>,
}
struct FaultFile {
    file: MemoryFile,
    faults: Rc<Faults>,
}
impl Vfs for FaultVfs {
    type File = FaultFile;
    fn open(&self, path: &str, options: OpenOptions) -> Result<FaultFile> {
        Ok(FaultFile {
            file: self.memory.open(path, options)?,
            faults: self.faults.clone(),
        })
    }
    fn delete(&self, path: &str) -> Result<()> {
        if self.faults.event() {
            return Err(fault());
        }
        if path.ends_with("-journal") {
            *self.faults.journal.borrow_mut() = self.memory.file_bytes(path);
        }
        self.memory.delete(path)
    }
    fn exists(&self, path: &str) -> Result<bool> {
        self.memory.exists(path)
    }
    fn sync_dir(&self, path: &str) -> Result<()> {
        if self.faults.event() {
            return Err(fault());
        }
        self.memory.sync_dir(path)
    }
    fn full_path(&self, path: &str) -> Result<String> {
        self.memory.full_path(path)
    }
}
impl VfsFile for FaultFile {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<usize> {
        self.faults.reads.set(self.faults.reads.get() + 1);
        self.file.read_at(offset, out)
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        if self.faults.event() {
            self.file.write_at(offset, &data[..data.len() / 2])?;
            return Err(fault());
        }
        self.file.write_at(offset, data)
    }
    fn sync(&mut self) -> Result<()> {
        if self.faults.event() {
            return Err(fault());
        }
        self.file.sync()
    }
    fn truncate(&mut self, len: u64) -> Result<()> {
        if self.faults.event() {
            return Err(fault());
        }
        self.file.truncate(len)
    }
    fn size(&mut self) -> Result<u64> {
        self.file.size()
    }
}
fn baseline() -> Vec<u8> {
    let vfs = MemoryVfs::new();
    let mut p = TxnPager::open(vfs.clone(), "db", true, 512, 0, 1).unwrap();
    p.begin_write().unwrap();
    for n in 1..=4 {
        p.allocate().unwrap();
        if n > 1 {
            p.write(n, &vec![n as u8; 512]).unwrap();
        }
    }
    p.commit().unwrap();
    vfs.file_bytes("db").unwrap()
}
fn change<V: Vfs>(p: &mut TxnPager<V>) {
    p.begin_write().unwrap();
    p.write(2, &vec![0xbb; 512]).unwrap();
    p.free(3).unwrap();
    assert_eq!(p.allocate().unwrap(), 3);
    p.write(3, &vec![0xcc; 512]).unwrap();
    assert_eq!(p.allocate().unwrap(), 5);
    p.write(5, &vec![0xdd; 512]).unwrap();
}
#[test]
fn every_commit_io_failure_recovers_an_atomic_image() {
    let before = baseline();
    let memory = MemoryVfs::new();
    memory.set_file_bytes("db", before.clone());
    let faults = Rc::new(Faults::default());
    let mut p = TxnPager::open(
        FaultVfs {
            memory: memory.clone(),
            faults: faults.clone(),
        },
        "db",
        false,
        512,
        0,
        1,
    )
    .unwrap();
    change(&mut p);
    p.commit().unwrap();
    drop(p);
    let after = memory.file_bytes("db").unwrap();
    let count = faults.event.get();
    assert!(count > 20);
    for fail in 0..count {
        let memory = MemoryVfs::new();
        memory.set_file_bytes("db", before.clone());
        let faults = Rc::new(Faults::default());
        let mut p = TxnPager::open(
            FaultVfs {
                memory: memory.clone(),
                faults: faults.clone(),
            },
            "db",
            false,
            512,
            0,
            1,
        )
        .unwrap();
        change(&mut p);
        faults.fail.set(Some(fail));
        assert_eq!(
            p.commit().unwrap_err().code,
            ResultCode::IoErr,
            "event {fail}"
        );
        assert_eq!(p.begin_write().unwrap_err().code, ResultCode::IoErr);
        drop(p);
        let journal = memory.file_bytes("db-journal");
        let mut p = TxnPager::open(memory.clone(), "db", false, 512, 0, 1).unwrap();
        p.begin_read().unwrap();
        let actual = memory.file_bytes("db").unwrap();
        assert!(
            actual == before || actual == after,
            "non-atomic image after event {fail}"
        );
        // hasHotJournal (sqlite3.c:61804-61920): a hot journal is played back
        // and deleted; one that is empty or starts with a zero byte (written
        // before its magic) is not hot and stays exactly as it was.
        if let Some(left) = memory.file_bytes("db-journal") {
            assert!(
                journal.as_ref() == Some(&left) && left.first().is_none_or(|b| *b == 0),
                "hot journal left after event {fail}"
            );
        }
    }
}

#[test]
fn stale_super_journal_does_not_undo_a_committed_database() {
    let before = baseline();
    let memory = MemoryVfs::new();
    memory.set_file_bytes("db", before.clone());
    let mut p = TxnPager::open(memory.clone(), "db", false, 512, 0, 1).unwrap();
    change(&mut p);
    p.commit().unwrap();
    drop(p);
    let after = memory.file_bytes("db").unwrap();
    let mut journal = vec![0; 512];
    journal[..8].copy_from_slice(&MAGIC);
    set_u32(&mut journal, 8, 4);
    set_u32(&mut journal, 12, 42);
    set_u32(&mut journal, 16, 4);
    set_u32(&mut journal, 20, 512);
    set_u32(&mut journal, 24, 512);
    for (i, page) in before.chunks(512).enumerate() {
        journal.extend_from_slice(&(i as u32 + 1).to_be_bytes());
        journal.extend_from_slice(page);
        journal.extend_from_slice(&checksum(page, 42).to_be_bytes());
    }
    journal.extend_from_slice(&(0x4000_0000u32 / 512 + 1).to_be_bytes());
    let name = b"missing-super-journal";
    journal.extend_from_slice(name);
    journal.extend_from_slice(&(name.len() as u32).to_be_bytes());
    journal.extend_from_slice(
        &name
            .iter()
            .map(|b| u32::from(*b))
            .sum::<u32>()
            .to_be_bytes(),
    );
    journal.extend_from_slice(&MAGIC);
    memory.set_file_bytes("db-journal", journal);
    drop(TxnPager::open(memory.clone(), "db", false, 512, 0, 1).unwrap());
    assert_eq!(memory.file_bytes("db").unwrap(), after);
}

#[test]
fn journals_cover_changed_sectors_including_append_neighbours() {
    for ps in [512, 4096] {
        let faults = Rc::new(Faults::default());
        let mut p = TxnPager::open(
            FaultVfs {
                memory: MemoryVfs::new(),
                faults: faults.clone(),
            },
            "db",
            true,
            ps,
            0,
            0,
        )
        .unwrap();
        p.begin_write().unwrap();
        for _ in 0..100 {
            p.allocate().unwrap();
        }
        p.commit().unwrap();
        p.begin_write().unwrap();
        p.write(41, &vec![7; ps]).unwrap();
        p.commit().unwrap();
        let journal = faults.journal.borrow().clone().unwrap();
        assert_eq!(u32_at(&journal, 16).unwrap(), 100);
        let pages = journal[SECTOR..]
            .chunks_exact(ps + 8)
            .map(|r| u32_at(r, 0).unwrap())
            .collect::<Vec<_>>();
        let expected = if ps == 512 {
            (1..=8).chain(41..=48).collect()
        } else {
            vec![1, 41]
        };
        assert_eq!(pages, expected);
        assert_eq!(u32_at(&journal, 8).unwrap() as usize, pages.len());
        p.begin_write().unwrap();
        assert_eq!(p.allocate().unwrap(), 101);
        p.commit().unwrap();
        let journal = faults.journal.borrow().clone().unwrap();
        let pages = journal[SECTOR..]
            .chunks_exact(ps + 8)
            .map(|r| u32_at(r, 0).unwrap())
            .collect::<Vec<_>>();
        let expected = if ps == 512 {
            (1..=8).chain(97..=100).collect()
        } else {
            vec![1]
        };
        assert_eq!(pages, expected);
    }
}

#[test]
fn point_access_reads_pages_on_its_path_only() {
    use crate::btree::{Btree, SeekOp, TreeKind};
    use crate::paged_btree::PagedBtree;
    let memory = MemoryVfs::new();
    let faults = Rc::new(Faults::default());
    let vfs = FaultVfs {
        memory,
        faults: faults.clone(),
    };
    let mut b = PagedBtree::new(TxnPager::open(vfs.clone(), "db", true, 512, 0, 0).unwrap());
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    for r in 0..500 {
        b.table_insert(&mut c, r, &vec![3; if r == 250 { 50 } else { 1200 }])
            .unwrap();
    }
    b.commit().unwrap();
    drop(b);
    let mut b = PagedBtree::new(TxnPager::open(vfs, "db", false, 512, 0, 0).unwrap());
    b.begin_write().unwrap();
    faults.reads.set(0);
    let mut c = b.table_cursor(root).unwrap();
    assert!(
        faults.reads.get() <= 4,
        "cursor creation read {} pages",
        faults.reads.get()
    );
    faults.reads.set(0);
    assert!(b.seek_rowid(&mut c, 250, SeekOp::Eq).unwrap());
    assert!(
        faults.reads.get() <= 8,
        "point seek read {} pages",
        faults.reads.get()
    );
    faults.reads.set(0);
    b.table_insert(&mut c, 250, &[8; 50]).unwrap();
    assert!(
        faults.reads.get() <= 12,
        "replacement read {} pages",
        faults.reads.get()
    );
    // Rowid-only navigation must not fetch the selected record's overflow pages.
    b.table_insert(&mut c, 600, &[9; 100_000]).unwrap();
    b.commit().unwrap();
    b.begin_read().unwrap();
    let mut c = b.table_cursor(root).unwrap();
    faults.reads.set(0);
    assert!(b.seek_rowid(&mut c, 600, SeekOp::Eq).unwrap());
    assert_eq!(b.rowid(&mut c).unwrap(), 600);
    assert!(
        faults.reads.get() <= 12,
        "rowid navigation read {} pages",
        faults.reads.get()
    );
}

#[test]
fn selective_journal_recovers_sector_damage_at_append_boundary() {
    let memory = MemoryVfs::new();
    let faults = Rc::new(Faults::default());
    let mut p = TxnPager::open(
        FaultVfs {
            memory: memory.clone(),
            faults: faults.clone(),
        },
        "db",
        true,
        512,
        0,
        0,
    )
    .unwrap();
    p.begin_write().unwrap();
    for n in 1..=100 {
        p.allocate().unwrap();
        if n > 1 {
            p.write(n, &vec![n as u8; 512]).unwrap();
        }
    }
    p.commit().unwrap();
    let before = memory.file_bytes("db").unwrap();
    p.begin_write().unwrap();
    p.write(41, &[0xaa; 512]).unwrap();
    p.allocate().unwrap();
    p.commit().unwrap();
    drop(p);
    // Recreate a power loss just before journal deletion, with sector damage
    // beside page 1, page 41, and the newly appended page 101.
    let mut crash = memory.file_bytes("db").unwrap();
    for pg in [7, 45, 99] {
        crash[(pg - 1) * 512..pg * 512].fill(0xee);
    }
    memory.set_file_bytes("db", crash);
    memory.set_file_bytes("db-journal", faults.journal.borrow().clone().unwrap());
    drop(TxnPager::open(memory.clone(), "db", false, 512, 0, 0).unwrap());
    assert_eq!(memory.file_bytes("db").unwrap(), before);
}

#[test]
fn overflow_replacement_reuses_pages_and_writes_only_changed_bytes() {
    use crate::btree::{Btree, TreeKind};
    use crate::paged_btree::PagedBtree;
    let mut b = PagedBtree::new(TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, 0).unwrap());
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    let mut payload = vec![1; 5000];
    b.table_insert(&mut c, 1, &payload).unwrap();
    b.commit().unwrap();
    let p = b.into_pager();
    let pages = p.view.count;
    b = PagedBtree::new(p);
    for offset in [0, 700, 700] {
        b.begin_write().unwrap();
        let mut c = b.table_cursor(root).unwrap();
        let changed = payload[offset] != 2;
        payload[offset] = 2;
        b.table_insert(&mut c, 1, &payload).unwrap();
        let p = b.into_pager();
        assert_eq!(
            p.view.count, pages,
            "replacement must retain its overflow chain"
        );
        assert!(p.view.free.is_empty());
        assert_eq!(p.view.dirty.len(), usize::from(changed));
        b = PagedBtree::new(p);
        b.commit().unwrap();
    }
    b.begin_write().unwrap();
    let mut c = b.table_cursor(root).unwrap();
    b.table_insert(&mut c, 1, &payload[..2000]).unwrap();
    let p = b.into_pager();
    assert_eq!(p.view.count, pages);
    assert!(
        !p.view.free.is_empty(),
        "shrinking frees surplus overflow pages"
    );
}

#[test]
fn sqlite_header_versions_accept_zero_and_only_reject_new_read_versions() {
    // lockBtree, SQLite 3.45.1 sqlite3.c:73395-73400. Write-version >2 is
    // enforced as read-only by the engine; the pager may still open it.
    let vfs = MemoryVfs::new();
    let mut pager = TxnPager::open(vfs.clone(), "db", true, 4096, 0, 2).unwrap();
    pager.begin_write().unwrap();
    pager.allocate().unwrap();
    pager.commit().unwrap();
    drop(pager);
    let base = vfs.file_bytes("db").unwrap();
    for write in [0, 1, 2, 3, 255] {
        for read in [0, 1, 2, 3, 255] {
            let mut bytes = base.clone();
            bytes[18] = write;
            bytes[19] = read;
            vfs.set_file_bytes("db", bytes.clone());
            let result = TxnPager::open(vfs.clone(), "db", false, 4096, 0, 2);
            if read <= 2 {
                assert!(result.is_ok(), "write={write}, read={read}");
            } else {
                let err = result.err().unwrap();
                assert_eq!(err.code, ResultCode::CantOpen);
                assert_eq!(err.message, "unsupported database file format version");
            }
            assert_eq!(vfs.file_bytes("db").unwrap(), bytes);
        }
    }
}
// These synthetic bytes are also built by recovery_image/recovery_journal in
// tests/fixtures/storage_review.py and opened by pinned O2 before comparison.
fn recovery_image(ps: usize, pages: usize) -> Vec<u8> {
    let mut db = vec![0x44; ps * pages];
    db[..ps].fill(0);
    db[..16].copy_from_slice(b"SQLite format 3\0");
    db[16..18].copy_from_slice(&(if ps == 65536 { 1 } else { ps as u16 }).to_be_bytes());
    db[18..24].copy_from_slice(&[1, 1, 0, 64, 32, 32]);
    for (offset, value) in [
        (24, 1),
        (28, pages as u32),
        (44, 4),
        (56, 1),
        (92, 1),
        (96, 3_045_001),
    ] {
        set_u32(&mut db, offset, value);
    }
    db[100] = 13;
    db[105..107].copy_from_slice(&(ps as u16).to_be_bytes());
    db
}

fn recovery_journal(ps: usize, sector: usize, nrec: u32) -> Vec<u8> {
    let mut journal = vec![0; sector];
    journal[..8].copy_from_slice(&MAGIC);
    for (offset, value) in [
        (8, nrec),
        (12, 42),
        (16, 2),
        (20, sector as u32),
        (24, ps as u32),
    ] {
        set_u32(&mut journal, offset, value);
    }
    let page = vec![0x5a; ps];
    journal.extend_from_slice(&2u32.to_be_bytes());
    journal.extend_from_slice(&page);
    journal.extend_from_slice(&checksum(&page, 42).to_be_bytes());
    journal
}

#[test]
fn recovery_short_sector_adopts_header_before_eof() {
    // O2 readJournalHdr/pager_playback: <512 bytes cannot supply the first
    // header; >=512 adopts valid geometry even if the declared sector is cut.
    // nRec=0 restores nothing; UINT_MAX consumes complete records to EOF.
    for ps in [512, 4096, 65536] {
        for sector in [512, 4096, 65536] {
            for nrec in [0, 1, u32::MAX] {
                for cut in [
                    28,
                    511,
                    512,
                    513,
                    sector - 1,
                    sector,
                    sector + ps + 7,
                    sector + ps + 8,
                ] {
                    let memory = MemoryVfs::new();
                    let mut p = TxnPager::open(memory.clone(), "db", true, ps, 0, 1).unwrap();
                    let db = recovery_image(ps, 4);
                    let mut journal = recovery_journal(ps, sector, nrec);
                    journal.truncate(cut);
                    memory.set_file_bytes("db", db.clone());
                    memory.set_file_bytes("db-journal", journal);
                    p.recover().unwrap();
                    let mut expected = db;
                    if cut >= 512 {
                        expected.truncate(2 * ps);
                        if nrec != 0 && cut >= sector + ps + 8 {
                            expected[ps..2 * ps].fill(0x5a);
                        }
                    }
                    assert_eq!(
                        memory.file_bytes("db").unwrap().len(),
                        expected.len(),
                        "ps={ps} sector={sector} nrec={nrec} cut={cut}"
                    );
                    assert_eq!(memory.file_bytes("db").unwrap(), expected);
                    assert!(!memory.exists("db-journal").unwrap());
                }
            }
        }
    }
}

fn recovery_super_pointer(journal: &mut Vec<u8>, name: &[u8], valid_checksum: bool) {
    journal.extend_from_slice(&pending_byte_page(512).to_be_bytes());
    journal.extend_from_slice(name);
    journal.extend_from_slice(&(name.len() as u32).to_be_bytes());
    let sum = name
        .iter()
        .fold(0u32, |sum, b| sum.wrapping_add(i32::from(*b as i8) as u32));
    journal.extend_from_slice(&sum.wrapping_add(u32::from(!valid_checksum)).to_be_bytes());
    journal.extend_from_slice(&MAGIC);
}

#[test]
fn recovery_empty_super_journal_is_a_commit() {
    // O2 unixAccess ignores a zero-byte regular super-journal, just like a
    // missing one: preserve all committed pages and delete only the child.
    for contents in [None, Some(Vec::new()), Some(b"missing\0".to_vec())] {
        let memory = MemoryVfs::new();
        let mut p = TxnPager::open(memory.clone(), "db", true, 512, 0, 1).unwrap();
        let db = recovery_image(512, 4);
        let mut journal = recovery_journal(512, 512, 1);
        recovery_super_pointer(&mut journal, b"mj", true);
        memory.set_file_bytes("db", db.clone());
        memory.set_file_bytes("db-journal", journal);
        if let Some(bytes) = &contents {
            memory.set_file_bytes("mj", bytes.clone());
        }
        p.recover().unwrap();
        let mut expected = db;
        if contents.as_ref().is_some_and(|bytes| !bytes.is_empty()) {
            expected.truncate(1024);
            expected[512..].fill(0x5a);
        }
        assert_eq!(memory.file_bytes("db").unwrap(), expected);
        assert!(!memory.exists("db-journal").unwrap());
        if contents.is_none() {
            assert!(
                !memory.exists("mj").unwrap(),
                "size lookup must not create a missing file"
            );
        }
    }
}

#[test]
fn recovery_non_hot_journals_are_untouched() {
    // O2 checks existence before empty DB, then empty DB before the first
    // journal byte. Even a zero header is removed beside a zero-byte DB.
    for db in [Vec::new(), recovery_image(512, 2)] {
        for journal in [Vec::new(), vec![0], vec![0; 512], vec![1]] {
            let memory = MemoryVfs::new();
            let faults = Rc::new(Faults::default());
            let mut p = TxnPager::open(
                FaultVfs {
                    memory: memory.clone(),
                    faults: faults.clone(),
                },
                "db",
                true,
                512,
                0,
                1,
            )
            .unwrap();
            memory.set_file_bytes("db", db.clone());
            memory.set_file_bytes("db-journal", journal.clone());
            p.recover().unwrap();
            let untouched = journal.is_empty() || (!db.is_empty() && journal[0] == 0);
            assert_eq!(
                memory.file_bytes("db-journal"),
                untouched.then_some(journal)
            );
            assert_eq!(memory.file_bytes("db").unwrap(), db);
            if untouched {
                assert_eq!(
                    faults.event.get(),
                    0,
                    "non-hot journal must not be synced or mutated"
                );
            }
        }
    }
}

#[test]
fn recovery_non_utf8_super_journal_is_absent() {
    // O2 treats valid raw names with no matching file as committed; an invalid
    // checksum or a NUL-leading name instead means no super-journal (rollback).
    for (name, valid_checksum, rollback) in [
        (&b"\xff-mj"[..], true, false),
        (&b"\xc3("[..], true, false),
        (&b"\xff-mj"[..], false, true),
        (&b"\0\xff"[..], true, true),
        (&b"mj\0\xff"[..], true, false),
    ] {
        let memory = MemoryVfs::new();
        let mut p = TxnPager::open(memory.clone(), "db", true, 512, 0, 1).unwrap();
        let db = recovery_image(512, 4);
        let mut journal = recovery_journal(512, 512, 1);
        recovery_super_pointer(&mut journal, name, valid_checksum);
        memory.set_file_bytes("db", db.clone());
        memory.set_file_bytes("db-journal", journal);
        p.recover().unwrap();
        let mut expected = db;
        if rollback {
            expected.truncate(1024);
            expected[512..].fill(0x5a);
        }
        assert_eq!(memory.file_bytes("db").unwrap(), expected);
        assert!(!memory.exists("db-journal").unwrap());
    }
}

#[test]
fn recovery_deletes_super_only_without_a_child_back_pointer() {
    // O2 pager_delsuper: missing/empty children and invalid/different pointers
    // do not retain the super. A zero-header child still counts if it points
    // back. A final unterminated name is checked, too. unixFileSize reports a
    // one-byte super as an empty list, while unixAccess considers it present.
    for (list, child_name, valid, empty_child, keep) in [
        (&b"missing\0"[..], &b"mj"[..], true, true, false),
        (&b"\0\0"[..], &b"mj"[..], true, false, false),
        (&b"db-journal\0"[..], &b"mj"[..], true, false, false),
        (&b"j\0"[..], &b"mj"[..], true, false, true),
        (&b"j"[..], &b"mj"[..], true, false, false),
        (&b"missing\0j"[..], &b"mj"[..], true, false, true),
        (&b"j\0k\0"[..], &b"other"[..], true, false, false),
        (&b"j\0k\0"[..], &b"mj"[..], false, false, false),
        (&b"j\0k\0"[..], &b"mj"[..], true, true, false),
        (&b"k\0j\0"[..], &b"mj\0ignored"[..], true, false, true),
    ] {
        let memory = MemoryVfs::new();
        let mut p = TxnPager::open(memory.clone(), "db", true, 512, 0, 1).unwrap();
        let db = recovery_image(512, 4);
        let mut journal = recovery_journal(512, 512, 1);
        recovery_super_pointer(&mut journal, b"mj", true);
        let mut child = vec![0; 512];
        recovery_super_pointer(&mut child, child_name, valid);
        if empty_child {
            child.clear();
        }
        memory.set_file_bytes("db", db.clone());
        memory.set_file_bytes("db-journal", journal);
        memory.set_file_bytes("mj", list.to_vec());
        memory.set_file_bytes("j", child.clone());
        memory.set_file_bytes("k", vec![1, 2, 3]);
        p.recover().unwrap();
        assert_eq!(memory.exists("mj").unwrap(), keep, "list={list:?}");
        assert_eq!(memory.file_bytes("j").unwrap(), child);
        assert!(!memory.exists("db-journal").unwrap());
        let mut expected = db[..1024].to_vec();
        expected[512..].fill(0x5a);
        assert_eq!(memory.file_bytes("db").unwrap(), expected);
    }
}

#[test]
fn recovery_super_may_name_the_database_itself() {
    // O2 pager_delsuper scans the database as a child-name list and unlinks it
    // after syncing playback and removing the child; open handles remain valid.
    let memory = MemoryVfs::new();
    let mut p = TxnPager::open(memory.clone(), "db", true, 512, 0, 1).unwrap();
    let mut journal = recovery_journal(512, 512, 1);
    recovery_super_pointer(&mut journal, b"db", true);
    memory.set_file_bytes("db", recovery_image(512, 4));
    memory.set_file_bytes("db-journal", journal);
    p.recover().unwrap();
    assert!(!memory.exists("db").unwrap());
    assert!(!memory.exists("db-journal").unwrap());
}

#[derive(Default)]
struct RecoveryIo {
    events: Vec<String>,
    fail: Option<usize>,
    short_read: Option<(String, usize)>,
    super_size: Option<u64>,
}
impl RecoveryIo {
    fn event(&mut self, path: &str, operation: &str) -> Result<()> {
        let index = self.events.len();
        self.events.push(format!("{path}:{operation}"));
        if self.fail == Some(index) {
            Err(fault())
        } else {
            Ok(())
        }
    }
}
#[derive(Clone)]
struct RecoveryVfs {
    memory: MemoryVfs,
    io: Rc<RefCell<RecoveryIo>>,
}
struct RecoveryFile {
    file: MemoryFile,
    path: String,
    io: Rc<RefCell<RecoveryIo>>,
}
impl Vfs for RecoveryVfs {
    type File = RecoveryFile;
    fn open(&self, path: &str, options: OpenOptions) -> Result<Self::File> {
        self.io.borrow_mut().event(path, "open")?;
        Ok(RecoveryFile {
            file: self.memory.open(path, options)?,
            path: path.to_owned(),
            io: self.io.clone(),
        })
    }
    fn exists(&self, path: &str) -> Result<bool> {
        self.io.borrow_mut().event(path, "exists")?;
        self.memory.exists(path)
    }
    fn delete(&self, path: &str) -> Result<()> {
        self.io.borrow_mut().event(path, "delete")?;
        self.memory.delete(path)
    }
    fn sync_dir(&self, path: &str) -> Result<()> {
        self.io.borrow_mut().event(path, "sync-dir")?;
        self.memory.sync_dir(path)
    }
    fn full_path(&self, path: &str) -> Result<String> {
        self.memory.full_path(path)
    }
}
impl VfsFile for RecoveryFile {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<usize> {
        self.io.borrow_mut().event(&self.path, "read")?;
        let read = self.file.read_at(offset, out)?;
        if self
            .io
            .borrow()
            .short_read
            .as_ref()
            .is_some_and(|(path, len)| path == &self.path && *len == out.len())
        {
            Ok(read.saturating_sub(1))
        } else {
            Ok(read)
        }
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        self.io.borrow_mut().event(&self.path, "write")?;
        self.file.write_at(offset, data)
    }
    fn truncate(&mut self, size: u64) -> Result<()> {
        self.io.borrow_mut().event(&self.path, "truncate")?;
        self.file.truncate(size)
    }
    fn sync(&mut self) -> Result<()> {
        self.io.borrow_mut().event(&self.path, "sync")?;
        self.file.sync()
    }
    fn size(&mut self) -> Result<u64> {
        self.io.borrow_mut().event(&self.path, "size")?;
        if self.path == "mj"
            && let Some(size) = self.io.borrow().super_size
        {
            return Ok(size);
        }
        self.file.size()
    }
}

#[test]
fn recovery_super_cleanup_propagates_io_errors_after_durable_playback() {
    // pager_playback end_playback (sqlite3.c:59669-59681): database sync,
    // child deletion, then pager_delsuper. Every VFS error is propagated.
    for committed in [false, true] {
        let mut successful_events: Vec<String> = Vec::new();
        for fail in std::iter::once(None).chain((0..).map(Some)) {
            if fail.is_some_and(|index| index >= successful_events.len()) {
                break;
            }
            let memory = MemoryVfs::new();
            let io = Rc::new(RefCell::new(RecoveryIo::default()));
            let mut p = TxnPager::open(
                RecoveryVfs {
                    memory: memory.clone(),
                    io: io.clone(),
                },
                "db",
                true,
                512,
                0,
                1,
            )
            .unwrap();
            let mut journal = recovery_journal(512, 512, 1);
            recovery_super_pointer(&mut journal, b"mj", true);
            let db = recovery_image(512, 4);
            memory.set_file_bytes("db", db.clone());
            memory.set_file_bytes("db-journal", journal.clone());
            memory.set_file_bytes(
                "mj",
                if committed {
                    Vec::new()
                } else {
                    b"j\0".to_vec()
                },
            );
            let mut child = vec![0; 512];
            recovery_super_pointer(&mut child, b"other", true);
            memory.set_file_bytes("j", child);
            *io.borrow_mut() = RecoveryIo {
                events: Vec::new(),
                fail,
                ..RecoveryIo::default()
            };
            let result = p.recover();
            if let Some(index) = fail {
                // unixAccess cannot fail: a lookup error on a name read from
                // the journal is absence (journal_exists), not an error path.
                if successful_events[index].ends_with(":exists")
                    && !successful_events[index].starts_with("db")
                {
                    continue;
                }
                assert_eq!(
                    result.unwrap_err().code,
                    ResultCode::IoErr,
                    "{}",
                    successful_events[index]
                );
                if index
                    <= successful_events
                        .iter()
                        .position(|e| e == "db:sync")
                        .unwrap()
                {
                    assert_eq!(memory.file_bytes("db-journal").unwrap(), journal);
                }
            } else {
                result.unwrap();
                successful_events = io.borrow().events.clone();
                let position =
                    |name: &str| successful_events.iter().position(|e| e == name).unwrap();
                assert!(position("db-journal:sync") < position("mj:exists"));
                assert!(position("db:sync") < position("db-journal:delete"));
                if !committed {
                    assert!(position("db-journal:sync-dir") < position("mj:delete"));
                    assert!(!memory.exists("mj").unwrap());
                } else {
                    assert_eq!(memory.file_bytes("db").unwrap(), db);
                }
            }
        }
    }
}

#[test]
fn recovery_partial_page_length_matches_pager_truncate() {
    // O2 pager_truncate leaves a deficit below one page untouched, extends a
    // deficit of at least one page, and shrinks any surplus. A restored final
    // page can subsequently extend the partial file to the full target size.
    for ps in [512, 4096, 65536] {
        for len in [
            ps - 1,
            ps,
            ps + 1,
            2 * ps - 100,
            2 * ps - 1,
            2 * ps,
            2 * ps + 1,
            3 * ps,
        ] {
            for nrec in [0, 1, u32::MAX] {
                let memory = MemoryVfs::new();
                let mut p = TxnPager::open(memory.clone(), "db", true, ps, 0, 1).unwrap();
                let db = recovery_image(ps, 3)[..len].to_vec();
                memory.set_file_bytes("db", db.clone());
                memory.set_file_bytes("db-journal", recovery_journal(ps, 512, nrec));
                p.recover().unwrap();
                let mut expected = db;
                if len > 2 * ps || len <= ps {
                    expected.resize(2 * ps, 0);
                }
                if nrec != 0 {
                    expected.resize(2 * ps, 0);
                    expected[ps..].fill(0x5a);
                }
                let actual = memory.file_bytes("db").unwrap();
                assert_eq!(
                    actual.len(),
                    expected.len(),
                    "ps={ps} len={len} nrec={nrec}"
                );
                assert_eq!(actual, expected);
                assert!(!memory.exists("db-journal").unwrap());
            }
        }
    }
}

#[test]
fn recovery_huge_original_count_returns_full_and_preserves_journal() {
    // The analogous O2 file-size limit returns an I/O failure without deleting
    // the journal. MemoryVfs reports FULL; the u32 count must not wrap on wasm.
    let memory = MemoryVfs::with_max_file_size(4096);
    let mut p = TxnPager::open(memory.clone(), "db", true, 512, 0, 1).unwrap();
    let db = recovery_image(512, 2);
    memory.set_file_bytes("db", db.clone());
    let mut journal = recovery_journal(65536, 512, u32::MAX);
    set_u32(&mut journal, 16, u32::MAX);
    memory.set_file_bytes("db-journal", journal.clone());
    assert_eq!(p.recover().unwrap_err().code, ResultCode::Full);
    assert_eq!(memory.file_bytes("db").unwrap(), db);
    assert_eq!(memory.file_bytes("db-journal").unwrap(), journal);
}

#[test]
fn recovery_short_super_reads_are_io_errors() {
    // readSuperJournal/pager_delsuper propagate SQLITE_IOERR_SHORT_READ,
    // including a file shortened after the size lookup, not CORRUPT.
    for (path, len) in [
        ("db-journal", 16),
        ("db-journal", 2),
        ("mj", 2),
        ("j", 16),
        ("j", 5),
    ] {
        let memory = MemoryVfs::new();
        let io = Rc::new(RefCell::new(RecoveryIo::default()));
        let mut p = TxnPager::open(
            RecoveryVfs {
                memory: memory.clone(),
                io: io.clone(),
            },
            "db",
            true,
            512,
            0,
            1,
        )
        .unwrap();
        let mut journal = recovery_journal(512, 512, 1);
        recovery_super_pointer(&mut journal, b"mj", true);
        let mut child = vec![0; 512];
        recovery_super_pointer(&mut child, b"other", true);
        memory.set_file_bytes("db", recovery_image(512, 4));
        memory.set_file_bytes("db-journal", journal);
        memory.set_file_bytes("mj", b"j\0".to_vec());
        memory.set_file_bytes("j", child);
        io.borrow_mut().short_read = Some((path.to_owned(), len));
        assert_eq!(
            p.recover().unwrap_err().code,
            ResultCode::IoErr,
            "{path}, {len}"
        );
        assert_eq!(memory.exists("db-journal").unwrap(), path == "db-journal");
        assert!(memory.exists("mj").unwrap());
    }
}

#[test]
fn recovery_super_allocation_has_sqlites_size_ceiling() {
    // O2 rejects these sparse super-journal lengths with NOMEM before reading
    // their contents (sqlite3Malloc:30195; pager_delsuper:59256). Use metadata
    // injection so the test never materializes a multi-gigabyte file.
    for size in [2_147_483_391 - 519 + 1, 1 << 40, u64::MAX] {
        let memory = MemoryVfs::new();
        let io = Rc::new(RefCell::new(RecoveryIo::default()));
        let p = TxnPager::open(
            RecoveryVfs {
                memory: memory.clone(),
                io: io.clone(),
            },
            "db",
            true,
            512,
            0,
            1,
        )
        .unwrap();
        memory.set_file_bytes("mj", b"j\0".to_vec());
        *io.borrow_mut() = RecoveryIo {
            super_size: Some(size),
            ..RecoveryIo::default()
        };
        assert_eq!(
            p.delete_super_journal("mj").unwrap_err().code,
            ResultCode::NoMem
        );
        assert!(!io.borrow().events.iter().any(|event| event == "mj:read"));
        assert!(memory.exists("mj").unwrap());
    }
}

#[test]
fn recovery_treats_failed_lookups_of_journal_named_files_as_absent() {
    // unixAccess (sqlite3.c:44544-44566) never fails: a super-journal or
    // child name that cannot be looked up does not exist. A failed lookup of
    // the super-journal therefore means "committed" (pager_playback skips the
    // playback, deletes the journal, keeps the super-journal); a failed lookup
    // of a child in pager_delsuper means no child points back, so the
    // super-journal is deleted after the playback.
    let run = |fail_on: Option<&str>| {
        let memory = MemoryVfs::new();
        let io = Rc::new(RefCell::new(RecoveryIo::default()));
        let mut p = TxnPager::open(
            RecoveryVfs {
                memory: memory.clone(),
                io: io.clone(),
            },
            "db",
            true,
            512,
            0,
            1,
        )
        .unwrap();
        let mut journal = recovery_journal(512, 512, 1);
        recovery_super_pointer(&mut journal, b"mj", true);
        memory.set_file_bytes("db", recovery_image(512, 4));
        memory.set_file_bytes("db-journal", journal);
        memory.set_file_bytes("mj", b"j\0".to_vec());
        let mut child = vec![0; 512];
        recovery_super_pointer(&mut child, b"mj", true);
        memory.set_file_bytes("j", child);
        let fail = fail_on.map(|event| {
            *io.borrow_mut() = RecoveryIo::default();
            let probe = MemoryVfs::new();
            let mut q = TxnPager::open(
                RecoveryVfs {
                    memory: probe.clone(),
                    io: io.clone(),
                },
                "db",
                true,
                512,
                0,
                1,
            )
            .unwrap();
            for name in ["db", "db-journal", "mj", "j"] {
                probe.set_file_bytes(name, memory.file_bytes(name).unwrap());
            }
            io.borrow_mut().events.clear();
            q.recover().unwrap();
            let events = io.borrow().events.clone();
            events.iter().position(|e| e == event).unwrap()
        });
        *io.borrow_mut() = RecoveryIo {
            fail,
            ..RecoveryIo::default()
        };
        p.recover().unwrap();
        memory
    };
    let original = recovery_image(512, 4);
    let normal = run(None);
    let played = normal.file_bytes("db").unwrap();
    assert_ne!(played, original);
    assert!(!normal.exists("db-journal").unwrap());
    assert!(normal.exists("mj").unwrap(), "child j still names mj");

    let super_lookup = run(Some("mj:exists"));
    assert_eq!(super_lookup.file_bytes("db").unwrap(), original);
    assert!(!super_lookup.exists("db-journal").unwrap());
    assert!(super_lookup.exists("mj").unwrap());

    let child_lookup = run(Some("j:exists"));
    assert_eq!(child_lookup.file_bytes("db").unwrap(), played);
    assert!(!child_lookup.exists("db-journal").unwrap());
    assert!(!child_lookup.exists("mj").unwrap());
}
