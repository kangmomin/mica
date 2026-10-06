//! Transactional page store contract.
//!
//! A [`Pager`] presents the database as numbered fixed-size pages (`1..=page_count`) with
//! single-writer transactions and nested savepoints. Durability, WAL, checkpoints and recovery are
//! the implementation's business (K2/K5); this trait fixes only what the B-tree layer may rely on.
//!
//! # Page 1 header ownership
//! Page 1 starts with the 100-byte database header (fileformat2 §1.3). The pager owns
//! [`PAGER_OWNED_HEADER`] byte ranges: it initializes them when page 1 is first allocated and keeps
//! them current within the transaction (`read(1)` reflects the current `page_count` and freelist
//! count). [`Pager::write`] of page 1 ignores the caller's bytes in those ranges. All other header
//! bytes (schema cookie, schema format, user version, …) and the rest of page 1 belong to the caller.

use std::ops::Range;
use std::rc::Rc;

use mica_types::Result;

/// Page number. Valid pages are `1..=page_count`; 0 is never a page.
pub type Pgno = u32;

/// Immutable, cheaply clonable page image.
pub type PageRef = Rc<[u8]>;

/// Header byte ranges maintained by the pager: magic/page size/versions/reserved/payload fractions
/// (0..24), change counter, database size, freelist trunk and count (24..40), and
/// version-valid-for/library version (92..100).
pub const PAGER_OWNED_HEADER: [Range<usize>; 3] = [0..24, 24..40, 92..100];

/// Offset of the big-endian database size in pages.
pub const HEADER_DB_SIZE: usize = 28;
/// Offset of the big-endian total number of freelist pages.
pub const HEADER_FREELIST_COUNT: usize = 36;

/// Transaction state of a pager (single connection).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxnState {
    /// No transaction.
    None,
    /// Read transaction: a stable snapshot of the last committed state.
    Read,
    /// Write transaction: the read snapshot plus this transaction's changes.
    Write,
}

/// Handle of an open savepoint. Savepoints nest; handles are only valid until released or until
/// the transaction ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SavepointId(pub u32);

/// Transactional page store.
///
/// Errors: calling an operation in the wrong transaction state, or with a released savepoint, is
/// `ResultCode::Misuse`; a page number outside `1..=page_count` is `ResultCode::Corrupt`; a buffer
/// whose length is not `page_size` is `ResultCode::Misuse`. A failed call leaves the transaction
/// state unchanged unless documented otherwise.
pub trait Pager {
    /// Page size in bytes (power of two, 512..=65536).
    fn page_size(&self) -> usize;

    /// Usable bytes per page (`page_size` minus reserved bytes).
    fn usable_size(&self) -> usize;

    /// Current transaction state.
    fn txn_state(&self) -> TxnState;

    /// Starts a read transaction (`None → Read`); a no-op in `Read` or `Write`.
    fn begin_read(&mut self) -> Result<()>;

    /// Starts a write transaction (`None | Read → Write`); `Misuse` if already `Write`.
    fn begin_write(&mut self) -> Result<()>;

    /// Ends the transaction (`→ None`). For a write transaction, `Ok` means every change is durable
    /// under the failure model; on `Err` the outcome is ambiguous and the caller must close and
    /// reopen to learn it (failure model §6.5).
    fn commit(&mut self) -> Result<()>;

    /// Ends the transaction (`→ None`), discarding all of its changes.
    fn rollback(&mut self) -> Result<()>;

    /// Pages in the database as seen by the current transaction. Requires `Read` or `Write`.
    /// Never decreases within a transaction except by rolling back.
    fn page_count(&mut self) -> Result<Pgno>;

    /// Number of pages on the freelist as seen by the current transaction.
    fn freelist_count(&mut self) -> Result<u32>;

    /// Current image of page `pgno`. Requires `Read` or `Write`. The content of a page that is on
    /// the freelist is unspecified.
    fn read(&mut self, pgno: Pgno) -> Result<PageRef>;

    /// Replaces page `pgno` with `data` (exactly `page_size` bytes). Requires `Write`.
    fn write(&mut self, pgno: Pgno, data: &[u8]) -> Result<()>;

    /// Returns a page for the caller's exclusive use, zero-filled (page 1 is instead initialized
    /// with a valid empty-database header). Reuses a freelist page when `freelist_count > 0` and
    /// grows the database only when the freelist is empty. Requires `Write`.
    fn allocate(&mut self) -> Result<Pgno>;

    /// Puts page `pgno` (≥ 2, not already free) on the freelist. Requires `Write`.
    fn free(&mut self, pgno: Pgno) -> Result<()>;

    /// Opens a savepoint nested inside every open savepoint. Requires `Write`.
    fn savepoint(&mut self) -> Result<SavepointId>;

    /// Releases `sp` and every savepoint opened after it, keeping their changes.
    fn release(&mut self, sp: SavepointId) -> Result<()>;

    /// Restores pages, `page_count` and the freelist to their state when `sp` was opened. `sp`
    /// stays open; savepoints opened after it are released.
    fn rollback_to(&mut self, sp: SavepointId) -> Result<()>;
}
