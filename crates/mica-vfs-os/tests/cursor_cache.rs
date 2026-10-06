use mica_storage::btree::{Btree, Diagnostics, KeyField, KeySpec, Meta, SeekOp, TreeKind};
use mica_storage::model::{ModelBtree, ModelCursor};
use mica_storage::paged_btree::{PagedBtree, PagedCursor};
use mica_storage::pager::{PageRef, Pager, Pgno, SavepointId, TxnState};
use mica_storage::txn_pager::TxnPager;
use mica_storage::vfs::MemoryVfs;
use mica_types::{Collation, Result, ResultCode, Value};
use std::cell::Cell;
use std::rc::Rc;

struct CountingPager<P> {
    inner: P,
    reads: Rc<Cell<usize>>,
}
impl<P: Pager> Pager for CountingPager<P> {
    fn page_size(&self) -> usize {
        self.inner.page_size()
    }
    fn usable_size(&self) -> usize {
        self.inner.usable_size()
    }
    fn txn_state(&self) -> TxnState {
        self.inner.txn_state()
    }
    fn begin_read(&mut self) -> Result<()> {
        self.inner.begin_read()
    }
    fn begin_write(&mut self) -> Result<()> {
        self.inner.begin_write()
    }
    fn commit(&mut self) -> Result<()> {
        self.inner.commit()
    }
    fn rollback(&mut self) -> Result<()> {
        self.inner.rollback()
    }
    fn page_count(&mut self) -> Result<Pgno> {
        self.inner.page_count()
    }
    fn freelist_count(&mut self) -> Result<u32> {
        self.inner.freelist_count()
    }
    fn read(&mut self, pg: Pgno) -> Result<PageRef> {
        self.reads.set(self.reads.get() + 1);
        self.inner.read(pg)
    }
    fn write(&mut self, pg: Pgno, data: &[u8]) -> Result<()> {
        self.inner.write(pg, data)
    }
    fn allocate(&mut self) -> Result<Pgno> {
        self.inner.allocate()
    }
    fn free(&mut self, pg: Pgno) -> Result<()> {
        self.inner.free(pg)
    }
    fn savepoint(&mut self) -> Result<SavepointId> {
        self.inner.savepoint()
    }
    fn release(&mut self, sp: SavepointId) -> Result<()> {
        self.inner.release(sp)
    }
    fn rollback_to(&mut self, sp: SavepointId) -> Result<()> {
        self.inner.rollback_to(sp)
    }
}

fn spec(descending: bool) -> KeySpec {
    KeySpec {
        fields: vec![KeyField {
            collation: Collation::NoCase,
            descending,
        }],
    }
}

