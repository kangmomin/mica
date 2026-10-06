//! B-tree layer contract: rowid tables and indexes over a [`crate::pager::Pager`].
//!
//! # Cursors are values
//! A cursor does not borrow the B-tree; every operation takes `&mut self` plus `&mut Cursor`, so
//! many cursors on the same tree can coexist with modifications. Each cursor carries a **logical
//! bookmark**: the key it is positioned on (rowid for tables; full key including the rowid suffix
//! for indexes). Semantics after any change to the tree within the transaction (by another cursor,
//! by the same cursor, or by [`Btree::rollback_to`]):
//! - if the bookmarked key still exists, the cursor is still positioned on it (reads see the
//!   current payload);
//! - otherwise the cursor is *between* entries: [`Btree::is_valid`] is false, [`Btree::next`]
//!   moves to the smallest key greater than the bookmark and [`Btree::prev`] to the largest smaller
//!   one (the same observable behaviour as SQLite's saved cursor positions with skip-next).
//!
//! A cursor that has run off either end (`next`/`prev`/`seek` returned `false`) is at EOF: `next`
//! and `prev` keep returning `false` until it is repositioned by `first`, `last` or a seek.
//!
//! # Cursor lifetime and tree identity
//! A cursor is valid only inside the transaction that opened it: after [`Btree::commit`] or
//! [`Btree::rollback`] every operation on it is `Misuse`, even once a new transaction has begun.
//! A position that must outlive a transaction (an SQL statement that keeps reading across a
//! COMMIT) is re-established by the caller with a seek on the bookmark key; the observable
//! behaviour is fixed by the API-action scenarios (`docs/contracts/scenarios/api.sql`).
//! A cursor also belongs to one tree *instance*: when that tree is dropped or rolled back out of
//! existence (by `rollback_to`), the cursor is `Misuse` even if a new tree later reuses the same
//! root page number. A cursor also belongs to the database (`Btree` value) that opened it: using it
//! on another database is `Misuse`. The [`KeySpec`] given to [`Btree::index_cursor`] stays attached
//! to the cursor across `rollback_to`, and the first `KeySpec` used on an index tree stays its
//! `KeySpec` even if that use is rolled back.
//!
//! # Index order
//! Index entries are `(key fields…, rowid)`. Entries are ordered field by field with
//! [`mica_types::cmp::raw_cmp`] under the field's collation (reversed for descending fields), then
//! by rowid ascending. Every cursor on one index tree must use the same [`KeySpec`].
//!
//! Errors: misuse (wrong transaction state, unpositioned cursor read, cursor on a dropped tree,
//! mismatched `KeySpec`) is `ResultCode::Misuse`; structural damage found on disk is
//! `ResultCode::Corrupt`.

use std::cmp::Ordering;

use mica_types::cmp::raw_cmp;
use mica_types::{Collation, Result, Value};

use crate::pager::{Pgno, SavepointId, TxnState};

/// Seek comparison: position on the first entry `>=`/`>` the probe, the last entry `<=`/`<` it, or
/// the first entry equal to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SeekOp {
    Lt,
    Le,
    Eq,
    Ge,
    Gt,
}

/// Ordering of one declared index column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyField {
    pub collation: Collation,
    /// Effective direction (legacy schema formats 1–3 ignore DESC; the caller resolves that).
    pub descending: bool,
}

/// Ordering of an index: its declared columns, followed implicitly by the rowid (ascending).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct KeySpec {
    pub fields: Vec<KeyField>,
}

impl KeySpec {
    /// The normative order of index entries `(fields, rowid)`: field by field with
    /// [`raw_cmp`] under the field's collation (reversed for descending fields), then by rowid.
    pub fn compare_entries(
        &self,
        a: &[Value],
        a_rowid: i64,
        b: &[Value],
        b_rowid: i64,
    ) -> Ordering {
        self.compare_prefix(a, b).then(a_rowid.cmp(&b_rowid))
    }

