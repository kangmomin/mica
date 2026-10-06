use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use mica_types::{Error, Result, ResultCode, Value};

use super::misuse;
use crate::btree::{Btree, KeySpec, Meta, SeekOp, TreeKind};
use crate::pager::{Pgno, SavepointId, TxnState};

#[derive(Clone)]
enum Tree {
    Table(BTreeMap<i64, Rc<[u8]>>),
    /// Entries sorted by [`KeySpec::compare_entries`] under the [`KeySpec`] every cursor on this
    /// tree must use (recorded per tree identity in [`ModelBtree::specs`], outside the
    /// transactional state, so a rollback never forgets it).
    Index {
        entries: Vec<(Vec<Value>, i64)>,
    },
}

/// A tree instance: `id` distinguishes it from earlier trees that used the same root page.
#[derive(Clone)]
struct Slot {
    id: u64,
    tree: Tree,
}

#[derive(Clone)]
struct State {
    trees: BTreeMap<Pgno, Slot>,
    next_root: Pgno,
    meta: BTreeMap<Meta, u32>,
}

impl Default for State {
    fn default() -> Self {
        // Root page 1 is the (empty) sqlite_schema table of an empty database.
        State {
            trees: BTreeMap::from([(
                1,
                Slot {
                    id: 1,
                    tree: Tree::Table(BTreeMap::new()),
                },
            )]),
            next_root: 2,
            meta: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Key {
    Rowid(i64),
    Index(Vec<Value>, i64),
}

#[derive(Clone, Debug, PartialEq)]
enum Pos {
    /// Not positioned, or ran off an end.
    Eof,
    /// Bookmark; the cursor is valid iff the key still exists, otherwise it is between entries.
    At(Key),
}

/// Cursor of [`ModelBtree`].
#[derive(Clone, Debug)]
pub struct ModelCursor {
    /// The database (model instance) that opened the cursor.
    database: u64,
    root: Pgno,
    tree_id: u64,
    /// The ordering of an index cursor; `None` for table cursors.
    spec: Option<KeySpec>,
    txn: u64,
    pos: Pos,
}

/// Reference [`Btree`]: every tree is an ordered map; committed state is shared so
/// [`ModelBtree::reopen`] can simulate closing and reopening the database.
pub struct ModelBtree {
    /// Identity of the database: cursors of another database are rejected.
    database: u64,
    committed: Rc<RefCell<State>>,
    /// The [`KeySpec`] of every index tree a cursor has used, by tree identity.
    specs: Rc<RefCell<BTreeMap<u64, KeySpec>>>,
    state: TxnState,
    view: State,
    savepoints: Vec<(SavepointId, State)>,
    /// Never reset (not even by `reopen`), so an expired savepoint handle never names a new one.
    next_savepoint: u32,
    txn: u64,
    /// Identity of the next tree created; never rolled back, so identities are never reused.
    next_tree_id: u64,
}

static NEXT_DATABASE: AtomicU64 = AtomicU64::new(1);

impl Default for ModelBtree {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelBtree {
    /// Empty database.
    pub fn new() -> ModelBtree {
        ModelBtree {
            database: NEXT_DATABASE.fetch_add(1, AtomicOrdering::Relaxed),
            committed: Rc::new(RefCell::new(State::default())),
            specs: Rc::new(RefCell::new(BTreeMap::new())),
            state: TxnState::None,
            view: State::default(),
            savepoints: Vec::new(),
            next_savepoint: 0,
            txn: 0,
            next_tree_id: 2,
        }
    }

    /// A new handle over the same committed state (uncommitted changes of `self` are lost).
    pub fn reopen(&self) -> ModelBtree {
        ModelBtree {
            database: self.database,
            committed: Rc::clone(&self.committed),
            specs: Rc::clone(&self.specs),
            state: TxnState::None,
            view: State::default(),
            savepoints: Vec::new(),
            next_savepoint: self.next_savepoint,
            txn: self.txn + 1,
            next_tree_id: self.next_tree_id,
        }
    }

    fn require_txn(&self) -> Result<()> {
        if self.state == TxnState::None {
            Err(misuse("no transaction"))
        } else {
            Ok(())
        }
    }

    fn require_write(&self) -> Result<()> {
        if self.state == TxnState::Write {
            Ok(())
        } else {
            Err(misuse("no write transaction"))
        }
    }

    fn start(&mut self, state: TxnState) {
        self.view = self.committed.borrow().clone();
        self.state = state;
        self.txn += 1;
    }

    fn end(&mut self) {
        self.view = State::default();
        self.savepoints.clear();
        self.state = TxnState::None;
        self.txn += 1;
    }

    fn check_cursor(&mut self, cursor: &ModelCursor) -> Result<()> {
        self.require_txn()?;
        if cursor.database != self.database {
            return Err(misuse("cursor of another database"));
        }
        if cursor.txn != self.txn {
            return Err(misuse("cursor used outside the transaction that opened it"));
        }
        let slot = self
            .view
            .trees
            .get(&cursor.root)
            .filter(|slot| slot.id == cursor.tree_id)
            .ok_or_else(|| misuse("cursor on a dropped tree"))?;
        match (&slot.tree, &cursor.spec) {
            (Tree::Table(_), None) => Ok(()),
            (Tree::Index { .. }, Some(mine)) => {
                let mut specs = self.specs.borrow_mut();
                match specs.get(&cursor.tree_id) {
                    Some(stored) if stored != mine => {
                        Err(misuse("index used with a different KeySpec"))
                    }
                    Some(_) => Ok(()),
                    None => {
                        specs.insert(cursor.tree_id, mine.clone());
                        Ok(())
                    }
                }
            }
            _ => Err(misuse("cursor kind does not match the tree")),
        }
    }

    fn tree(&self, root: Pgno) -> Option<&Tree> {
        self.view.trees.get(&root).map(|slot| &slot.tree)
    }

    fn tree_mut(&mut self, root: Pgno) -> Option<&mut Tree> {
        self.view.trees.get_mut(&root).map(|slot| &mut slot.tree)
    }

    /// Smallest key strictly greater than `key` (`after == true`) or largest strictly smaller.
    fn neighbour(&self, cursor: &ModelCursor, key: &Key, after: bool) -> Option<Key> {
        match (self.tree(cursor.root)?, key, &cursor.spec) {
            (Tree::Table(map), Key::Rowid(rowid), _) => {
                let found = if after {
                    map.range((
                        std::ops::Bound::Excluded(*rowid),
                        std::ops::Bound::Unbounded,
                    ))
                    .next()
                } else {
                    map.range(..*rowid).next_back()
                };
                found.map(|(r, _)| Key::Rowid(*r))
            }
            (Tree::Index { entries, .. }, Key::Index(fields, rowid), Some(spec)) => {
                let split = entries.partition_point(|(f, r)| {
                    let ordering = spec.compare_entries(f, *r, fields, *rowid);
                    if after {
                        ordering != Ordering::Greater
                    } else {
                        ordering == Ordering::Less
                    }
                });
                if after {
                    entries.get(split).map(|(f, r)| Key::Index(f.clone(), *r))
                } else if split > 0 {
                    let (f, r) = &entries[split - 1];
                    Some(Key::Index(f.clone(), *r))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn exists(&self, cursor: &ModelCursor, key: &Key) -> bool {
        match (self.tree(cursor.root), key, &cursor.spec) {
            (Some(Tree::Table(map)), Key::Rowid(rowid), _) => map.contains_key(rowid),
            (Some(Tree::Index { entries, .. }), Key::Index(fields, rowid), Some(spec)) => entries
                .binary_search_by(|(f, r)| spec.compare_entries(f, *r, fields, *rowid))
                .is_ok(),
            _ => false,
        }
    }

    fn set(cursor: &mut ModelCursor, key: Option<Key>) -> bool {
        match key {
            Some(key) => {
                cursor.pos = Pos::At(key);
                true
            }
            None => {
                cursor.pos = Pos::Eof;
                false
            }
        }
    }

    fn current(&self, cursor: &ModelCursor) -> Result<Key> {
        match &cursor.pos {
            Pos::At(key) if self.exists(cursor, key) => Ok(key.clone()),
            _ => Err(misuse("cursor is not positioned on an entry")),
        }
    }
}

impl Btree for ModelBtree {
    type Cursor = ModelCursor;

    fn txn_state(&self) -> TxnState {
        self.state
    }

    fn begin_read(&mut self) -> Result<()> {
        if self.state == TxnState::None {
            self.start(TxnState::Read);
        }
        Ok(())
    }

    fn begin_write(&mut self) -> Result<()> {
        match self.state {
            TxnState::Write => Err(misuse("write transaction already open")),
            TxnState::None => {
                self.start(TxnState::Write);
                Ok(())
            }
            TxnState::Read => {
                self.state = TxnState::Write;
                Ok(())
            }
        }
    }

    fn commit(&mut self) -> Result<()> {
        self.require_txn()?;
        if self.state == TxnState::Write {
            *self.committed.borrow_mut() = self.view.clone();
        }
        self.end();
        Ok(())
    }

    fn rollback(&mut self) -> Result<()> {
        self.end();
        Ok(())
    }

    fn savepoint(&mut self) -> Result<SavepointId> {
        self.require_write()?;
        // Handles are never reused, not even across reopen, so the u32 space can run out: a
        // controlled error, not a wrap that would revive an expired handle (SR27a F6).
        self.next_savepoint = self
            .next_savepoint
            .checked_add(1)
            .ok_or_else(|| Error::new(ResultCode::Full, "savepoint handles exhausted"))?;
        let id = SavepointId(self.next_savepoint);
        self.savepoints.push((id, self.view.clone()));
        Ok(id)
    }

    fn release(&mut self, sp: SavepointId) -> Result<()> {
        self.require_write()?;
        let position = self
            .savepoints
            .iter()
            .position(|(id, _)| *id == sp)
            .ok_or_else(|| misuse("unknown savepoint"))?;
        self.savepoints.truncate(position);
        Ok(())
    }

    fn rollback_to(&mut self, sp: SavepointId) -> Result<()> {
        self.require_write()?;
        let position = self
            .savepoints
            .iter()
            .position(|(id, _)| *id == sp)
            .ok_or_else(|| misuse("unknown savepoint"))?;
        self.savepoints.truncate(position + 1);
        self.view = self.savepoints[position].1.clone();
        Ok(())
    }

    fn create_tree(&mut self, kind: TreeKind) -> Result<Pgno> {
        self.require_write()?;
        let root = self.view.next_root;
        // Root numbers are never reused, so the u32 space can run out: a controlled error, not a
        // wrap that would hand out page 0 and then put a new tree over the schema table at root 1.
        self.view.next_root = root
            .checked_add(1)
            .ok_or_else(|| Error::new(ResultCode::Full, "database is full"))?;
        let tree = match kind {
            TreeKind::Table => Tree::Table(BTreeMap::new()),
            TreeKind::Index => Tree::Index {
                entries: Vec::new(),
            },
        };
        let id = self.next_tree_id;
        self.next_tree_id += 1;
        self.view.trees.insert(root, Slot { id, tree });
        Ok(root)
    }

    fn clear_tree(&mut self, root: Pgno) -> Result<()> {
        self.require_write()?;
        match self.tree_mut(root) {
            Some(Tree::Table(map)) => map.clear(),
            Some(Tree::Index { entries, .. }) => entries.clear(),
            None => return Err(misuse("no such tree")),
        }
        Ok(())
    }

    fn drop_tree(&mut self, root: Pgno) -> Result<()> {
        self.require_write()?;
        if root == 1 {
            return Err(misuse("the schema table cannot be dropped"));
        }
        self.view
            .trees
            .remove(&root)
            .map(|_| ())
            .ok_or_else(|| misuse("no such tree"))
    }

    fn table_cursor(&mut self, root: Pgno) -> Result<ModelCursor> {
        self.require_txn()?;
        match self.view.trees.get(&root) {
            Some(Slot {
                id,
                tree: Tree::Table(_),
            }) => Ok(ModelCursor {
                database: self.database,
                root,
                tree_id: *id,
                spec: None,
                txn: self.txn,
                pos: Pos::Eof,
            }),
            _ => Err(misuse("no such table tree")),
        }
    }

    fn index_cursor(&mut self, root: Pgno, spec: &KeySpec) -> Result<ModelCursor> {
        self.require_txn()?;
        let cursor = match self.view.trees.get(&root) {
            Some(Slot {
                id,
                tree: Tree::Index { .. },
            }) => ModelCursor {
                database: self.database,
                root,
                tree_id: *id,
                spec: Some(spec.clone()),
                txn: self.txn,
                pos: Pos::Eof,
            },
            _ => return Err(misuse("no such index tree")),
        };
        self.check_cursor(&cursor)?;
        Ok(cursor)
    }

    fn first(&mut self, cursor: &mut ModelCursor) -> Result<bool> {
        self.check_cursor(cursor)?;
        let key = match self
            .tree(cursor.root)
            .ok_or_else(|| misuse("no such tree"))?
        {
            Tree::Table(map) => map.keys().next().map(|r| Key::Rowid(*r)),
            Tree::Index { entries, .. } => entries.first().map(|(f, r)| Key::Index(f.clone(), *r)),
        };
        Ok(Self::set(cursor, key))
    }

    fn last(&mut self, cursor: &mut ModelCursor) -> Result<bool> {
        self.check_cursor(cursor)?;
        let key = match self
            .tree(cursor.root)
            .ok_or_else(|| misuse("no such tree"))?
        {
            Tree::Table(map) => map.keys().next_back().map(|r| Key::Rowid(*r)),
            Tree::Index { entries, .. } => entries.last().map(|(f, r)| Key::Index(f.clone(), *r)),
        };
        Ok(Self::set(cursor, key))
    }

    fn next(&mut self, cursor: &mut ModelCursor) -> Result<bool> {
        self.check_cursor(cursor)?;
        let key = match &cursor.pos {
            Pos::Eof => return Ok(false),
            Pos::At(key) => self.neighbour(cursor, key, true),
        };
        Ok(Self::set(cursor, key))
    }

    fn prev(&mut self, cursor: &mut ModelCursor) -> Result<bool> {
        self.check_cursor(cursor)?;
        let key = match &cursor.pos {
            Pos::Eof => return Ok(false),
            Pos::At(key) => self.neighbour(cursor, key, false),
        };
        Ok(Self::set(cursor, key))
    }

    fn seek_rowid(&mut self, cursor: &mut ModelCursor, rowid: i64, op: SeekOp) -> Result<bool> {
        self.check_cursor(cursor)?;
        let Some(Tree::Table(map)) = self.tree(cursor.root) else {
            return Err(misuse("seek_rowid on an index cursor"));
        };
        use std::ops::Bound::{Excluded, Included, Unbounded};
        let found = match op {
            SeekOp::Eq => map.contains_key(&rowid).then_some(rowid),
            SeekOp::Ge => map
                .range((Included(rowid), Unbounded))
                .next()
                .map(|(r, _)| *r),
            SeekOp::Gt => map
                .range((Excluded(rowid), Unbounded))
                .next()
                .map(|(r, _)| *r),
            SeekOp::Le => map.range(..=rowid).next_back().map(|(r, _)| *r),
            SeekOp::Lt => map.range(..rowid).next_back().map(|(r, _)| *r),
        };
        Ok(Self::set(cursor, found.map(Key::Rowid)))
    }

    fn seek_index(
        &mut self,
        cursor: &mut ModelCursor,
        prefix: &[Value],
        op: SeekOp,
    ) -> Result<bool> {
        self.check_cursor(cursor)?;
        let (Some(Tree::Index { entries, .. }), Some(spec)) =
            (self.tree(cursor.root), &cursor.spec)
        else {
            return Err(misuse("seek_index on a table cursor"));
        };
        if prefix.len() > spec.fields.len() {
            return Err(misuse("seek prefix longer than the index key"));
        }
        let below =
            entries.partition_point(|(f, _)| spec.compare_prefix(f, prefix) == Ordering::Less);
        let not_above =
            entries.partition_point(|(f, _)| spec.compare_prefix(f, prefix) != Ordering::Greater);
        let index = match op {
            SeekOp::Ge => (below < entries.len()).then_some(below),
            SeekOp::Eq => (below < not_above).then_some(below),
            SeekOp::Gt => (not_above < entries.len()).then_some(not_above),
            SeekOp::Le => not_above.checked_sub(1),
            SeekOp::Lt => below.checked_sub(1),
        };
        let key = index.map(|i| Key::Index(entries[i].0.clone(), entries[i].1));
        Ok(Self::set(cursor, key))
    }

    fn seek_index_entry(
        &mut self,
        cursor: &mut ModelCursor,
        key: &[Value],
        rowid: i64,
    ) -> Result<bool> {
        self.check_cursor(cursor)?;
        let (Some(Tree::Index { entries, .. }), Some(spec)) =
            (self.tree(cursor.root), &cursor.spec)
        else {
            return Err(misuse("seek_index_entry on a table cursor"));
        };
        if key.len() != spec.fields.len() {
            return Err(misuse("index key has the wrong number of fields"));
        }
        let found = entries
            .binary_search_by(|(f, r)| spec.compare_entries(f, *r, key, rowid))
            .ok()
            .map(|i| Key::Index(entries[i].0.clone(), entries[i].1));
        Ok(Self::set(cursor, found))
    }

    fn is_valid(&mut self, cursor: &mut ModelCursor) -> Result<bool> {
        self.check_cursor(cursor)?;
        Ok(matches!(&cursor.pos, Pos::At(key) if self.exists(cursor, key)))
    }

    fn rowid(&mut self, cursor: &mut ModelCursor) -> Result<i64> {
        self.check_cursor(cursor)?;
        match self.current(cursor)? {
            Key::Rowid(rowid) | Key::Index(_, rowid) => Ok(rowid),
        }
    }

    fn payload(&mut self, cursor: &mut ModelCursor, out: &mut Vec<u8>) -> Result<()> {
        self.check_cursor(cursor)?;
        let Key::Rowid(rowid) = self.current(cursor)? else {
            return Err(misuse("payload on an index cursor"));
        };
        let Some(Tree::Table(map)) = self.tree(cursor.root) else {
            return Err(misuse("payload on an index cursor"));
        };
        out.clear();
        out.extend_from_slice(map.get(&rowid).ok_or_else(|| misuse("no current entry"))?);
        Ok(())
    }

    fn index_key(&mut self, cursor: &mut ModelCursor, out: &mut Vec<Value>) -> Result<()> {
        self.check_cursor(cursor)?;
        let Key::Index(fields, rowid) = self.current(cursor)? else {
            return Err(misuse("index_key on a table cursor"));
        };
        // Return the stored fields (which may differ in bytes from the bookmark under a collation).
        let (Some(Tree::Index { entries, .. }), Some(spec)) =
            (self.tree(cursor.root), &cursor.spec)
        else {
            return Err(misuse("index_key on a table cursor"));
        };
        let i = entries
            .binary_search_by(|(f, r)| spec.compare_entries(f, *r, &fields, rowid))
            .map_err(|_| misuse("cursor is not positioned on an entry"))?;
        out.clear();
        out.extend(entries[i].0.iter().cloned());
        Ok(())
    }

    fn table_insert(&mut self, cursor: &mut ModelCursor, rowid: i64, payload: &[u8]) -> Result<()> {
        self.require_write()?;
        self.check_cursor(cursor)?;
        let Some(Tree::Table(map)) = self.tree_mut(cursor.root) else {
            return Err(misuse("table_insert on an index cursor"));
        };
        map.insert(rowid, payload.into());
        cursor.pos = Pos::At(Key::Rowid(rowid));
        Ok(())
    }

    fn index_insert(&mut self, cursor: &mut ModelCursor, key: &[Value], rowid: i64) -> Result<()> {
        self.require_write()?;
        self.check_cursor(cursor)?;
        let Some(spec) = cursor.spec.clone() else {
            return Err(misuse("index_insert on a table cursor"));
        };
        let Some(Tree::Index { entries, .. }) = self.tree_mut(cursor.root) else {
            return Err(misuse("index_insert on a table cursor"));
        };
        if key.len() != spec.fields.len() {
            return Err(misuse("index key has the wrong number of fields"));
        }
        match entries.binary_search_by(|(f, r)| spec.compare_entries(f, *r, key, rowid)) {
            Ok(i) => entries[i] = (key.to_vec(), rowid),
            Err(i) => entries.insert(i, (key.to_vec(), rowid)),
        }
        cursor.pos = Pos::At(Key::Index(key.to_vec(), rowid));
        Ok(())
    }

    fn delete(&mut self, cursor: &mut ModelCursor) -> Result<()> {
        self.require_write()?;
        self.check_cursor(cursor)?;
        let key = self.current(cursor)?;
        let spec = cursor.spec.clone();
        match (self.tree_mut(cursor.root), &key, &spec) {
            (Some(Tree::Table(map)), Key::Rowid(rowid), _) => {
                map.remove(rowid);
            }
            (Some(Tree::Index { entries, .. }), Key::Index(fields, rowid), Some(spec)) => {
                if let Ok(i) =
                    entries.binary_search_by(|(f, r)| spec.compare_entries(f, *r, fields, *rowid))
                {
                    entries.remove(i);
                }
            }
            _ => return Err(misuse("cursor does not match its tree")),
        }
        Ok(())
    }

    fn max_rowid(&mut self, root: Pgno) -> Result<Option<i64>> {
        self.require_txn()?;
        match self.tree(root) {
            Some(Tree::Table(map)) => Ok(map.keys().next_back().copied()),
            _ => Err(misuse("no such table tree")),
        }
    }

    fn meta(&mut self, field: Meta) -> Result<u32> {
        self.require_txn()?;
        Ok(self.view.meta.get(&field).copied().unwrap_or(0))
    }

    fn set_meta(&mut self, field: Meta, value: u32) -> Result<()> {
        self.require_write()?;
        self.view.meta.insert(field, value);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn savepoint_handles_run_out_with_an_error() {
        let mut m = ModelBtree::new();
        m.next_savepoint = u32::MAX - 1;
        m.begin_write().unwrap();
        let sp = m.savepoint().unwrap();
        assert_eq!(sp, SavepointId(u32::MAX));
        m.release(sp).unwrap();
        assert_eq!(m.savepoint().unwrap_err().code, ResultCode::Full);
        assert_eq!(
            m.txn_state(),
            TxnState::Write,
            "the failed savepoint leaves the transaction"
        );
        assert_eq!(m.next_savepoint, u32::MAX, "no handle is reused");
    }

    #[test]
    fn root_pages_run_out_with_an_error() {
        let mut m = ModelBtree::new();
        m.committed.borrow_mut().next_root = u32::MAX - 1;
        m.begin_write().unwrap();
        assert_eq!(m.create_tree(TreeKind::Table).unwrap(), u32::MAX - 1);
        assert_eq!(
            m.create_tree(TreeKind::Index).unwrap_err().code,
            ResultCode::Full
        );
        assert_eq!(
            m.txn_state(),
            TxnState::Write,
            "the failed create leaves the transaction"
        );
        assert_eq!(m.view.trees.len(), 2, "no tree replaces another");
        assert!(
            matches!(m.tree(1), Some(Tree::Table(_))),
            "the schema table stays"
        );
    }
}
