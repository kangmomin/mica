//! SQLite table and index B-trees with stable roots and logical cursors.
//!
//! Mutations descend through pages and split, merge or redistribute only the
//! affected nodes. Cursors retain logical bookmarks and re-seek after changes;
//! decoded records are never cached for an entire tree.
//!
//! `page_stats` reports the actual unused byte count. SQLite 3.45.1's dbstat
//! reads an empty 65536-byte page's content-offset sentinel as zero and reports
//! a negative count (sqlite3.c:222065), which the frozen `PageStat::unused: u32`
//! cannot represent. Other page statistics follow dbstat's physical accounting.
use crate::btree::{Btree, Diagnostics, KeySpec, Meta, PageStat, SeekOp, TreeKind};
use crate::pager::{Pager, Pgno, SavepointId, TxnState};
use crate::record;
use crate::txn_pager::{corrupt, misuse, pending_byte_page, set_u32, u32_at};
use mica_types::{Result, ResultCode, Value};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;

mod cursor;
mod incremental;
mod leaf;
mod page;
mod view;
use cursor::{Cache, Path, TrackedPager};
use incremental::Probe;
use view::CellRef;

#[derive(Clone)]
struct Entry {
    rowid: i64,
    key: Vec<Value>,
    payload: Rc<[u8]>,
    // Unpadded cell body, excluding an interior cell's left-child pointer.
    body: Rc<[u8]>,
    overflow: Rc<[Pgno]>,
}
#[derive(Clone, Default)]
struct Data {
    entries: Vec<Entry>,
    pages: Vec<Pgno>,
}
#[derive(Default)]
struct Identity {
    spec: RefCell<Option<KeySpec>>,
}
#[derive(Clone)]
struct Tree {
    id: Rc<Identity>,
    kind: TreeKind,
}
// None is a tombstone: a freed root must not be mistaken for another page type.
type Trees = BTreeMap<Pgno, Option<Tree>>;

#[derive(Clone)]
struct Bookmark {
    rowid: i64,
    key: Vec<Value>,
}

/// Logical cursor tied to its database, transaction and tree instance. Cloning
/// it copies its bookmark and a physical path validated by the pager generation.
#[derive(Clone)]
pub struct PagedCursor {
    database: Rc<()>,
    transaction: Rc<()>,
    root: Pgno,
    tree: Rc<Identity>,
    spec: Option<KeySpec>,
    bookmark: Option<Bookmark>,
    cache: Option<Cache>,
}