#[test]
fn scans_read_each_tree_page_once_and_reseek_after_insert() {
    let reads = Rc::new(Cell::new(0));
    let pager = CountingPager {
        inner: TxnPager::open(MemoryVfs::new(), "scan", true, 512, 0, 0).unwrap(),
        reads: reads.clone(),
    };
    let mut b = PagedBtree::new(pager);
    b.begin_write().unwrap();
    b.set_meta(Meta::SchemaFormat, 4).unwrap();
    for kind in [TreeKind::Table, TreeKind::Index] {
        let root = b.create_tree(kind).unwrap();
        let mut c = match kind {
            TreeKind::Table => b.table_cursor(root).unwrap(),
            TreeKind::Index => b.index_cursor(root, &spec(false)).unwrap(),
        };
        for id in 0..1500 {
            if kind == TreeKind::Table {
                b.table_insert(&mut c, id * 2, &[42; 50]).unwrap();
            } else {
                b.index_insert(&mut c, &[Value::Integer(id * 2)], id * 2)
                    .unwrap();
            }
        }
        let pages = b.page_stats(root).unwrap().len();
        for backwards in [false, true] {
            reads.set(0);
            let mut valid = if backwards {
                b.last(&mut c)
            } else {
                b.first(&mut c)
            }
            .unwrap();
            let mut n = 0;
            let mut payload = Vec::new();
            let mut key = Vec::new();
            while valid {
                let id = if backwards { 1499 - n } else { n } * 2;
                assert!(b.is_valid(&mut c).unwrap());
                assert_eq!(b.rowid(&mut c).unwrap(), id);
                if kind == TreeKind::Table {
                    b.payload(&mut c, &mut payload).unwrap();
                    assert_eq!(payload, [42; 50]);
                } else {
                    b.index_key(&mut c, &mut key).unwrap();
                    assert_eq!(key, [Value::Integer(id)]);
                }
                n += 1;
                valid = if backwards {
                    b.prev(&mut c)
                } else {
                    b.next(&mut c)
                }
                .unwrap();
            }
            assert_eq!(n, 1500);
            assert!(
                reads.get() <= pages + 2,
                "{kind:?}, backwards={backwards}: {} reads for {pages} pages",
                reads.get()
            );
        }
        assert!(b.first(&mut c).unwrap());
        let mut writer = c.clone();
        let mut seen = vec![b.rowid(&mut c).unwrap()];
        for id in [1, 501, 2999] {
            if kind == TreeKind::Table {
                b.table_insert(&mut writer, id, &[42; 50]).unwrap();
            } else {
                b.index_insert(&mut writer, &[Value::Integer(id)], id)
                    .unwrap();
            }
            assert!(b.next(&mut c).unwrap());
            seen.push(b.rowid(&mut c).unwrap());
        }
        while b.next(&mut c).unwrap() {
            seen.push(b.rowid(&mut c).unwrap());
        }
        let mut expected = (0..1500)
            .map(|id| id * 2)
            .chain([1, 501, 2999])
            .collect::<Vec<_>>();
        expected.sort_unstable();
        assert_eq!(seen, expected);
    }
}

fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}
fn code<T>(r: Result<T>) -> std::result::Result<T, ResultCode> {
    r.map_err(|e| e.code)
}

type Db = PagedBtree<TxnPager<MemoryVfs>>;
struct Pair {
    real: PagedCursor,
    model: ModelCursor,
    index: bool,
}
fn observe(b: &mut Db, m: &mut ModelBtree, p: &mut Pair) {
    assert_eq!(
        code(b.is_valid(&mut p.real)),
        code(m.is_valid(&mut p.model))
    );
    assert_eq!(code(b.rowid(&mut p.real)), code(m.rowid(&mut p.model)));
    if p.index {
        let (mut a, mut z) = (vec![Value::Null], vec![Value::Null]);
        assert_eq!(
            code(b.index_key(&mut p.real, &mut a)),
            code(m.index_key(&mut p.model, &mut z))
        );
        assert_eq!(a, z);
    } else {
        let (mut a, mut z) = (vec![255], vec![255]);
        assert_eq!(
            code(b.payload(&mut p.real, &mut a)),
            code(m.payload(&mut p.model, &mut z))
        );
        assert_eq!(a, z);
    }
}
fn open_pair(
    b: &mut Db,
    m: &mut ModelBtree,
    root: (Pgno, Pgno),
    index: bool,
    descending: bool,
) -> Pair {
    Pair {
        real: if index {
            b.index_cursor(root.0, &spec(descending))
        } else {
            b.table_cursor(root.0)
        }
        .unwrap(),
        model: if index {
            m.index_cursor(root.1, &spec(descending))
        } else {
            m.table_cursor(root.1)
        }
        .unwrap(),
        index,
    }
}
fn insert(b: &mut Db, m: &mut ModelBtree, p: &mut Pair, id: i64, step: usize) {
    if p.index {
        let text = format!(
            "{}{:04}{}",
            if step.is_multiple_of(2) { "KEY" } else { "key" },
            id,
            "x".repeat(if id % 13 == 0 { 700 } else { 10 })
        );
        let key = [Value::text(&text)];
        b.index_insert(&mut p.real, &key, id).unwrap();
        m.index_insert(&mut p.model, &key, id).unwrap();
    } else {
        let len = [0, 1, 50, 103, 477, 1000][step % 6];
        let payload = vec![step as u8; len];
        b.table_insert(&mut p.real, id, &payload).unwrap();
        m.table_insert(&mut p.model, id, &payload).unwrap();
    }
}