    /// Compares the first `min(a.len(), b.len())` key fields — the comparison used by seeks.
    pub fn compare_prefix(&self, a: &[Value], b: &[Value]) -> Ordering {
        for ((field, x), y) in self.fields.iter().zip(a).zip(b) {
            let ordering = raw_cmp(x.as_ref(), y.as_ref(), field.collation);
            let ordering = if field.descending {
                ordering.reverse()
            } else {
                ordering
            };
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        Ordering::Equal
    }
}

/// Database header fields kept by the B-tree layer in page 1 (SQLite's `BTREE_*` meta values;
/// fileformat2 §1.3). They are transactional like page contents. A new database has all of them
/// zero; the engine sets the schema format and text encoding when it creates the first table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Meta {
    /// Offset 40, `BTREE_SCHEMA_VERSION`: the schema cookie (`PRAGMA schema_version`).
    SchemaCookie,
    /// Offset 44, `BTREE_FILE_FORMAT`: schema format number (1–4).
    SchemaFormat,
    /// Offset 56, `BTREE_TEXT_ENCODING`: 1 = UTF-8 (the only encoding Mica supports).
    TextEncoding,
    /// Offset 60, `BTREE_USER_VERSION` (`PRAGMA user_version`).
    UserVersion,
}

impl Meta {
    /// Byte offset of the big-endian field in page 1.
    pub fn offset(self) -> usize {
        match self {
            Meta::SchemaCookie => 40,
            Meta::SchemaFormat => 44,
            Meta::TextEncoding => 56,
            Meta::UserVersion => 60,
        }
    }
}

/// Kind of a B-tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TreeKind {
    /// Rowid table: entries are `(rowid, payload bytes)`.
    Table,
    /// Index: entries are `(key fields…, rowid)` without payload.
    Index,
}

/// B-trees of one database file, layered over a pager.
pub trait Btree {
    /// Cursor value (see the module documentation).
    type Cursor;

    /// Transaction state of the underlying pager.
    fn txn_state(&self) -> TxnState;
    /// See [`crate::pager::Pager::begin_read`].
    fn begin_read(&mut self) -> Result<()>;
    /// See [`crate::pager::Pager::begin_write`]. On an empty database this also creates page 1
    /// with an empty `sqlite_schema` table (root page 1).
    fn begin_write(&mut self) -> Result<()>;
    /// See [`crate::pager::Pager::commit`].
    fn commit(&mut self) -> Result<()>;
    /// See [`crate::pager::Pager::rollback`].
    fn rollback(&mut self) -> Result<()>;
    /// See [`crate::pager::Pager::savepoint`].
    fn savepoint(&mut self) -> Result<SavepointId>;
    /// See [`crate::pager::Pager::release`].
    fn release(&mut self, sp: SavepointId) -> Result<()>;
    /// See [`crate::pager::Pager::rollback_to`]; open cursors keep their bookmarks.
    fn rollback_to(&mut self, sp: SavepointId) -> Result<()>;

    /// Creates an empty tree and returns its root page. Requires `Write`.
    fn create_tree(&mut self, kind: TreeKind) -> Result<Pgno>;
    /// Deletes every entry of the tree rooted at `root`, keeping the (empty) root. Requires `Write`.
    fn clear_tree(&mut self, root: Pgno) -> Result<()>;
    /// Deletes the tree rooted at `root` (≠ 1) and frees all of its pages. Requires `Write`.
    fn drop_tree(&mut self, root: Pgno) -> Result<()>;

    /// Unpositioned cursor on the table tree rooted at `root`. Requires `Read` or `Write`.
    fn table_cursor(&mut self, root: Pgno) -> Result<Self::Cursor>;
    /// Unpositioned cursor on the index tree rooted at `root`. Requires `Read` or `Write`.
    fn index_cursor(&mut self, root: Pgno, spec: &KeySpec) -> Result<Self::Cursor>;

    /// Positions on the first entry; `false` if the tree is empty.
    fn first(&mut self, cursor: &mut Self::Cursor) -> Result<bool>;
    /// Positions on the last entry; `false` if the tree is empty.
    fn last(&mut self, cursor: &mut Self::Cursor) -> Result<bool>;
    /// Moves to the next entry in key order; `false` at EOF.
    fn next(&mut self, cursor: &mut Self::Cursor) -> Result<bool>;
    /// Moves to the previous entry in key order; `false` at EOF.
    fn prev(&mut self, cursor: &mut Self::Cursor) -> Result<bool>;
    /// Table cursors: seeks by rowid.
    fn seek_rowid(&mut self, cursor: &mut Self::Cursor, rowid: i64, op: SeekOp) -> Result<bool>;
    /// Index cursors: seeks by a prefix of the declared key fields (`prefix.len() <= fields`);
    /// entries are compared on that prefix only, so `Eq` finds the first entry with that prefix.
    fn seek_index(
        &mut self,
        cursor: &mut Self::Cursor,
        prefix: &[Value],
        op: SeekOp,
    ) -> Result<bool>;
    /// Index cursors: positions on the entry `(key, rowid)`, compared as
    /// [`KeySpec::compare_entries`] does (the fields under their collations and directions, then
    /// the rowid), and returns whether it exists. `key.len()` must equal the number of declared
    /// fields; a `Real(NaN)` field is looked up the way [`Btree::index_insert`] stores it.
    fn seek_index_entry(
        &mut self,
        cursor: &mut Self::Cursor,
        key: &[Value],
        rowid: i64,
    ) -> Result<bool>;

