//! Negative controls for the contract suites: deliberately faulty implementations, each of which
//! the suites must reject. A suite that passes a mutant is too weak to certify real code.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use mica_types::{Collation, Error, Result, ResultCode, Value};

use super::{btree, pager};
use crate::btree::{Btree, KeyField, KeySpec, Meta, SeekOp, TreeKind};
use crate::model::misuse;
use crate::pager::{PageRef, Pager, Pgno, SavepointId, TxnState};

use btree_model::{ModelBtree, ModelCursor};
use pager_model::ModelPager;

// Compile private test-only copies so faults can change exactly one model invariant without
// adding mutation hooks to the production models or reimplementing their other checks.
#[allow(unreachable_pub)]
mod btree_model {
    impl ModelBtree {
        pub(super) fn bookmark_rowid(&mut self, c: &ModelCursor) -> Result<i64> {
            self.check_cursor(c)?;
            match &c.pos {
                Pos::At(Key::Rowid(rowid) | Key::Index(_, rowid)) => Ok(*rowid),
                Pos::Eof => Err(misuse("cursor is not positioned on an entry")),
            }
        }

        pub(super) fn bookmark_index_key(
            &mut self,
            c: &ModelCursor,
            out: &mut Vec<Value>,
        ) -> Result<()> {
            self.check_cursor(c)?;
            match &c.pos {
                Pos::At(Key::Index(fields, _)) => {
                    out.clone_from(fields);
                    Ok(())
                }
                _ => Err(misuse("cursor is not positioned on an index entry")),
            }
        }

        pub(super) fn rewind_overwritten_payloads(&mut self) {
            let Some((_, snapshot)) = self.savepoints.last() else {
                return;
            };
            for (root, slot) in &mut self.view.trees {
                if let (
                    Tree::Table(now),
                    Some(Slot {
                        tree: Tree::Table(saved),
                        ..
                    }),
                ) = (&mut slot.tree, snapshot.trees.get(root))
                {
                    for (rowid, payload) in now.iter_mut() {
                        if let Some(old_payload) = saved.get(rowid) {
                            *payload = old_payload.clone();
                        }
                    }
                }
            }
        }

        pub(super) fn release_only_target(&mut self, sp: SavepointId) -> Result<()> {
            self.require_write()?;
            let position = self
                .savepoints
                .iter()
                .position(|(id, _)| *id == sp)
                .ok_or_else(|| misuse("unknown savepoint"))?;
            self.savepoints.remove(position);
            Ok(())
        }

        pub(super) fn rollback_keeps_descendants(&mut self, sp: SavepointId) -> Result<()> {
            self.require_write()?;
            let position = self
                .savepoints
                .iter()
                .position(|(id, _)| *id == sp)
                .ok_or_else(|| misuse("unknown savepoint"))?;
            self.view = self.savepoints[position].1.clone();
            Ok(())
        }

        pub(super) fn reset_schema_cookie(&mut self) {
            self.view.meta.remove(&Meta::SchemaCookie);
        }

        pub(super) fn drop_outer_savepoints(&mut self) {
            if self.savepoints.len() > 1 {
                self.savepoints.drain(..self.savepoints.len() - 1);
            }
        }

        pub(super) fn without_database_identity<T>(
            &mut self,
            cursor: &mut ModelCursor,
            op: impl FnOnce(&mut ModelBtree, &mut ModelCursor) -> Result<T>,
        ) -> Result<T> {
            let database = self.database;
            self.database = cursor.database;
            let result = op(self, cursor);
            self.database = database;
            result
        }

        pub(super) fn ignore_database_identity(&mut self) {
            // Every database of this mutant shares an identity; transaction/tree guards stay.
            self.database = 0;
        }

        pub(super) fn without_index_database_identity<T>(
            &mut self,
            cursor: &mut ModelCursor,
            op: impl FnOnce(&mut ModelBtree, &mut ModelCursor) -> Result<T>,
        ) -> Result<T> {
            let database = self.database;
            if cursor.spec.is_some() {
                // Bypass only the database guard, preserving the transaction/tree/bookmark.
                self.database = cursor.database;
            }
            let result = op(self, cursor);
            self.database = database;
            result
        }

        pub(super) fn reset_savepoint_counter(&mut self) {
            self.next_savepoint = 0;
        }

        pub(super) fn forget_keyspecs(&mut self) {
            self.specs.borrow_mut().clear();
        }

        pub(super) fn reset_keyspec_registry(&mut self) {
            self.specs = Rc::new(RefCell::new(BTreeMap::new()));
        }

        /// Runs `op` with the write guard bypassed in a read transaction.
        pub(super) fn as_writer<T>(
            &mut self,
            op: impl FnOnce(&mut ModelBtree) -> Result<T>,
        ) -> Result<T> {
            let state = self.state;
            if state == TxnState::Read {
                self.state = TxnState::Write;
            }
            let result = op(self);
            if state == TxnState::Read {
                self.state = state;
            }
            result
        }

        /// Runs `op` as if `cursor` belonged to this database and transaction.
        pub(super) fn unchecked<T>(
            &mut self,
            cursor: &mut ModelCursor,
            op: impl FnOnce(&mut ModelBtree, &mut ModelCursor) -> Result<T>,
        ) -> Result<T> {
            let (database, txn) = (cursor.database, cursor.txn);
            cursor.database = self.database;
            cursor.txn = self.txn;
            let result = op(self, cursor);
            cursor.database = database;
            cursor.txn = txn;
            result
        }
    }

    // Last: the model's test module must stay the module's last item (clippy items_after_test_module).
    include!("../model/btree.rs");
}