/// Page-format implementation of [`Btree`] over any [`Pager`].
/// Call `index_cursor` with the engine's KeySpec before checking index order.
pub struct PagedBtree<P: Pager> {
    pager: TrackedPager<P>,
    database: Rc<()>,
    transaction: Rc<()>,
    base: Trees,
    trees: Trees,
    savepoints: Vec<(SavepointId, Trees)>,
}
impl<P: Pager> PagedBtree<P> {
    /// Wraps a pager. Existing trees are discovered on first use; page 1 is the
    /// implicit `sqlite_schema` table, including in a zero-length database.
    pub fn new(pager: P) -> Self {
        Self {
            pager: TrackedPager::new(pager),
            database: Rc::new(()),
            transaction: Rc::new(()),
            base: BTreeMap::new(),
            trees: BTreeMap::new(),
            savepoints: Vec::new(),
        }
    }
    /// Returns the pager with the current transaction and all page changes intact.
    pub fn into_pager(self) -> P {
        self.pager.inner
    }
    /// Rolls back the current transaction, reopens the pager through `open`, and
    /// preserves the session's first KeySpec bindings. The closure must close the
    /// old pager and open the same database. Old cursors remain invalid.
    /// A fresh `new` session instead obtains KeySpecs from the engine's catalog.
    pub fn reopen_with(mut self, open: impl FnOnce(P) -> Result<P>) -> Result<Self> {
        self.rollback()?;
        let pager = open(self.pager.inner)?;
        Ok(Self {
            pager: TrackedPager::new(pager),
            database: self.database,
            transaction: Rc::new(()),
            trees: self.base.clone(),
            base: self.base,
            savepoints: Vec::new(),
        })
    }
    fn require_txn(&self) -> Result<()> {
        if self.pager.txn_state() == TxnState::None {
            Err(misuse("no transaction"))
        } else {
            Ok(())
        }
    }
    fn require_write(&self) -> Result<()> {
        if self.pager.txn_state() != TxnState::Write {
            Err(misuse("no write transaction"))
        } else {
            Ok(())
        }
    }
    fn tree(&mut self, root: Pgno) -> Result<Tree> {
        self.require_txn()?;
        if let Some(slot) = self.trees.get(&root) {
            return slot.clone().ok_or_else(|| misuse("no such tree"));
        }
        let count = self.pager.page_count()?;
        if root == 0 || (root > count && !(root == 1 && count == 0)) {
            return Err(misuse("no such tree"));
        }
        let kind = if count == 0 {
            TreeKind::Table
        } else {
            self.page_kind(root)?
        };
        if count != 0 {
            let page = self.read_page(root, kind)?;
            page.validate_position(true)?;
            // Validate the root's local records, without traversing the tree.
            if page.leaf || kind == TreeKind::Index {
                for slot in 0..page.n {
                    let cell = page.cell(slot)?;
                    let payload = self.cell_payload(cell.body, kind, &mut Vec::new())?;
                    if kind == TreeKind::Index {
                        Self::decode_index(&payload)?;
                    }
                }
            }
        }
        let tree = Tree {
            id: Rc::new(Identity::default()),
            kind,
        };
        // A lazily discovered pre-existing root predates all current savepoints.
        self.base.entry(root).or_insert_with(|| Some(tree.clone()));
        for (_, snapshot) in &mut self.savepoints {
            snapshot.entry(root).or_insert_with(|| Some(tree.clone()));
        }
        self.trees.insert(root, Some(tree.clone()));
        Ok(tree)
    }
    fn checked(&mut self, c: &PagedCursor) -> Result<Tree> {
        self.require_txn()?;
        if !Rc::ptr_eq(&self.database, &c.database)
            || !Rc::ptr_eq(&self.transaction, &c.transaction)
        {
            return Err(misuse("cursor belongs to another database or transaction"));
        }
        let tree = self
            .trees
            .get(&c.root)
            .and_then(Option::as_ref)
            .ok_or_else(|| misuse("cursor on a dropped tree"))?;
        if !Rc::ptr_eq(&tree.id, &c.tree) {
            return Err(misuse("cursor on a replaced tree"));
        }
        Ok(tree.clone())
    }
    fn cursor(&mut self, root: Pgno, kind: TreeKind, spec: Option<KeySpec>) -> Result<PagedCursor> {
        let tree = self.tree(root)?;
        if tree.kind != kind {
            return Err(misuse("cursor kind does not match tree"));
        }
        if let Some(spec) = &spec {
            let mut stored = tree.id.spec.borrow_mut();
            if stored.as_ref().is_some_and(|old| old != spec) {
                return Err(misuse("index KeySpec mismatch"));
            }
            *stored = Some(spec.clone());
        }
        Ok(PagedCursor {
            database: self.database.clone(),
            transaction: self.transaction.clone(),
            root,
            tree: tree.id,
            spec,
            bookmark: None,
            cache: None,
        })
    }
    /// Index key fields as stored: SQLite has no NaN, so a `Real(NaN)` becomes NULL.
    fn stored_key(key: &[Value]) -> Vec<Value> {
        key.iter()
            .map(|v| match v {
                Value::Real(n) if n.is_nan() => Value::Null,
                _ => v.clone(),
            })
            .collect()
    }
    fn probe<'a>(c: &'a PagedCursor, b: &'a Bookmark) -> Probe<'a> {
        match &c.spec {
            Some(spec) => Probe::Full(spec, b),
            None => Probe::Rowid(b.rowid),
        }
    }
    fn restore(&mut self, c: &mut PagedCursor, kind: TreeKind) -> Result<bool> {
        let Some(bookmark) = &c.bookmark else {
            return Ok(false);
        };
        if c.cache
            .as_ref()
            .is_none_or(|cache| !Rc::ptr_eq(&cache.generation, &self.pager.generation))
        {
            // Restoration must not overwrite the logical bookmark when the key is
            // absent: next/prev still seek strictly beyond that deleted key.
            let path = self.search(c.root, kind, &Self::probe(c, bookmark), SeekOp::Eq)?;
            c.cache = Some(Cache {
                generation: self.pager.generation.clone(),
                path,
                key: None,
            });
        }
        Ok(c.cache.as_ref().is_some_and(|cache| !cache.path.is_empty()))
    }
    fn current_cell<'a>(&mut self, c: &'a mut PagedCursor) -> Result<(TreeKind, CellRef<'a>)> {
        let tree = self.checked(c)?;
        if !self.restore(c, tree.kind)? {
            return Err(misuse("cursor is not positioned on an entry"));
        }
        let frame = c
            .cache
            .as_ref()
            .and_then(|cache| cache.path.last())
            .ok_or_else(|| misuse("cursor is not positioned on an entry"))?;
        Ok((tree.kind, frame.node.cell(frame.slot)?))
    }
    fn current_key<'a>(&mut self, c: &'a mut PagedCursor) -> Result<&'a Bookmark> {
        let tree = self.checked(c)?;
        if !self.restore(c, tree.kind)? {
            return Err(misuse("cursor is not positioned on an entry"));
        }
        if c.cache.as_ref().is_none_or(|cache| cache.key.is_none()) {
            let frame = c
                .cache
                .as_ref()
                .and_then(|cache| cache.path.last())
                .ok_or_else(|| misuse("cursor is not positioned on an entry"))?;
            let cell = frame.node.cell(frame.slot)?;
            let payload = self.cell_payload(cell.body, tree.kind, &mut Vec::new())?;
            let key = Self::decode_index(&payload)?;
            if let Some(cache) = &mut c.cache {
                cache.key = Some(key);
            }
        }
        c.cache
            .as_ref()
            .and_then(|cache| cache.key.as_ref())
            .ok_or_else(|| misuse("cursor is not positioned on an index entry"))
    }
    fn position_path(&mut self, c: &mut PagedCursor, path: Path, kind: TreeKind) -> Result<bool> {
        let bookmark = if let Some(frame) = path.last() {
            let cell = frame.node.cell(frame.slot)?;
            Some(if kind == TreeKind::Table {
                Bookmark {
                    rowid: cell.rowid,
                    key: Vec::new(),
                }
            } else {
                let payload = self.cell_payload(cell.body, kind, &mut Vec::new())?;
                Self::decode_index(&payload)?
            })
        } else {
            None
        };
        let key = if kind == TreeKind::Index {
            bookmark.clone()
        } else {
            None
        };
        c.bookmark = bookmark;
        c.cache = Some(Cache {
            generation: self.pager.generation.clone(),
            path,
            key,
        });
        Ok(c.bookmark.is_some())
    }
    fn step_cursor(&mut self, c: &mut PagedCursor, backwards: bool) -> Result<bool> {
        let tree = self.checked(c)?;
        let Some(bookmark) = &c.bookmark else {
            return Ok(false);
        };
        let path = match c.cache.take() {
            Some(mut cache)
                if Rc::ptr_eq(&cache.generation, &self.pager.generation)
                    && !cache.path.is_empty() =>
            {
                self.advance_path(&mut cache.path, tree.kind, backwards)?;
                cache.path
            }
            _ => self.search(
                c.root,
                tree.kind,
                &Self::probe(c, bookmark),
                if backwards { SeekOp::Lt } else { SeekOp::Gt },
            )?,
        };
        self.position_path(c, path, tree.kind)
    }
    fn edit(&mut self, change: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.require_write()?;
        let sp = self.pager.savepoint()?;
        if let Err(error) = change(self) {
            self.pager.rollback_to(sp)?;
            self.pager.release(sp)?;
            return Err(error);
        }
        self.pager.release(sp)
    }
    fn free_entry(&mut self, e: &Entry) -> Result<()> {
        for &pg in e.overflow.iter() {
            self.pager.free(pg)?;
        }
        Ok(())
    }
    fn check_order(entries: &[Entry], kind: TreeKind, spec: Option<&KeySpec>) -> Result<()> {
        if let Some(spec) = spec
            && entries.iter().any(|e| e.key.len() != spec.fields.len())
        {
            return Err(corrupt("index record arity does not match KeySpec"));
        }
        for pair in entries.windows(2) {
            let order = match kind {
                TreeKind::Table => pair[0].rowid.cmp(&pair[1].rowid),
                TreeKind::Index => match spec {
                    Some(s) => {
                        s.compare_entries(&pair[0].key, pair[0].rowid, &pair[1].key, pair[1].rowid)
                    }
                    None => continue,
                },
            };
            if order != Ordering::Less {
                return Err(corrupt("B-tree keys out of order or duplicated"));
            }
        }
        Ok(())
    }
}