#[test]
fn seeded_cursors_match_model_across_mutations_and_savepoints() {
    for seed in [7, 42, 0x5eed] {
        let mut rng = seed;
        let mut b =
            PagedBtree::new(TxnPager::open(MemoryVfs::new(), "random", true, 512, 0, 0).unwrap());
        let mut m = ModelBtree::new();
        b.begin_write().unwrap();
        m.begin_write().unwrap();
        let mut roots = Vec::new();
        for tree in 0..4 {
            let kind = if tree % 2 == 0 {
                TreeKind::Table
            } else {
                TreeKind::Index
            };
            let root = (b.create_tree(kind).unwrap(), m.create_tree(kind).unwrap());
            let mut p = open_pair(&mut b, &mut m, root, tree % 2 != 0, tree == 3);
            for id in 0..180 {
                insert(&mut b, &mut m, &mut p, id * 2, id as usize);
            }
            roots.push(root);
        }
        b.commit().unwrap();
        m.commit().unwrap();
        b.begin_write().unwrap();
        m.begin_write().unwrap();
        let mut readers = Vec::new();
        let mut writers = Vec::new();
        for (i, &root) in roots.iter().enumerate() {
            for _ in 0..3 {
                let mut p = open_pair(&mut b, &mut m, root, i % 2 != 0, i == 3);
                assert_eq!(
                    b.first(&mut p.real).unwrap(),
                    m.first(&mut p.model).unwrap()
                );
                readers.push(p);
            }
            writers.push(open_pair(&mut b, &mut m, root, i % 2 != 0, i == 3));
        }
        let mut frames = Vec::new();
        for step in 0..1200 {
            let tree = (random(&mut rng) % 4) as usize;
            let cursor = (random(&mut rng) % readers.len() as u64) as usize;
            let id = (random(&mut rng) % 400) as i64;
            match random(&mut rng) % 20 {
                0..=7 => insert(&mut b, &mut m, &mut writers[tree], id, step),
                8..=10 => {
                    let p = &mut readers[cursor];
                    assert_eq!(code(b.delete(&mut p.real)), code(m.delete(&mut p.model)));
                }
                11 => {
                    frames.push((b.savepoint().unwrap(), m.savepoint().unwrap()));
                }
                12 if !frames.is_empty() => {
                    let i = random(&mut rng) as usize % frames.len();
                    b.rollback_to(frames[i].0).unwrap();
                    m.rollback_to(frames[i].1).unwrap();
                    frames.truncate(i + 1);
                }
                13 if !frames.is_empty() => {
                    let i = random(&mut rng) as usize % frames.len();
                    b.release(frames[i].0).unwrap();
                    m.release(frames[i].1).unwrap();
                    frames.truncate(i);
                }
                14 => {
                    b.begin_read().unwrap();
                    m.begin_read().unwrap();
                }
                15 => {
                    if step % 2 == 0 {
                        b.commit().unwrap();
                        m.commit().unwrap();
                    } else {
                        b.rollback().unwrap();
                        m.rollback().unwrap();
                    }
                    b.begin_write().unwrap();
                    m.begin_write().unwrap();
                    for p in &mut readers {
                        observe(&mut b, &mut m, p);
                    }
                    for (i, &root) in roots.iter().enumerate() {
                        for j in 0..3 {
                            readers[i * 3 + j] =
                                open_pair(&mut b, &mut m, root, i % 2 != 0, i == 3);
                        }
                        writers[i] = open_pair(&mut b, &mut m, root, i % 2 != 0, i == 3);
                    }
                    frames.clear();
                }
                16 => {
                    let p = &mut readers[cursor];
                    assert_eq!(
                        b.first(&mut p.real).unwrap(),
                        m.first(&mut p.model).unwrap()
                    );
                }
                17 => {
                    let p = &mut readers[cursor];
                    assert_eq!(b.last(&mut p.real).unwrap(), m.last(&mut p.model).unwrap());
                }
                _ => {
                    let p = &mut readers[cursor];
                    let op = [SeekOp::Eq, SeekOp::Ge, SeekOp::Gt, SeekOp::Le, SeekOp::Lt][step % 5];
                    if p.index {
                        let key = [Value::text(&format!("key{id:04}"))];
                        assert_eq!(
                            b.seek_index(&mut p.real, &key, op).unwrap(),
                            m.seek_index(&mut p.model, &key, op).unwrap()
                        );
                    } else {
                        assert_eq!(
                            b.seek_rowid(&mut p.real, id, op).unwrap(),
                            m.seek_rowid(&mut p.model, id, op).unwrap()
                        );
                    }
                }
            }
            // All persistent cursors are observed after every operation, even mutations
            // through a different cursor or tree. Advance one to test both cached and reseek paths.
            for p in &mut readers {
                observe(&mut b, &mut m, p);
            }
            let p = &mut readers[cursor];
            if step % 2 == 0 {
                assert_eq!(b.next(&mut p.real).unwrap(), m.next(&mut p.model).unwrap());
            } else {
                assert_eq!(b.prev(&mut p.real).unwrap(), m.prev(&mut p.model).unwrap());
            }
            observe(&mut b, &mut m, p);
        }
        for (i, &root) in roots.iter().enumerate() {
            let mut p = open_pair(&mut b, &mut m, root, i % 2 != 0, i == 3);
            let mut valid = b.first(&mut p.real).unwrap();
            assert_eq!(valid, m.first(&mut p.model).unwrap());
            while valid {
                observe(&mut b, &mut m, &mut p);
                valid = b.next(&mut p.real).unwrap();
                assert_eq!(valid, m.next(&mut p.model).unwrap());
            }
        }
        assert!(
            b.integrity_check(&roots.iter().map(|r| r.0).collect::<Vec<_>>(), 10)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn no_op_inserts_reposition_and_collation_replacements_refresh_keys() {
    let mut b = PagedBtree::new(TxnPager::open(MemoryVfs::new(), "noop", true, 512, 0, 0).unwrap());
    b.begin_write().unwrap();
    let root = b.create_tree(TreeKind::Table).unwrap();
    let mut c = b.table_cursor(root).unwrap();
    for id in [1, 2] {
        b.table_insert(&mut c, id, b"same").unwrap();
    }
    b.first(&mut c).unwrap();
    assert_eq!(b.rowid(&mut c).unwrap(), 1);
    b.table_insert(&mut c, 2, b"same").unwrap();
    assert_eq!(b.rowid(&mut c).unwrap(), 2);
    assert!(!b.next(&mut c).unwrap());
    let root = b.create_tree(TreeKind::Index).unwrap();
    let mut c = b.index_cursor(root, &spec(false)).unwrap();
    for id in [1, 2] {
        b.index_insert(&mut c, &[Value::text("key")], id).unwrap();
    }
    b.first(&mut c).unwrap();
    assert_eq!(b.rowid(&mut c).unwrap(), 1);
    b.index_insert(&mut c, &[Value::text("key")], 2).unwrap();
    assert_eq!(b.rowid(&mut c).unwrap(), 2);
    let mut reader = c.clone();
    let mut key = Vec::new();
    b.index_key(&mut reader, &mut key).unwrap();
    b.index_insert(&mut c, &[Value::text("KEY")], 2).unwrap();
    b.index_key(&mut reader, &mut key).unwrap();
    assert_eq!(key, [Value::text("KEY")]);
    b.delete(&mut c).unwrap();
    assert!(!b.is_valid(&mut reader).unwrap());
    assert!(b.prev(&mut reader).unwrap());
    assert_eq!(b.rowid(&mut reader).unwrap(), 1);
}