#[allow(unreachable_pub)]
mod pager_model {
    impl ModelPager {
        pub(super) fn reset_savepoint_counter(&mut self) {
            self.next_savepoint = 0;
        }

        /// `free` with the write guard bypassed in a read transaction.
        pub(super) fn free_as_writer(&mut self, pgno: Pgno) -> Result<()> {
            let state = self.state;
            if state == TxnState::Read {
                self.state = TxnState::Write;
            }
            let result = self.free(pgno);
            self.state = state;
            result
        }

        pub(super) fn live_page_with_freelist(&self) -> Option<Pgno> {
            if self.view.free.is_empty() {
                return None;
            }
            (2..=self.view.pages.len() as Pgno).find(|n| !self.view.free.contains(n))
        }
    }

    // Last: the model's test module must stay the module's last item (clippy items_after_test_module).
    include!("../model/pager.rs");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PagerFault {
    /// A reused freelist page keeps its stale content.
    NoZeroOnReuse,
    /// A page cache that is not invalidated by rollback.
    StaleCacheAfterRollback,
    /// `freelist_count` over-reports by one.
    FreelistCountOffByOne,
    /// Commit loses the last written page (e.g. a missing final frame).
    CommitDropsLastWrite,
    /// Page 1 is read back with its geometry bytes (page size … payload fractions) zeroed.
    ZeroHeaderGeometry,
    /// Freeing fails once one trunk page would be full (no trunk rollover).
    SingleTrunkOnly,
    /// A trunk rollover overwrites a page still in use (page 125 when the 121st page is freed).
    CorruptLivePageAtTrunkBoundary,
    /// Page 1 reports no freelist trunk (bytes 32..36 zero) while pages are free.
    ZeroFreelistHead,
    /// Reopen resets the savepoint counter, allowing a stale handle to name a new savepoint.
    ResetSavepointOnReopen,
    /// A nonempty freelist reports a live page as its head whenever one is available.
    FreelistHeadOnLivePage,
    /// `begin_read` inside a transaction restarts it from the committed state (SR27a F1).
    RestartOnBeginRead,
    /// `free` works in a read transaction (SR27a F3).
    FreeInReadTxn,
    /// `write` and `free` of a page outside `1..=page_count` succeed without effect (SR27a sweep).
    OutOfRangePagesIgnored,
}

struct MutantPager {
    inner: ModelPager,
    fault: PagerFault,
    cache: BTreeMap<Pgno, PageRef>,
    last_write: Option<(Pgno, PageRef)>,
}

impl Pager for MutantPager {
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
        if self.fault == PagerFault::RestartOnBeginRead && self.inner.txn_state() != TxnState::None
        {
            self.inner.rollback()?;
        }
        self.inner.begin_read()
    }
    fn begin_write(&mut self) -> Result<()> {
        self.last_write = None;
        self.inner.begin_write()
    }
    fn commit(&mut self) -> Result<()> {
        if self.fault == PagerFault::CommitDropsLastWrite
            && self.inner.txn_state() == TxnState::Write
            && let Some((pgno, _)) = self.last_write.take()
            && pgno != 1
            && pgno <= self.inner.page_count()?
        {
            let zeros = vec![0u8; self.inner.page_size()];
            self.inner.write(pgno, &zeros)?;
        }
        self.inner.commit()
    }
    fn rollback(&mut self) -> Result<()> {
        self.inner.rollback()
    }
    fn page_count(&mut self) -> Result<Pgno> {
        self.inner.page_count()
    }
    fn freelist_count(&mut self) -> Result<u32> {
        let n = self.inner.freelist_count()?;
        Ok(
            if self.fault == PagerFault::FreelistCountOffByOne && n > 0 {
                n + 1
            } else {
                n
            },
        )
    }
    fn read(&mut self, pgno: Pgno) -> Result<PageRef> {
        let page = self.inner.read(pgno)?;
        if self.fault == PagerFault::ZeroHeaderGeometry && pgno == 1 {
            let mut bytes = page.to_vec();
            bytes[16..24].fill(0);
            return Ok(bytes.into());
        }
        if self.fault == PagerFault::ZeroFreelistHead && pgno == 1 {
            let mut bytes = page.to_vec();
            bytes[32..36].fill(0);
            return Ok(bytes.into());
        }
        if self.fault == PagerFault::FreelistHeadOnLivePage
            && pgno == 1
            && let Some(live) = self.inner.live_page_with_freelist()
        {
            let mut bytes = page.to_vec();
            bytes[32..36].copy_from_slice(&live.to_be_bytes());
            return Ok(bytes.into());
        }
        if self.fault == PagerFault::StaleCacheAfterRollback
            && let Some(cached) = self.cache.get(&pgno)
        {
            return Ok(cached.clone());
        }
        Ok(page)
    }
    fn write(&mut self, pgno: Pgno, data: &[u8]) -> Result<()> {
        if self.fault == PagerFault::OutOfRangePagesIgnored
            && self.inner.txn_state() == TxnState::Write
            && (pgno == 0 || pgno > self.inner.page_count()?)
        {
            return Ok(());
        }
        self.inner.write(pgno, data)?;
        let page: PageRef = self.inner.read(pgno)?;
        self.cache.insert(pgno, page.clone());
        self.last_write = Some((pgno, page));
        Ok(())
    }
    fn allocate(&mut self) -> Result<Pgno> {
        let reused = self.inner.freelist_count()? > 0;
        let pgno = self.inner.allocate()?;
        self.cache.remove(&pgno);
        if self.fault == PagerFault::NoZeroOnReuse && reused {
            self.inner
                .write(pgno, &vec![0x5a; self.inner.page_size()])?;
        }
        Ok(pgno)
    }
    fn free(&mut self, pgno: Pgno) -> Result<()> {
        if self.fault == PagerFault::OutOfRangePagesIgnored
            && self.inner.txn_state() == TxnState::Write
            && (pgno == 0 || pgno > self.inner.page_count()?)
        {
            return Ok(());
        }
        if self.fault == PagerFault::SingleTrunkOnly
            && self.inner.freelist_count()? as usize >= self.inner.usable_size() / 4 - 8
        {
            return Err(Error::new(ResultCode::Full, "freelist trunk is full"));
        }
        if self.fault == PagerFault::FreeInReadTxn {
            self.inner.free_as_writer(pgno)?;
        } else {
            self.inner.free(pgno)?;
        }
        if self.fault == PagerFault::CorruptLivePageAtTrunkBoundary
            && self.inner.freelist_count()? as usize == self.inner.usable_size() / 4 - 7
            && self.inner.page_count()? >= 125
        {
            let zeros = vec![0u8; self.inner.page_size()];
            self.inner.write(125, &zeros)?;
        }
        Ok(())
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

struct MutantPagerHarness(PagerFault);

impl pager::PagerHarness for MutantPagerHarness {
    type P = MutantPager;
    fn create(&mut self, page_size: usize, reserved: usize, _cache_pages: usize) -> MutantPager {
        MutantPager {
            inner: ModelPager::new(page_size, reserved),
            fault: self.0,
            cache: BTreeMap::new(),
            last_write: None,
        }
    }
    fn reopen(&mut self, p: MutantPager) -> MutantPager {
        let mut inner = p.inner.reopen();
        if self.0 == PagerFault::ResetSavepointOnReopen {
            inner.reset_savepoint_counter();
        }
        MutantPager {
            inner,
            fault: self.0,
            cache: BTreeMap::new(),
            last_write: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BtreeFault {
    /// After deleting through a cursor, `next` skips the following entry.
    SkipAfterDelete,
    /// Descending index fields are stored ascending.
    IgnoreDescending,
    /// Payloads longer than 4000 bytes are truncated (broken overflow chain).
    TruncateLargePayload,
    /// Cursors lose their position after `rollback_to`.
    ForgetCursorsOnRollbackTo,
    /// `Le` seeks behave like `Lt`.
    LeAsLt,
    /// Index keys with more than 100 bytes of TEXT/BLOB are rejected (no index overflow pages).
    RejectLargeIndexKey,
    /// Index cursors opened inside a savepoint stop working after `rollback_to` it.
    IndexCursorBreaksAfterRollbackTo,
    /// A cursor whose tree was dropped or rolled back keeps working on a tree at the same root.
    IgnoreTreeIdentity,
    /// Cursors are silently revived after commit/rollback instead of being rejected.
    CursorsOutliveTransaction,
    /// `set_meta` is not undone by rollback.
    MetaIgnoresRollback,
    /// `max_rowid` clamps negative maxima to zero.
    ClampNegativeMaxRowid,
    /// Database identity is ignored, while transaction and tree identities are still checked.
    IgnoreDatabaseIdentity,
    /// Only index cursors bypass database identity; transaction and tree checks still apply.
    IgnoreIndexDatabaseIdentity,
    /// Reopen resets the savepoint counter, allowing a stale handle to name a new savepoint.
    ResetSavepointOnReopen,
    /// A full rollback forgets the first KeySpec registered for a surviving index.
    ForgetKeySpecOnFullRollback,
    /// Reopen starts with an empty KeySpec registry instead of sharing the existing one.
    ForgetKeySpecOnReopen,
    /// `begin_read` inside a transaction restarts it from the committed state (SR27a F1).
    RestartOnBeginRead,
    /// TEXT index keys go through a lossy UTF-8 decoding (SR27a F2).
    LossyTextKeys,
    /// These writes work in a read transaction (SR27a F3).
    IndexInsertInReadTxn,
    DeleteInReadTxn,
    ClearInReadTxn,
    DropInReadTxn,
    SavepointInReadTxn,
    /// `seek_rowid` skips the cursor checks: a cursor of an ended transaction or of another
    /// database seeks the current tree at its root (SR27a sweep).
    SeekRowidSkipsCursorChecks,
    /// `begin_write` inside a write transaction is a no-op (SR27a sweep).
    BeginWriteInWriteOk,
    /// Only `seek_rowid` bypasses database identity; transaction and tree checks still apply.
    ForeignTableSeek,
    /// `begin_write` in Write restarts the transaction before reporting `Misuse`.
    BeginWriteRestarts,
    /// Reading a live but unpositioned table cursor succeeds with an empty payload.
    UnpositionedPayloadOk,
    /// Reading a live but unpositioned index cursor succeeds with an empty key.
    UnpositionedIndexKeyOk,
    /// Deleted table payloads remain readable until `is_valid` clears the cursor cache.
    StalePayloadUntilIsValid,
    /// Deleted index keys remain readable until `is_valid` clears the cursor cache.
    StaleIndexKeyUntilIsValid,
    /// A rejected `begin_write` clears only the pending schema cookie.
    FailedBeginWriteResetsSchemaCookie,
    /// A rejected `begin_write` keeps only the innermost savepoint.
    FailedBeginWriteDropsOuterSavepoints,
    /// `rowid` returns a deleted entry's bookmark without checking that the entry exists.
    StaleRowid,
    /// Deletion by another cursor leaves cached index fields readable.
    PeerIndexCache,
    /// A rejected `begin_write` rewinds existing payloads to the innermost savepoint.
    FailedBeginWriteOverwrite,
    /// Releasing an outer savepoint leaves its descendants open.
    ReleaseOnlyTarget,
    /// Rolling back to an outer savepoint leaves its descendants open.
    RollbackKeepsDescendants,
    /// `seek_index_entry` stops at the first entry with the key's fields, ignoring the rowid.
    SeekEntryIgnoresRowid,
    /// `seek_index_entry` compares every field with BINARY instead of its collation.
    SeekEntryBinary,
    /// `seek_index_entry` searches as if every field were ascending.
    SeekEntryAscending,
}

struct MutantCursor {
    inner: ModelCursor,
    deleted: bool,
    stale_payload: Option<Vec<u8>>,
    stale_index_key: Option<Vec<Value>>,
    generation: u64,
    root: Pgno,
    spec: Option<KeySpec>,
    /// Value of `MutantBtree::sequence` when the cursor was opened.
    opened: u64,
}

struct MutantBtree {
    inner: ModelBtree,
    fault: BtreeFault,
    generation: u64,
    /// Counts savepoint and cursor creations, to order them.
    sequence: u64,
    savepoint_seq: BTreeMap<SavepointId, u64>,
    /// Index cursors opened after this sequence number are broken (`IndexCursorBreaksAfterRollbackTo`).
    broken_after: Option<u64>,
    sticky_meta: BTreeMap<Meta, u32>,
}

impl MutantBtree {
    fn stale(&self, c: &MutantCursor) -> bool {
        self.fault == BtreeFault::ForgetCursorsOnRollbackTo && c.generation != self.generation
    }

    fn cursor_op<T>(
        &mut self,
        c: &mut MutantCursor,
        op: impl FnOnce(&mut ModelBtree, &mut ModelCursor) -> Result<T>,
    ) -> Result<T> {
        if self.fault == BtreeFault::IgnoreIndexDatabaseIdentity {
            self.inner.without_index_database_identity(&mut c.inner, op)
        } else {
            op(&mut self.inner, &mut c.inner)
        }
    }

    /// Re-opens the inner cursor on the same root (used by faults that ignore cursor validity).
    fn revive(&mut self, c: &mut MutantCursor) -> Result<()> {
        c.inner = match &c.spec {
            None => self.inner.table_cursor(c.root)?,
            Some(spec) => self.inner.index_cursor(c.root, spec)?,
        };
        Ok(())
    }

    /// Runs `op`; for the faults that ignore cursor validity, a `Misuse` caused by a stale cursor
    /// is hidden by reviving the cursor and running `op` again.
    fn guarded<T>(
        &mut self,
        c: &mut MutantCursor,
        op: impl Fn(&mut ModelBtree, &mut ModelCursor) -> Result<T>,
    ) -> Result<T> {
        match self.cursor_op(c, &op) {
            Err(e)
                if e.code == ResultCode::Misuse
                    && matches!(
                        self.fault,
                        BtreeFault::IgnoreTreeIdentity | BtreeFault::CursorsOutliveTransaction
                    )
                    && self.inner.txn_state() != TxnState::None =>
            {
                let revived = match self.fault {
                    BtreeFault::IgnoreTreeIdentity => {
                        e.message.contains("dropped tree") && self.revive(c).is_ok()
                    }
                    _ => e.message.contains("outside the transaction") && self.revive(c).is_ok(),
                };
                if revived {
                    op(&mut self.inner, &mut c.inner)
                } else {
                    Err(e)
                }
            }
            other => other,
        }
    }

    fn spec(&self, spec: &KeySpec) -> KeySpec {
        if self.fault == BtreeFault::IgnoreDescending {
            KeySpec {
                fields: spec
                    .fields
                    .iter()
                    .map(|f| KeyField {
                        descending: false,
                        ..*f
                    })
                    .collect(),
            }
        } else {
            spec.clone()
        }
    }
}

impl Btree for MutantBtree {
    type Cursor = MutantCursor;
    fn txn_state(&self) -> TxnState {
        self.inner.txn_state()
    }
    fn begin_read(&mut self) -> Result<()> {
        if self.fault == BtreeFault::RestartOnBeginRead && self.inner.txn_state() != TxnState::None
        {
            self.inner.rollback()?;
        }
        self.inner.begin_read()
    }
    fn begin_write(&mut self) -> Result<()> {
        if self.fault == BtreeFault::FailedBeginWriteOverwrite
            && self.inner.txn_state() == TxnState::Write
        {
            self.inner.rewind_overwritten_payloads();
            return Err(misuse("write transaction already open"));
        }
        if self.fault == BtreeFault::FailedBeginWriteResetsSchemaCookie
            && self.inner.txn_state() == TxnState::Write
        {
            self.inner.reset_schema_cookie();
            return Err(misuse("write transaction already open"));
        }
        if self.fault == BtreeFault::FailedBeginWriteDropsOuterSavepoints
            && self.inner.txn_state() == TxnState::Write
        {
            self.inner.drop_outer_savepoints();
            return Err(misuse("write transaction already open"));
        }
        if self.fault == BtreeFault::BeginWriteRestarts && self.inner.txn_state() == TxnState::Write
        {
            self.inner.rollback()?;
            self.inner.begin_write()?;
            return Err(Error::new(
                ResultCode::Misuse,
                "write transaction already open",
            ));
        }
        if self.fault == BtreeFault::BeginWriteInWriteOk
            && self.inner.txn_state() == TxnState::Write
        {
            return Ok(());
        }
        self.inner.begin_write()
    }
    fn commit(&mut self) -> Result<()> {
        self.inner.commit()
    }
    fn rollback(&mut self) -> Result<()> {
        if self.fault == BtreeFault::ForgetKeySpecOnFullRollback {
            self.inner.forget_keyspecs();
        }
        self.inner.rollback()
    }
    fn savepoint(&mut self) -> Result<SavepointId> {
        let sp = if self.fault == BtreeFault::SavepointInReadTxn {
            self.inner.as_writer(|b| b.savepoint())?
        } else {
            self.inner.savepoint()?
        };
        self.sequence += 1;
        self.savepoint_seq.insert(sp, self.sequence);
        Ok(sp)
    }
    fn release(&mut self, sp: SavepointId) -> Result<()> {
        if self.fault == BtreeFault::ReleaseOnlyTarget {
            return self.inner.release_only_target(sp);
        }
        self.inner.release(sp)
    }
    fn rollback_to(&mut self, sp: SavepointId) -> Result<()> {
        if self.fault == BtreeFault::RollbackKeepsDescendants {
            return self.inner.rollback_keeps_descendants(sp);
        }
        self.generation += 1;
        if self.fault == BtreeFault::IndexCursorBreaksAfterRollbackTo {
            self.broken_after = self.savepoint_seq.get(&sp).copied();
        }
        self.inner.rollback_to(sp)
    }
    fn create_tree(&mut self, kind: TreeKind) -> Result<Pgno> {
        self.inner.create_tree(kind)
    }
    fn clear_tree(&mut self, root: Pgno) -> Result<()> {
        if self.fault == BtreeFault::ClearInReadTxn {
            return self.inner.as_writer(|b| b.clear_tree(root));
        }
        self.inner.clear_tree(root)
    }
    fn drop_tree(&mut self, root: Pgno) -> Result<()> {
        if self.fault == BtreeFault::DropInReadTxn {
            return self.inner.as_writer(|b| b.drop_tree(root));
        }
        self.inner.drop_tree(root)
    }
    fn table_cursor(&mut self, root: Pgno) -> Result<MutantCursor> {
        self.sequence += 1;
        Ok(MutantCursor {
            inner: self.inner.table_cursor(root)?,
            deleted: false,
            stale_payload: None,
            stale_index_key: None,
            generation: self.generation,
            root,
            spec: None,
            opened: self.sequence,
        })
    }
    fn index_cursor(&mut self, root: Pgno, spec: &KeySpec) -> Result<MutantCursor> {
        let spec = self.spec(spec);
        self.sequence += 1;
        Ok(MutantCursor {
            inner: self.inner.index_cursor(root, &spec)?,
            deleted: false,
            stale_payload: None,
            stale_index_key: None,
            generation: self.generation,
            root,
            spec: Some(spec),
            opened: self.sequence,
        })
    }
    fn first(&mut self, c: &mut MutantCursor) -> Result<bool> {
        c.deleted = false;
        c.generation = self.generation;
        self.guarded(c, |b, inner| b.first(inner))
    }
    fn last(&mut self, c: &mut MutantCursor) -> Result<bool> {
        c.deleted = false;
        c.generation = self.generation;
        self.guarded(c, |b, inner| b.last(inner))
    }
    fn next(&mut self, c: &mut MutantCursor) -> Result<bool> {
        if self.stale(c) {
            return Ok(false);
        }
        if self.fault == BtreeFault::SkipAfterDelete && c.deleted {
            c.deleted = false;
            if !self.inner.next(&mut c.inner)? {
                return Ok(false);
            }
        }
        self.cursor_op(c, |b, inner| b.next(inner))
    }
    fn prev(&mut self, c: &mut MutantCursor) -> Result<bool> {
        if self.stale(c) {
            return Ok(false);
        }
        c.deleted = false;
        self.cursor_op(c, |b, inner| b.prev(inner))
    }
    fn seek_rowid(&mut self, c: &mut MutantCursor, rowid: i64, op: SeekOp) -> Result<bool> {
        if self.fault == BtreeFault::ForeignTableSeek {
            return self
                .inner
                .without_database_identity(&mut c.inner, |b, inner| {
                    b.seek_rowid(inner, rowid, op)
                });
        }
        c.deleted = false;
        c.generation = self.generation;
        let op = if self.fault == BtreeFault::LeAsLt && op == SeekOp::Le {
            SeekOp::Lt
        } else {
            op
        };
        if self.fault == BtreeFault::SeekRowidSkipsCursorChecks {
            return self
                .inner
                .unchecked(&mut c.inner, |b, inner| b.seek_rowid(inner, rowid, op));
        }
        self.cursor_op(c, |b, inner| b.seek_rowid(inner, rowid, op))
    }
    fn seek_index(&mut self, c: &mut MutantCursor, prefix: &[Value], op: SeekOp) -> Result<bool> {
        c.deleted = false;
        c.generation = self.generation;
        let op = if self.fault == BtreeFault::LeAsLt && op == SeekOp::Le {
            SeekOp::Lt
        } else {
            op
        };
        self.cursor_op(c, |b, inner| b.seek_index(inner, prefix, op))
    }
    fn seek_index_entry(
        &mut self,
        c: &mut MutantCursor,
        key: &[Value],
        rowid: i64,
    ) -> Result<bool> {
        c.deleted = false;
        c.generation = self.generation;
        if self.fault == BtreeFault::SeekEntryIgnoresRowid
            && c.spec.as_ref().is_some_and(|s| s.fields.len() == key.len())
        {
            return self.cursor_op(c, |b, inner| b.seek_index(inner, key, SeekOp::Eq));
        }
        let wrong = |f: &KeyField| match self.fault {
            BtreeFault::SeekEntryBinary => KeyField {
                collation: Collation::Binary,
                ..*f
            },
            BtreeFault::SeekEntryAscending => KeyField {
                descending: false,
                ..*f
            },
            _ => *f,
        };
        if let Some(spec) = c.spec.as_ref().filter(|s| s.fields.len() == key.len())
            && matches!(
                self.fault,
                BtreeFault::SeekEntryBinary | BtreeFault::SeekEntryAscending
            )
        {
            // Binary search over the entries in tree order with the wrong comparator.
            let spec = KeySpec {
                fields: spec.fields.iter().map(wrong).collect(),
            };
            return self.cursor_op(c, |b, inner| {
                let mut entries = Vec::new();
                let mut ok = b.first(inner)?;
                while ok {
                    let mut fields = Vec::new();
                    b.index_key(inner, &mut fields)?;
                    entries.push((fields, b.rowid(inner)?));
                    ok = b.next(inner)?;
                }
                let Ok(i) =
                    entries.binary_search_by(|(k, r)| spec.compare_entries(k, *r, key, rowid))
                else {
                    return Ok(false);
                };
                b.first(inner)?;
                for _ in 0..i {
                    b.next(inner)?;
                }
                Ok(true)
            });
        }
        self.cursor_op(c, |b, inner| b.seek_index_entry(inner, key, rowid))
    }
    fn is_valid(&mut self, c: &mut MutantCursor) -> Result<bool> {
        if self.stale(c) {
            return Ok(false);
        }
        let valid = self.guarded(c, |b, inner| b.is_valid(inner))?;
        if self.fault == BtreeFault::StalePayloadUntilIsValid && !valid {
            c.stale_payload = None;
        }
        if self.fault == BtreeFault::StaleIndexKeyUntilIsValid && !valid {
            c.stale_index_key = None;
        }
        Ok(valid)
    }
    fn rowid(&mut self, c: &mut MutantCursor) -> Result<i64> {
        if self.fault == BtreeFault::StaleRowid {
            return self.inner.bookmark_rowid(&c.inner);
        }
        self.cursor_op(c, |b, inner| b.rowid(inner))
    }
    fn payload(&mut self, c: &mut MutantCursor, out: &mut Vec<u8>) -> Result<()> {
        if self.fault == BtreeFault::StalePayloadUntilIsValid
            && c.deleted
            && !self.inner.is_valid(&mut c.inner)?
            && let Some(cached) = &c.stale_payload
        {
            out.clone_from(cached);
            return Ok(());
        }
        if self.fault == BtreeFault::UnpositionedPayloadOk
            && c.spec.is_none()
            && !self.inner.is_valid(&mut c.inner)?
        {
            out.clear();
            return Ok(());
        }
        self.cursor_op(c, |b, inner| b.payload(inner, out))?;
        if self.fault == BtreeFault::TruncateLargePayload {
            out.truncate(4000);
        }
        Ok(())
    }
    fn index_key(&mut self, c: &mut MutantCursor, out: &mut Vec<Value>) -> Result<()> {
        if self.fault == BtreeFault::PeerIndexCache
            && !c.deleted
            && !self.inner.is_valid(&mut c.inner)?
        {
            return self.inner.bookmark_index_key(&c.inner, out);
        }
        if self.fault == BtreeFault::StaleIndexKeyUntilIsValid
            && c.deleted
            && !self.inner.is_valid(&mut c.inner)?
            && let Some(cached) = &c.stale_index_key
        {
            out.clone_from(cached);
            return Ok(());
        }
        if self.fault == BtreeFault::UnpositionedIndexKeyOk
            && c.spec.is_some()
            && !self.inner.is_valid(&mut c.inner)?
        {
            out.clear();
            return Ok(());
        }
        self.cursor_op(c, |b, inner| b.index_key(inner, out))
    }
    fn table_insert(&mut self, c: &mut MutantCursor, rowid: i64, payload: &[u8]) -> Result<()> {
        c.deleted = false;
        c.generation = self.generation;
        self.guarded(c, |b, inner| b.table_insert(inner, rowid, payload))
    }
    fn index_insert(&mut self, c: &mut MutantCursor, key: &[Value], rowid: i64) -> Result<()> {
        c.deleted = false;
        c.generation = self.generation;
        if self.fault == BtreeFault::RejectLargeIndexKey
            && key
                .iter()
                .any(|v| matches!(v, Value::Text(b) | Value::Blob(b) if b.as_bytes().len() > 100))
        {
            return Err(Error::new(ResultCode::TooBig, "index key too large"));
        }
        if self.broken_after.is_some_and(|seq| c.opened > seq) {
            return Err(Error::new(
                ResultCode::Misuse,
                "index_insert on a table cursor",
            ));
        }
        let lossy: Vec<Value>;
        let key = if self.fault == BtreeFault::LossyTextKeys {
            lossy = key
                .iter()
                .map(|v| match v {
                    Value::Text(t) => Value::text(&String::from_utf8_lossy(t.as_bytes())),
                    other => other.clone(),
                })
                .collect();
            &lossy[..]
        } else {
            key
        };
        if self.fault == BtreeFault::IndexInsertInReadTxn {
            let inner = &mut c.inner;
            return self.inner.as_writer(|b| b.index_insert(inner, key, rowid));
        }
        self.cursor_op(c, |b, inner| b.index_insert(inner, key, rowid))
    }
    fn delete(&mut self, c: &mut MutantCursor) -> Result<()> {
        if self.fault == BtreeFault::DeleteInReadTxn {
            let inner = &mut c.inner;
            self.inner.as_writer(|b| b.delete(inner))?;
            c.deleted = true;
            return Ok(());
        }
        let payload = if self.fault == BtreeFault::StalePayloadUntilIsValid && c.spec.is_none() {
            let mut value = Vec::new();
            self.inner.payload(&mut c.inner, &mut value)?;
            Some(value)
        } else {
            None
        };
        let key = if self.fault == BtreeFault::StaleIndexKeyUntilIsValid && c.spec.is_some() {
            let mut value = Vec::new();
            self.inner.index_key(&mut c.inner, &mut value)?;
            Some(value)
        } else {
            None
        };
        self.cursor_op(c, |b, inner| b.delete(inner))?;
        c.stale_payload = payload;
        c.stale_index_key = key;
        c.deleted = true;
        Ok(())
    }
    fn max_rowid(&mut self, root: Pgno) -> Result<Option<i64>> {
        let max = self.inner.max_rowid(root)?;
        Ok(match max {
            Some(r) if self.fault == BtreeFault::ClampNegativeMaxRowid => Some(r.max(0)),
            other => other,
        })
    }
    fn meta(&mut self, field: Meta) -> Result<u32> {
        let value = self.inner.meta(field)?;
        Ok(self.sticky_meta.get(&field).copied().unwrap_or(value))
    }
    fn set_meta(&mut self, field: Meta, value: u32) -> Result<()> {
        self.inner.set_meta(field, value)?;
        if self.fault == BtreeFault::MetaIgnoresRollback {
            self.sticky_meta.insert(field, value);
        }
        Ok(())
    }
}

struct MutantBtreeHarness(BtreeFault);

impl btree::BtreeHarness for MutantBtreeHarness {
    type B = MutantBtree;
    fn create(&mut self, _page_size: usize, _reserved: usize, _cache_pages: usize) -> MutantBtree {
        let mut inner = ModelBtree::new();
        if self.0 == BtreeFault::IgnoreDatabaseIdentity {
            inner.ignore_database_identity();
        }
        MutantBtree {
            inner,
            fault: self.0,
            generation: 0,
            sequence: 0,
            savepoint_seq: BTreeMap::new(),
            broken_after: None,
            sticky_meta: BTreeMap::new(),
        }
    }
    fn reopen(&mut self, b: MutantBtree) -> MutantBtree {
        let mut inner = b.inner.reopen();
        if self.0 == BtreeFault::ResetSavepointOnReopen {
            inner.reset_savepoint_counter();
        }
        if self.0 == BtreeFault::ForgetKeySpecOnReopen {
            inner.reset_keyspec_registry();
        }
        MutantBtree {
            inner,
            fault: self.0,
            generation: 0,
            sequence: 0,
            savepoint_seq: BTreeMap::new(),
            broken_after: None,
            sticky_meta: b.sticky_meta,
        }
    }
}

#[test]
fn pager_suite_rejects_every_mutant() {
    use PagerFault::*;
    for fault in [
        NoZeroOnReuse,
        StaleCacheAfterRollback,
        FreelistCountOffByOne,
        CommitDropsLastWrite,
        ZeroHeaderGeometry,
        SingleTrunkOnly,
        CorruptLivePageAtTrunkBoundary,
        ZeroFreelistHead,
        ResetSavepointOnReopen,
        FreelistHeadOnLivePage,
        RestartOnBeginRead,
        FreeInReadTxn,
        OutOfRangePagesIgnored,
    ] {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            pager::run_all(&mut MutantPagerHarness(fault))
        }));
        assert!(outcome.is_err(), "pager suite failed to detect {fault:?}");
        let expected = match fault {
            ResetSavepointOnReopen => {
                "pager rollback_to rejects a stale first savepoint after reopen"
            }
            FreelistHeadOnLivePage => "freelist head 2 must belong to the known free-page set",
            RestartOnBeginRead => "begin_read in Write is a no-op",
            FreeInReadTxn => "free needs a write transaction",
            OutOfRangePagesIgnored => "write of page 0",
            _ => continue,
        };
        assert_contract_failure(&outcome, expected);
    }
}

#[test]
fn btree_suite_rejects_every_mutant() {
    use BtreeFault::*;
    for fault in [
        SkipAfterDelete,
        IgnoreDescending,
        TruncateLargePayload,
        ForgetCursorsOnRollbackTo,
        LeAsLt,
        RejectLargeIndexKey,
        IndexCursorBreaksAfterRollbackTo,
        IgnoreTreeIdentity,
        CursorsOutliveTransaction,
        MetaIgnoresRollback,
        ClampNegativeMaxRowid,
        IgnoreDatabaseIdentity,
        IgnoreIndexDatabaseIdentity,
        ResetSavepointOnReopen,
        ForgetKeySpecOnFullRollback,
        ForgetKeySpecOnReopen,
        RestartOnBeginRead,
        LossyTextKeys,
        IndexInsertInReadTxn,
        DeleteInReadTxn,
        ClearInReadTxn,
        DropInReadTxn,
        SavepointInReadTxn,
        SeekRowidSkipsCursorChecks,
        BeginWriteInWriteOk,
        ForeignTableSeek,
        BeginWriteRestarts,
        UnpositionedPayloadOk,
        UnpositionedIndexKeyOk,
        StalePayloadUntilIsValid,
        StaleIndexKeyUntilIsValid,
        FailedBeginWriteResetsSchemaCookie,
        FailedBeginWriteDropsOuterSavepoints,
        StaleRowid,
        PeerIndexCache,
        FailedBeginWriteOverwrite,
        ReleaseOnlyTarget,
        RollbackKeepsDescendants,
        SeekEntryIgnoresRowid,
        SeekEntryBinary,
        SeekEntryAscending,
    ] {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            btree::run_all(&mut MutantBtreeHarness(fault))
        }));
        assert!(outcome.is_err(), "btree suite failed to detect {fault:?}");
        let expected = match fault {
            IgnoreDatabaseIdentity => {
                "foreign cursor reads require database identity even with matching histories"
            }
            IgnoreIndexDatabaseIdentity => {
                "foreign index cursor writes require database identity even with matching histories"
            }
            ResetSavepointOnReopen => {
                "btree rollback_to rejects a stale first savepoint after reopen"
            }
            ForgetKeySpecOnFullRollback => {
                "a different KeySpec after the first use was fully rolled back"
            }
            ForgetKeySpecOnReopen => {
                "a different KeySpec after the first use was implicitly rolled back by reopen"
            }
            RestartOnBeginRead => "begin_read in Write is a no-op",
            LossyTextKeys => "non-UTF-8 TEXT keys under Binary",
            IndexInsertInReadTxn => "index_insert needs a write transaction",
            DeleteInReadTxn => "table delete needs a write transaction",
            ClearInReadTxn => "clear_tree needs a write transaction",
            DropInReadTxn => "drop_tree needs a write transaction",
            SavepointInReadTxn => "savepoint needs a write transaction",
            SeekRowidSkipsCursorChecks => "table cursor after commit: seek_rowid Lt",
            BeginWriteInWriteOk => "begin_write inside a write transaction",
            ForeignTableSeek => {
                "foreign table cursor seek Lt requires database identity even with matching histories"
            }
            BeginWriteRestarts => "begin_write error preserves pending rows",
            UnpositionedPayloadOk => "unpositioned table payload: fresh cursor requires Misuse",
            UnpositionedIndexKeyOk => "unpositioned index key: fresh cursor requires Misuse",
            StalePayloadUntilIsValid => {
                "unpositioned table payload: immediate read after delete requires Misuse"
            }
            StaleIndexKeyUntilIsValid => {
                "unpositioned index key: immediate read after delete requires Misuse"
            }
            FailedBeginWriteResetsSchemaCookie => {
                "begin_write error preserves pending meta SchemaCookie"
            }
            FailedBeginWriteDropsOuterSavepoints => {
                "begin_write error preserves the outer savepoint"
            }
            StaleRowid => "unpositioned Table rowid after own delete requires Misuse",
            PeerIndexCache => "unpositioned Index fields after peer delete requires Misuse",
            FailedBeginWriteOverwrite => "begin_write error preserves the payload",
            ReleaseOnlyTarget => "release outer invalidates middle: release requires Misuse",
            RollbackKeepsDescendants => {
                "rollback_to outer invalidates middle: release requires Misuse"
            }
            SeekEntryIgnoresRowid => "seek_index_entry lands on rowid 300",
            SeekEntryBinary | SeekEntryAscending => "seek_index_entry finds entry",
            _ => continue,
        };
        assert_contract_failure(&outcome, expected);
    }
}