impl<P: Pager> Btree for PagedBtree<P> {
    type Cursor = PagedCursor;
    fn txn_state(&self) -> TxnState {
        self.pager.txn_state()
    }
    fn begin_read(&mut self) -> Result<()> {
        self.pager.begin_read()
    }
    fn begin_write(&mut self) -> Result<()> {
        self.pager.begin_write()?;
        if self.pager.page_count()? == 0 {
            let pg = self.pager.allocate()?;
            self.write_node(pg, TreeKind::Table, true, &[], &[])?;
        }
        Ok(())
    }
    fn commit(&mut self) -> Result<()> {
        self.pager.commit()?;
        self.base = self.trees.clone();
        self.savepoints.clear();
        self.transaction = Rc::new(());
        Ok(())
    }
    fn rollback(&mut self) -> Result<()> {
        self.pager.rollback()?;
        self.trees = self.base.clone();
        self.savepoints.clear();
        self.transaction = Rc::new(());
        Ok(())
    }
    fn savepoint(&mut self) -> Result<SavepointId> {
        let sp = self.pager.savepoint()?;
        self.savepoints.push((sp, self.trees.clone()));
        Ok(sp)
    }
    fn release(&mut self, sp: SavepointId) -> Result<()> {
        let i = self
            .savepoints
            .iter()
            .position(|(id, _)| *id == sp)
            .ok_or_else(|| misuse("unknown savepoint"))?;
        self.pager.release(sp)?;
        self.savepoints.truncate(i);
        Ok(())
    }
    fn rollback_to(&mut self, sp: SavepointId) -> Result<()> {
        let i = self
            .savepoints
            .iter()
            .position(|(id, _)| *id == sp)
            .ok_or_else(|| misuse("unknown savepoint"))?;
        self.pager.rollback_to(sp)?;
        self.trees = self.savepoints[i].1.clone();
        self.savepoints.truncate(i + 1);
        Ok(())
    }
    fn create_tree(&mut self, kind: TreeKind) -> Result<Pgno> {
        self.require_write()?;
        let sp = self.pager.savepoint()?;
        let result = self.pager.allocate().and_then(|root| {
            self.write_node(root, kind, true, &[], &[])?;
            Ok(root)
        });
        let root = match result {
            Ok(root) => root,
            Err(e) => {
                self.pager.rollback_to(sp)?;
                self.pager.release(sp)?;
                return Err(e);
            }
        };
        self.pager.release(sp)?;
        // A reused free page may contain a valid child node again after rollback.
        // Remember that it was not a root in older snapshots.
        self.base.entry(root).or_insert(None);
        for (_, snapshot) in &mut self.savepoints {
            snapshot.entry(root).or_insert(None);
        }
        self.trees.insert(
            root,
            Some(Tree {
                id: Rc::new(Identity::default()),
                kind,
            }),
        );
        Ok(root)
    }
    fn clear_tree(&mut self, root: Pgno) -> Result<()> {
        self.require_write()?;
        let tree = self.tree(root)?;
        let data = self
            .load(root, tree.kind, tree.id.spec.borrow().as_ref())?
            .0;
        self.edit(|this| {
            for e in &data.entries {
                this.free_entry(e)?;
            }
            for &pg in &data.pages {
                if pg != root {
                    this.pager.free(pg)?;
                }
            }
            this.write_node(root, tree.kind, true, &[], &[])
        })
    }
    fn drop_tree(&mut self, root: Pgno) -> Result<()> {
        self.require_write()?;
        if root == 1 {
            return Err(misuse("cannot drop sqlite_schema"));
        }
        let tree = self.tree(root)?;
        let data = self
            .load(root, tree.kind, tree.id.spec.borrow().as_ref())?
            .0;
        self.edit(|this| {
            for e in &data.entries {
                this.free_entry(e)?;
            }
            for &pg in &data.pages {
                this.pager.free(pg)?;
            }
            Ok(())
        })?;
        self.trees.insert(root, None);
        Ok(())
    }
    fn table_cursor(&mut self, root: Pgno) -> Result<PagedCursor> {
        self.cursor(root, TreeKind::Table, None)
    }
    fn index_cursor(&mut self, root: Pgno, spec: &KeySpec) -> Result<PagedCursor> {
        self.cursor(root, TreeKind::Index, Some(spec.clone()))
    }
    fn first(&mut self, c: &mut PagedCursor) -> Result<bool> {
        let tree = self.checked(c)?;
        let path = self.extreme(c.root, tree.kind, false)?;
        self.position_path(c, path, tree.kind)
    }
    fn last(&mut self, c: &mut PagedCursor) -> Result<bool> {
        let tree = self.checked(c)?;
        let path = self.extreme(c.root, tree.kind, true)?;
        self.position_path(c, path, tree.kind)
    }
    fn next(&mut self, c: &mut PagedCursor) -> Result<bool> {
        self.step_cursor(c, false)
    }
    fn prev(&mut self, c: &mut PagedCursor) -> Result<bool> {
        self.step_cursor(c, true)
    }
    fn seek_rowid(&mut self, c: &mut PagedCursor, rowid: i64, op: SeekOp) -> Result<bool> {
        let tree = self.checked(c)?;
        if c.spec.is_some() {
            return Err(misuse("rowid seek on index"));
        }
        let cell = self.search(c.root, tree.kind, &Probe::Rowid(rowid), op)?;
        self.position_path(c, cell, tree.kind)
    }
    fn seek_index(&mut self, c: &mut PagedCursor, prefix: &[Value], op: SeekOp) -> Result<bool> {
        let tree = self.checked(c)?;
        let spec = c
            .spec
            .as_ref()
            .ok_or_else(|| misuse("index seek on table"))?;
        if prefix.len() > spec.fields.len() {
            return Err(misuse("index prefix too long"));
        }
        let cell = self.search(c.root, tree.kind, &Probe::Prefix(spec, prefix), op)?;
        self.position_path(c, cell, tree.kind)
    }
    fn seek_index_entry(&mut self, c: &mut PagedCursor, key: &[Value], rowid: i64) -> Result<bool> {
        let tree = self.checked(c)?;
        let spec = c
            .spec
            .as_ref()
            .ok_or_else(|| misuse("index seek on table"))?;
        if key.len() != spec.fields.len() {
            return Err(misuse("index key arity mismatch"));
        }
        let bookmark = Bookmark {
            rowid,
            key: Self::stored_key(key),
        };
        let cell = self.search(c.root, tree.kind, &Probe::Full(spec, &bookmark), SeekOp::Eq)?;
        self.position_path(c, cell, tree.kind)
    }
    fn is_valid(&mut self, c: &mut PagedCursor) -> Result<bool> {
        let tree = self.checked(c)?;
        self.restore(c, tree.kind)
    }
    fn rowid(&mut self, c: &mut PagedCursor) -> Result<i64> {
        if c.spec.is_some() {
            return Ok(self.current_key(c)?.rowid);
        }
        Ok(self.current_cell(c)?.1.rowid)
    }
    fn payload(&mut self, c: &mut PagedCursor, out: &mut Vec<u8>) -> Result<()> {
        if c.spec.is_some() {
            self.checked(c)?;
            return Err(misuse("payload on index"));
        }
        let (kind, cell) = self.current_cell(c)?;
        let payload = self.cell_payload(cell.body, kind, &mut Vec::new())?;
        out.clear();
        out.extend_from_slice(&payload);
        Ok(())
    }
    fn index_key(&mut self, c: &mut PagedCursor, out: &mut Vec<Value>) -> Result<()> {
        if c.spec.is_none() {
            self.checked(c)?;
            return Err(misuse("index key on table"));
        }
        let entry = self.current_key(c)?;
        out.clear();
        out.extend_from_slice(&entry.key);
        Ok(())
    }
    fn table_insert(&mut self, c: &mut PagedCursor, rowid: i64, payload: &[u8]) -> Result<()> {
        self.require_write()?;
        self.checked(c)?;
        if c.spec.is_some() {
            return Err(misuse("table insert on index"));
        }
        self.edit(|this| {
            this.insert_cell(
                c.root,
                TreeKind::Table,
                &Probe::Rowid(rowid),
                rowid,
                Vec::new(),
                payload,
            )
        })?;
        c.cache = None;
        c.bookmark = Some(Bookmark {
            rowid,
            key: Vec::new(),
        });
        Ok(())
    }
    fn index_insert(&mut self, c: &mut PagedCursor, key: &[Value], rowid: i64) -> Result<()> {
        self.require_write()?;
        self.checked(c)?;
        let spec = c
            .spec
            .clone()
            .ok_or_else(|| misuse("index insert on table"))?;
        if key.len() != spec.fields.len() {
            return Err(misuse("index key arity mismatch"));
        }
        let key = Self::stored_key(key);
        let mut fields = key.clone();
        fields.push(Value::Integer(rowid));
        let mut payload = Vec::new();
        record::encode(&fields, self.meta(Meta::SchemaFormat)?, &mut payload);
        let bookmark = Bookmark {
            rowid,
            key: key.clone(),
        };
        self.edit(|this| {
            this.insert_cell(
                c.root,
                TreeKind::Index,
                &Probe::Full(&spec, &bookmark),
                rowid,
                key.clone(),
                &payload,
            )
        })?;
        c.cache = None;
        c.bookmark = Some(Bookmark { rowid, key });
        Ok(())
    }
    fn delete(&mut self, c: &mut PagedCursor) -> Result<()> {
        self.require_write()?;
        let tree = self.checked(c)?;
        let bookmark = c
            .bookmark
            .as_ref()
            .ok_or_else(|| misuse("unpositioned cursor"))?;
        self.edit(|this| this.delete_cell(c.root, tree.kind, &Self::probe(c, bookmark)))
    }
    fn max_rowid(&mut self, root: Pgno) -> Result<Option<i64>> {
        let tree = self.tree(root)?;
        if tree.kind != TreeKind::Table {
            return Err(misuse("max_rowid on index"));
        }
        if self.pager.page_count()? == 0 {
            return Ok(None);
        }
        let path = self.extreme(root, tree.kind, true)?;
        path.last()
            .map(|f| f.node.cell(f.slot).map(|c| c.rowid))
            .transpose()
    }
    fn meta(&mut self, field: Meta) -> Result<u32> {
        self.require_txn()?;
        if self.pager.page_count()? == 0 {
            return Ok(0);
        }
        u32_at(&self.pager.read(1)?, field.offset())
    }
    fn set_meta(&mut self, field: Meta, value: u32) -> Result<()> {
        self.require_write()?;
        let mut page = self.pager.read(1)?.to_vec();
        set_u32(&mut page, field.offset(), value);
        self.pager.write(1, &page)
    }
}

impl<P: Pager> Diagnostics for PagedBtree<P> {
    fn integrity_check(&mut self, roots: &[Pgno], max_errors: usize) -> Result<Vec<String>> {
        self.check_file(roots, max_errors)
    }
    fn page_stats(&mut self, root: Pgno) -> Result<Vec<PageStat>> {
        self.require_txn()?;
        if root == 1 && self.pager.page_count()? == 0 {
            return Ok(Vec::new());
        }
        let tree = self.tree(root)?;
        self.load(root, tree.kind, tree.id.spec.borrow().as_ref())
            .map(|(_, stats)| stats)
    }
}