    /// Whether the cursor is positioned on an existing entry.
    fn is_valid(&mut self, cursor: &mut Self::Cursor) -> Result<bool>;
    /// Rowid of the current entry (index cursors: the rowid suffix).
    fn rowid(&mut self, cursor: &mut Self::Cursor) -> Result<i64>;
    /// Table cursors: the current entry's payload (all overflow pages included) into `out`.
    fn payload(&mut self, cursor: &mut Self::Cursor, out: &mut Vec<u8>) -> Result<()>;
    /// Index cursors: the current entry's declared key fields (without the rowid) into `out`.
    fn index_key(&mut self, cursor: &mut Self::Cursor, out: &mut Vec<Value>) -> Result<()>;

    /// Table cursors: inserts `(rowid, payload)`, replacing the payload if `rowid` exists, and
    /// positions the cursor on it. Requires `Write`.
    fn table_insert(&mut self, cursor: &mut Self::Cursor, rowid: i64, payload: &[u8])
    -> Result<()>;
    /// Index cursors: inserts `(key, rowid)` and positions the cursor on it; an entry that compares
    /// equal (same rowid, fields equal under the collations) is replaced, so the stored field
    /// values become `key` (e.g. `'KEY'` replaces `'Key'` under NOCASE, as SQLite's overwrite does).
    /// `key.len()` must equal the number of declared fields. Callers never pass `Real(NaN)` (SQLite
    /// has no NaN values, see [`mica_types::Value::real`]); if they do, it orders and may be stored
    /// as NULL. Requires `Write`.
    fn index_insert(&mut self, cursor: &mut Self::Cursor, key: &[Value], rowid: i64) -> Result<()>;
    /// Deletes the current entry; the cursor is left between entries (bookmark semantics).
    /// Requires `Write` and a valid cursor.
    fn delete(&mut self, cursor: &mut Self::Cursor) -> Result<()>;

    /// Largest rowid in the table tree rooted at `root`, if any.
    fn max_rowid(&mut self, root: Pgno) -> Result<Option<i64>>;

    /// Current value of a header meta field. Requires `Read` or `Write`.
    fn meta(&mut self, field: Meta) -> Result<u32>;
    /// Sets a header meta field. Requires `Write`; undone by `rollback`/`rollback_to`.
    fn set_meta(&mut self, field: Meta, value: u32) -> Result<()>;
}

/// Kind of a page in [`PageStat`] (`dbstat.pagetype`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageKind {
    /// Interior b-tree page (`internal`).
    Internal,
    /// Leaf b-tree page (`leaf`).
    Leaf,
    /// Overflow page (`overflow`).
    Overflow,
}

/// Physical statistics of one page of a tree, with the meaning of the same-named columns of
/// SQLite's `dbstat` virtual table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageStat {
    /// `dbstat.path`: position of the page in the tree.
    pub path: String,
    pub pgno: Pgno,
    pub kind: PageKind,
    pub ncell: u32,
    pub payload: u32,
    pub unused: u32,
    pub mx_payload: u32,
}

/// Physical diagnostics of a real, page-based B-tree. The reference model has no pages and does
/// not implement this trait; correctness is judged against O2 (`PRAGMA integrity_check` on the same
/// file) and the O2i `dbstat` build (gate E3), not by the model-based suites.
pub trait Diagnostics: Btree {
    /// Verifies the structure of the trees rooted at `roots` and of the whole file (page
    /// accounting, freelist, overflow chains, cell order and bounds). Returns at most `max_errors`
    /// problem descriptions; an empty vector means the file is consistent. Requires `Read` or
    /// `Write`.
    fn integrity_check(&mut self, roots: &[Pgno], max_errors: usize) -> Result<Vec<String>>;
    /// Statistics of every page of the tree rooted at `root`, in `dbstat` order. Requires `Read`
    /// or `Write`.
    fn page_stats(&mut self, root: Pgno) -> Result<Vec<PageStat>>;
}