fn assert_contract_failure(
    outcome: &std::result::Result<(), Box<dyn std::any::Any + Send>>,
    expected: &str,
) {
    let message = outcome
        .as_ref()
        .err()
        .and_then(|panic| {
            panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
        })
        .unwrap_or("no assertion message");
    assert!(
        message.contains(expected),
        "expected contract assertion {expected:?}, got {message:?}"
    );
}

#[test]
fn differential_runs_alone_reject_mutants() {
    // The randomized differentials must catch faults without help from the hand-written cases.
    let detects_pager = |fault| {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            for seed in 0..pager::DIFFERENTIAL_SEEDS {
                pager::differential(&mut MutantPagerHarness(fault), seed);
            }
        }));
        if fault == PagerFault::FreelistHeadOnLivePage {
            assert_contract_failure(&outcome, "must belong to the known free-page set");
        }
        outcome.is_err()
    };
    let detects_btree = |fault| {
        catch_unwind(AssertUnwindSafe(|| {
            for seed in 0..btree::DIFFERENTIAL_SEEDS {
                btree::differential(&mut MutantBtreeHarness(fault), seed);
            }
        }))
        .is_err()
    };
    for fault in [
        PagerFault::NoZeroOnReuse,
        PagerFault::StaleCacheAfterRollback,
        PagerFault::FreelistCountOffByOne,
        PagerFault::CommitDropsLastWrite,
        PagerFault::ZeroHeaderGeometry,
        PagerFault::ZeroFreelistHead,
        PagerFault::FreelistHeadOnLivePage,
        PagerFault::RestartOnBeginRead,
    ] {
        assert!(detects_pager(fault), "pager differential missed {fault:?}");
    }
    for fault in [
        BtreeFault::SkipAfterDelete,
        BtreeFault::IgnoreDescending,
        BtreeFault::TruncateLargePayload,
        BtreeFault::ForgetCursorsOnRollbackTo,
        BtreeFault::LeAsLt,
        BtreeFault::RejectLargeIndexKey,
        BtreeFault::MetaIgnoresRollback,
        BtreeFault::ClampNegativeMaxRowid,
        BtreeFault::RestartOnBeginRead,
    ] {
        assert!(detects_btree(fault), "btree differential missed {fault:?}");
    }
}
