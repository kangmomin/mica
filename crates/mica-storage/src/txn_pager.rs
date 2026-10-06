//! Transactional pages with SQLite's DELETE-mode rollback journal.
//!
//! Clean pages have a bounded cache. Dirty pages and savepoint snapshots use
//! copy-on-write shared images and stay in memory until the transaction ends. Nested
//! savepoints record only changes made after their creation.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::pager::{PAGER_OWNED_HEADER, PageRef, Pager, Pgno, SavepointId, TxnState};
use crate::vfs::{OpenOptions, Vfs, VfsFile};
use mica_types::{Error, Result, ResultCode};

const MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
const SECTOR: usize = 4096;
static NEXT_SAVEPOINT: AtomicU32 = AtomicU32::new(0);

#[cfg(test)]
std::thread_local! {
    // SQLite exposes the same facility through SQLITE_TESTCTRL_PENDING_BYTE.
    static PENDING_BYTE: std::cell::Cell<u32> = const { std::cell::Cell::new(0x4000_0000) };
}

pub(crate) fn pending_byte_page(page_size: usize) -> Pgno {
    #[cfg(test)]
    let offset = PENDING_BYTE.get();
    #[cfg(not(test))]
    let offset = 0x4000_0000u32;
    offset / page_size as u32 + 1
}

pub(crate) fn corrupt(message: &str) -> Error {
    Error::new(ResultCode::Corrupt, message)
}
pub(crate) fn misuse(message: &str) -> Error {
    Error::new(ResultCode::Misuse, message)
}
pub(crate) fn u32_at(bytes: &[u8], offset: usize) -> Result<u32> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| corrupt("offset overflow"))?;
    let b = bytes
        .get(offset..end)
        .ok_or_else(|| corrupt("truncated integer"))?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}
pub(crate) fn set_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}
fn geometry(ps: usize, reserved: usize) -> bool {
    (512..=65536).contains(&ps) && ps.is_power_of_two() && reserved <= 255 && ps - reserved >= 480
}
fn checksum(bytes: &[u8], nonce: u32) -> u32 {
    // sqlite3.c:58930: sparse checksum excludes offset zero and the page number.
    let mut sum = nonce;
    let mut pos = bytes.len().saturating_sub(200);
    while pos > 0 {
        sum = sum.wrapping_add(u32::from(bytes[pos]));
        pos = pos.saturating_sub(200);
    }
    sum
}
fn read_exact<F: VfsFile>(f: &mut F, offset: u64, out: &mut [u8]) -> Result<()> {
    if f.read_at(offset, out)? != out.len() {
        return Err(corrupt("truncated database page"));
    }
    Ok(())
}

fn read_journal_exact<F: VfsFile>(file: &mut F, offset: u64, out: &mut [u8]) -> Result<()> {
    // readSuperJournal/pager_delsuper propagate SQLITE_IOERR_SHORT_READ
    // (sqlite3.c:58011-58019,59265), rather than treating it as corruption.
    if file.read_at(offset, out)? != out.len() {
        return Err(Error::new(ResultCode::IoErr, "short super-journal read"));
    }
    Ok(())
}

// readSuperJournal, sqlite3.c:57998-58050. An invalid trailer means ordinary
// rollback, while a valid nonempty name may identify an already committed txn.
fn read_super_journal<F: VfsFile>(journal: &mut F) -> Result<Option<Vec<u8>>> {
    let size = journal.size()?;
    if size < 16 {
        return Ok(None);
    }
    let mut tail = [0; 16];
    read_journal_exact(journal, size - 16, &mut tail)?;
    let len = u32_at(&tail, 0)? as usize;
    if tail[8..] != MAGIC || !(1..=512).contains(&len) || len as u64 > size - 16 {
        return Ok(None);
    }
    let mut name = vec![0; len];
    read_journal_exact(journal, size - 16 - len as u64, &mut name)?;
    let sum = name
        .iter()
        .fold(0u32, |sum, b| sum.wrapping_add(i32::from(*b as i8) as u32));
    if sum != u32_at(&tail, 4)? {
        return Ok(None);
    }
    name.truncate(name.iter().position(|b| *b == 0).unwrap_or(name.len()));
    Ok((!name.is_empty()).then_some(name))
}

#[derive(Default)]
struct Image {
    count: Pgno,
    head: Pgno,
    free: BTreeSet<Pgno>,
    dirty: BTreeMap<Pgno, PageRef>,
}

/// A single exclusively opened SQLite database over any [`Vfs`].
/// All mutations are buffered; dropping an uncommitted pager leaves the file alone.
/// After a commit I/O error, close and reopen to resolve the ambiguous outcome.
/// New files advertise WAL format, but commits currently use rollback journals.
/// Nonempty WAL sidecars are refused; auto-vacuum is outside the write scope.
pub struct TxnPager<V: Vfs> {
    vfs: V,
    file: V::File,
    path: String,
    page_size: usize,
    reserved: usize,
    cache_pages: usize,
    clean: BTreeMap<Pgno, PageRef>,
    fifo: VecDeque<Pgno>,
    state: TxnState,
    base_count: Pgno,
    base_head: Pgno,
    free_undo: BTreeMap<Pgno, bool>,
    view: Image,
    savepoints: Vec<Savepoint>,
    undo: Vec<Undo>,
    poisoned: bool,
    // Diagnostics may read damaged freelists; writes still reject them.
    freelist_error: Option<Error>,
}

struct Savepoint {
    id: SavepointId,
    count: Pgno,
    head: Pgno,
    undo: usize,
    dirty: BTreeSet<Pgno>,
}
enum Undo {
    Dirty(Pgno, Option<PageRef>),
    Free(Pgno, bool),
}

impl<V: Vfs> TxnPager<V> {
    /// Opens a file and recovers any hot rollback journal before interpreting its
    /// header. Existing files supply their geometry; arguments apply to empty files.
    pub fn open(
        vfs: V,
        path: &str,
        create: bool,
        page_size: usize,
        reserved: usize,
        cache_pages: usize,
    ) -> Result<Self> {
        let pager =
            Self::open_for_diagnostics(vfs, path, create, page_size, reserved, cache_pages)?;
        if let Some(error) = &pager.freelist_error {
            return Err(error.clone());
        }
        Ok(pager)
    }

    /// Opens a read-capable pager even when the freelist is corrupt, so the
    /// diagnostic B-tree walk can report its defects. The ordinary `open`
    /// contract is unchanged, and `begin_write` rejects the saved error before
    /// changing any state. SQLite reads the freelist during integrity checking
    /// or allocation, not lockBtree (sqlite3.c:73332-73529,80667-80741).
    pub fn open_for_diagnostics(
        vfs: V,
        path: &str,
        create: bool,
        page_size: usize,
        reserved: usize,
        cache_pages: usize,
    ) -> Result<Self> {
        // sqlite3PagerOpen, sqlite3.c:61455-61495: every later name (journal, WAL,
        // super-journal) derives from the full pathname, not the caller's spelling.
        let path = vfs.full_path(path)?;
        let file = vfs.open(
            &path,
            OpenOptions {
                create,
                exclusive: true,
            },
        )?;
        let mut p = Self {
            vfs,
            file,
            path,
            page_size,
            reserved,
            cache_pages,
            clean: BTreeMap::new(),
            fifo: VecDeque::new(),
            state: TxnState::None,
            base_count: 0,
            base_head: 0,
            free_undo: BTreeMap::new(),
            view: Image::default(),
            savepoints: Vec::new(),
            undo: Vec::new(),
            poisoned: false,
            freelist_error: None,
        };
        let wal = format!("{}-wal", p.path);
        // Do not alter a potentially newer database before detecting its WAL.
        if p.vfs.exists(&wal)? && p.vfs.open(&wal, OpenOptions::default())?.size()? != 0 {
            return Err(Error::new(
                ResultCode::CantOpen,
                format!("nonempty WAL file is not supported: {wal}"),
            ));
        }
        // SQLite replays a hot rollback journal before opening WAL:
        // sqlite3.c:61936–62030, 62106 (sqlite3PagerSharedLock).
        p.recover()?;
        let size = p.file.size()?;
        if size == 0 {
            if !geometry(page_size, reserved) {
                return Err(misuse("invalid page geometry"));
            }
        } else {
            let mut header = [0u8; 100];
            read_exact(&mut p.file, 0, &mut header)?;
            if &header[..16] != b"SQLite format 3\0" {
                return Err(corrupt("invalid database header"));
            }
            let encoded = u16::from_be_bytes([header[16], header[17]]);
            p.page_size = if encoded == 1 {
                65536
            } else {
                usize::from(encoded)
            };
            p.reserved = usize::from(header[20]);
            if !geometry(p.page_size, p.reserved) || header[21..24] != [64, 32, 32] {
                return Err(corrupt("invalid database geometry"));
            }
            // lockBtree, sqlite3.c:73395-73400: zero is accepted. A newer write
            // version is readable; the engine guards writes before beginning one.
            if header[19] > 2 {
                return Err(Error::new(
                    ResultCode::CantOpen,
                    "unsupported database file format version",
                ));
            }
            let physical = size / p.page_size as u64;
            if !size.is_multiple_of(p.page_size as u64) || physical > u64::from(u32::MAX) {
                return Err(corrupt("invalid database length"));
            }
            let declared = u32_at(&header, 28)?;
            let count = if declared != 0 && u32_at(&header, 24)? == u32_at(&header, 92)? {
                if u64::from(declared) > physical {
                    return Err(corrupt("database shorter than header size"));
                }
                declared
            } else {
                physical as u32
            };
            p.view.count = count;
            p.view.head = u32_at(&header, 32)?;
            match p.read_freelist(u32_at(&header, 36)?) {
                Ok(free) => p.view.free = free,
                Err(error) if error.code == ResultCode::Corrupt => p.freelist_error = Some(error),
                Err(error) => return Err(error),
            }
            p.base_count = count;
            p.base_head = p.view.head;
        }
        Ok(p)
    }

    /// VFS path used by this handle, useful when closing and reopening it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Gives up the pager but keeps its open database file, so a caller can reopen the same
    /// database without closing the handle (and releasing the lock an exclusive handle holds).
    pub fn into_file(self) -> V::File {
        self.file
    }

    fn healthy(&self) -> Result<()> {
        if self.poisoned {
            Err(Error::new(
                ResultCode::IoErr,
                "commit failed; close and reopen the pager",
            ))
        } else {
            Ok(())
        }
    }
    fn require_txn(&self) -> Result<()> {
        self.healthy()?;
        if self.state == TxnState::None {
            Err(misuse("no transaction"))
        } else {
            Ok(())
        }
    }
    fn require_write(&self) -> Result<()> {
        self.healthy()?;
        if self.state != TxnState::Write {
            Err(misuse("no write transaction"))
        } else {
            Ok(())
        }
    }
    fn check_page(&self, pgno: Pgno) -> Result<()> {
        // sqlite3.c:76783,80043,81137: PENDING_BYTE_PAGE is never content.
        if pgno == pending_byte_page(self.page_size) {
            return Err(corrupt("reference to lock-byte page"));
        }
        if pgno == 0 || pgno > self.view.count {
            Err(corrupt("page number out of range"))
        } else {
            Ok(())
        }
    }
    fn raw(&mut self, pgno: Pgno) -> Result<PageRef> {
        self.check_page(pgno)?;
        if let Some(data) = self.view.dirty.get(&pgno).or_else(|| self.clean.get(&pgno)) {
            return Ok(data.clone());
        }
        let mut data = vec![0; self.page_size];
        read_exact(
            &mut self.file,
            u64::from(pgno - 1) * self.page_size as u64,
            &mut data,
        )?;
        let data: PageRef = data.into();
        if self.cache_pages > 0 {
            while self.clean.len() >= self.cache_pages {
                if let Some(old) = self.fifo.pop_front() {
                    self.clean.remove(&old);
                } else {
                    break;
                }
            }
            self.fifo.push_back(pgno);
            self.clean.insert(pgno, data.clone());
        }
        Ok(data)
    }
    fn read_freelist(&mut self, expected: u32) -> Result<BTreeSet<Pgno>> {
        if expected >= self.view.count && expected != 0 {
            return Err(corrupt("freelist count outside database"));
        }
        let mut seen = BTreeSet::new();
        let mut trunk = self.view.head;
        while trunk != 0 {
            if trunk == 1 || !seen.insert(trunk) {
                return Err(corrupt("freelist cycle or duplicate"));
            }
            let page = self.raw(trunk)?;
            let n = u32_at(&page, 4)? as usize;
            // Read all legal slots; writers leave six slots unused for pre-3.6.0 readers.
            // sqlite3.c:76602 and 76884–76908.
            if n > self.usable_size() / 4 - 2 {
                return Err(corrupt("oversized freelist trunk"));
            }
            for i in 0..n {
                let leaf = u32_at(&page, 8 + 4 * i)?;
                self.check_page(leaf)?;
                if leaf == 1 || !seen.insert(leaf) {
                    return Err(corrupt("freelist duplicate"));
                }
            }
            trunk = u32_at(&page, 0)?;
            if seen.len() > expected as usize {
                return Err(corrupt("freelist count mismatch"));
            }
        }
        if seen.len() != expected as usize {
            return Err(corrupt("freelist count mismatch"));
        }
        Ok(seen)
    }
    fn dirty(&mut self, pgno: Pgno, page: &[u8]) {
        if self
            .view
            .dirty
            .get(&pgno)
            .is_some_and(|old| old.as_ref() == page)
        {
            return;
        }
        // subjRequiresPage/subjournalPageIfRequired (sqlite3.c:57765,61253):
        // keep the first pre-image per page in a statement/savepoint, including
        // absence from the dirty map when rollback should read the original file.
        if let Some(frame) = self.savepoints.last_mut()
            && frame.dirty.insert(pgno)
        {
            self.undo
                .push(Undo::Dirty(pgno, self.view.dirty.get(&pgno).cloned()));
        }
        if let Some(current) = self.view.dirty.get_mut(&pgno) {
            std::rc::Rc::make_mut(current).copy_from_slice(page);
        } else {
            self.view.dirty.insert(pgno, page.into());
        }
    }
    fn free_member(&mut self, pgno: Pgno, free: bool) {
        let old = if free {
            !self.view.free.insert(pgno)
        } else {
            self.view.free.remove(&pgno)
        };
        if old != free {
            self.free_undo.entry(pgno).or_insert(old);
            if !self.savepoints.is_empty() {
                self.undo.push(Undo::Free(pgno, old));
            }
        }
    }
    fn sync_header(&mut self) -> Result<()> {
        if self.view.count == 0 {
            return Ok(());
        }
        let mut page = self.raw(1)?.to_vec();
        set_u32(&mut page, 28, self.view.count);
        set_u32(&mut page, 32, self.view.head);
        set_u32(&mut page, 36, self.view.free.len() as u32);
        self.dirty(1, &page);
        Ok(())
    }
    fn new_page1(&self) -> Vec<u8> {
        let mut page = vec![0; self.page_size];
        page[..16].copy_from_slice(b"SQLite format 3\0");
        let size = if self.page_size == 65536 {
            1
        } else {
            self.page_size as u16
        };
        page[16..18].copy_from_slice(&size.to_be_bytes());
        page[18..24].copy_from_slice(&[2, 2, self.reserved as u8, 64, 32, 32]);
        set_u32(&mut page, 96, 3_045_001);
        page
    }
    fn journal_path(&self) -> String {
        format!("{}-journal", self.path)
    }

    fn durable_commit(&mut self) -> Result<()> {
        if self.view.dirty.is_empty() {
            return Ok(());
        }
        let mut page = self.raw(1)?.to_vec();
        let counter = u32_at(&page, 24)?.wrapping_add(1);
        set_u32(&mut page, 24, counter);
        set_u32(&mut page, 92, counter);
        set_u32(&mut page, 96, 3_045_001);
        self.dirty(1, &page);
        let path = self.journal_path();
        let mut j = self.vfs.open(
            &path,
            OpenOptions {
                create: true,
                exclusive: false,
            },
        )?;
        j.truncate(0)?;
        let nonce = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish() as u32;
        let mut header = vec![0; SECTOR];
        set_u32(&mut header, 12, nonce);
        set_u32(&mut header, 16, self.base_count);
        set_u32(&mut header, 20, SECTOR as u32);
        set_u32(&mut header, 24, self.page_size as u32);
        j.write_at(0, &header)?;
        let mut offset = SECTOR as u64;
        let mut original = vec![0; self.page_size];
        // SQLite journals original sector neighbours too (sqlite3.c:62800–62883).
        // Include neighbours of appended pages, whose sector may straddle EOF.
        let per_sector = (SECTOR / self.page_size).max(1) as u32;
        let mut journaled = BTreeSet::new();
        for &pgno in self.view.dirty.keys() {
            let first = ((pgno - 1) / per_sector) * per_sector + 1;
            let last = first.saturating_add(per_sector - 1).min(self.base_count);
            // sqlite3.c:62848-62852: the reserved page is not a sector
            // neighbour to journal; its number terminates journal playback.
            journaled.extend((first..=last).filter(|pg| *pg != pending_byte_page(self.page_size)));
        }
        for &pgno in &journaled {
            read_exact(
                &mut self.file,
                u64::from(pgno - 1) * self.page_size as u64,
                &mut original,
            )?;
            j.write_at(offset, &pgno.to_be_bytes())?;
            j.write_at(offset + 4, &original)?;
            j.write_at(
                offset + 4 + self.page_size as u64,
                &checksum(&original, nonce).to_be_bytes(),
            )?;
            offset += self.page_size as u64 + 8;
        }
        // SQLite FULL-sync ordering, sqlite3.c:61013–61043: publish magic only
        // after the journal body and original size are durable.
        j.sync()?;
        header[..8].copy_from_slice(&MAGIC);
        set_u32(&mut header, 8, journaled.len() as u32);
        j.write_at(0, &header[..12])?;
        j.sync()?;
        self.vfs.sync_dir(&path)?;
        for (&pgno, data) in &self.view.dirty {
            self.file
                .write_at(u64::from(pgno - 1) * self.page_size as u64, data)?;
        }
        let size = u64::from(self.view.count) * self.page_size as u64;
        if self.file.size()? != size {
            self.file.truncate(size)?;
        }
        self.file.sync()?;
        // The journal directory sync above also durably creates a new database:
        // both names have the same parent. Page writes do not change that namespace.
        drop(j);
        self.vfs.delete(&path)?;
        self.vfs.sync_dir(&path)?;
        Ok(())
    }

    fn journal_exists(&self, path: &str) -> Result<bool> {
        // unixAccess(SQLITE_ACCESS_EXISTS), sqlite3.c:44544-44566, for names
        // read from journal content: the lookup itself never fails -- a name
        // stat() cannot look up (too long, a missing directory, ...) is
        // absent -- and a zero-byte regular file is absent. A size lookup must
        // never create a file.
        if !self.vfs.exists(path).unwrap_or(false) {
            return Ok(false);
        }
        Ok(self.vfs.open(path, OpenOptions::default())?.size()? > 0)
    }

    fn delete_super_journal(&self, name: &str) -> Result<()> {
        // pager_delsuper, sqlite3.c:59224-59318: keep the super-journal if
        // any existing child still names it, even if that child is not hot.
        let mut file = self.vfs.open(name, OpenOptions::default())?;
        let size = file.size()?;
        // unixFileSize (41852) treats a one-byte file as empty. unixAccess
        // uses stat instead, so the earlier existence check still sees it.
        let size = if size == 1 { 0 } else { size };
        let no_memory = || Error::new(ResultCode::NoMem, "super-journal is too large");
        // sqlite3Malloc/pager_delsuper, sqlite3.c:30195-30210,59256:
        // the allocation includes 519 bytes of path space and terminators.
        // Reject huge sparse files before a virtual allocation can overcommit.
        if size > 2_147_483_391 - 519 {
            return Err(no_memory());
        }
        let len = usize::try_from(size).map_err(|_| no_memory())?;
        let mut children = Vec::new();
        children.try_reserve_exact(len).map_err(|_| no_memory())?;
        children.resize(len, 0);
        read_journal_exact(&mut file, 0, &mut children)?;
        // SQLite appends NULs: an unterminated final name is still a child.
        for child in children.split(|b| *b == 0) {
            let Ok(child) = std::str::from_utf8(child) else {
                // As with the super pointer, raw non-UTF-8 names cannot be
                // reached through this VFS. Existing such files diverge.
                continue;
            };
            if child.is_empty() || !self.journal_exists(child)? {
                continue;
            }
            let mut journal = self.vfs.open(child, OpenOptions::default())?;
            if read_super_journal(&mut journal)?.as_deref() == Some(name.as_bytes()) {
                return Ok(());
            }
        }
        drop(file);
        // pager_delsuper uses xDelete(syncDir=0), after the child is durable.
        self.vfs.delete(name)
    }

    fn recover(&mut self) -> Result<()> {
        let path = self.journal_path();
        if !self.vfs.exists(&path)? {
            return Ok(());
        }
        let mut j = self.vfs.open(&path, OpenOptions::default())?;
        let size = j.size()?;
        if size == 0 {
            return Ok(());
        }
        // hasHotJournal, sqlite3.c:61841-61857: a journal beside an empty
        // database belongs to an earlier file (or its aborted first write).
        // Unix xAccess ignores zero-length journals; leave those untouched.
        if self.file.size()? == 0 {
            drop(j);
            self.vfs.delete(&path)?;
            self.vfs.sync_dir(&path)?;
            return Ok(());
        }
        // hasHotJournal, sqlite3.c:61859-61883: this check follows the empty
        // database case. PERSIST's zero header must remain untouched.
        let mut first_byte = [0];
        if j.read_at(0, &mut first_byte)? == 0 || first_byte[0] == 0 {
            return Ok(());
        }
        // pagerSyncHotJournal precedes pager_playback, including its
        // super-journal lookup (sqlite3.c:62024-62026).
        j.sync()?;
        // A removed super-journal is the commit point of an attached-database
        // transaction. Its surviving child journal must NOT undo the commit.
        // sqlite3.c:57999–58033 and 59512–59526 (readSuperJournal/playback).
        let super_name = read_super_journal(&mut j)?;
        let committed = match super_name.as_deref() {
            Some(name) => match std::str::from_utf8(name) {
                Ok(name) => !self.journal_exists(name)?,
                // The string-path VFS cannot reach raw non-UTF-8 filenames.
                // A file that really exists under such a name remains a
                // divergence; an absent one is SQLite's committed case.
                Err(_) => true,
            },
            None => false,
        };
        let mut offset = 0u64;
        let mut sector = 512u64;
        let mut ps = self.page_size;
        let mut original_count = 0;
        let mut first = true;
        'headers: loop {
            if committed {
                break;
            }
            let Some(aligned) = offset.div_ceil(sector).checked_mul(sector) else {
                break;
            };
            offset = aligned;
            if offset > size || sector > size - offset {
                break;
            }
            let mut header = [0u8; 28];
            if j.read_at(offset, &mut header)? != header.len() || header[..8] != MAGIC {
                break;
            }
            let mut n = u32_at(&header, 8)? as u64;
            let nonce = u32_at(&header, 12)?;
            if first {
                sector = u64::from(u32_at(&header, 20)?);
                let journal_ps = u32_at(&header, 24)? as usize;
                if journal_ps != 0 {
                    ps = journal_ps;
                }
                if !geometry(ps, 0) || !(32..=65536).contains(&sector) || !sector.is_power_of_two()
                {
                    break;
                }
                // readJournalHdr/pager_playback, sqlite3.c:58363-58380,
                // 59579-59584: the first valid header takes effect even when
                // its declared sector extends beyond EOF.
                original_count = u32_at(&header, 16)?;
                // pager_truncate, sqlite3.c:59354-59367: a partial last
                // page is not padded unless at least a whole page is absent.
                let target = u64::from(original_count) * ps as u64;
                let current = self.file.size()?;
                if current > target {
                    self.file.truncate(target)?;
                } else if target - current >= ps as u64 {
                    self.file.write_at(target - ps as u64, &vec![0; ps])?;
                }
                first = false;
            }
            offset += sector;
            if n == u64::from(u32::MAX) {
                n = size.saturating_sub(offset) / (ps as u64 + 8);
            }
            let mut record = vec![0; ps + 8];
            for _ in 0..n {
                if offset > size || record.len() as u64 > size - offset {
                    break 'headers;
                }
                if j.read_at(offset, &mut record)? != record.len() {
                    break 'headers;
                }
                offset += record.len() as u64;
                let pgno = u32_at(&record, 0)?;
                // Torn record tails terminate playback, as SQLite does (59021–59040).
                if pgno == 0 || pgno == pending_byte_page(ps) {
                    break 'headers;
                }
                if pgno > original_count {
                    continue;
                }
                if u32_at(&record, ps + 4)? != checksum(&record[4..ps + 4], nonce) {
                    break 'headers;
                }
                self.file
                    .write_at(u64::from(pgno - 1) * ps as u64, &record[4..ps + 4])?;
            }
        }
        self.file.sync()?;
        drop(j);
        self.vfs.delete(&path)?;
        self.vfs.sync_dir(&path)?;
        if !committed
            && let Some(name) = super_name
                .as_deref()
                .and_then(|name| std::str::from_utf8(name).ok())
        {
            self.delete_super_journal(name)?;
        }
        Ok(())
    }
}

impl<V: Vfs> Pager for TxnPager<V> {
    fn page_size(&self) -> usize {
        self.page_size
    }
    fn usable_size(&self) -> usize {
        self.page_size - self.reserved
    }
    fn txn_state(&self) -> TxnState {
        self.state
    }
    fn begin_read(&mut self) -> Result<()> {
        self.healthy()?;
        if self.state == TxnState::None {
            self.state = TxnState::Read;
        }
        Ok(())
    }
    fn begin_write(&mut self) -> Result<()> {
        self.healthy()?;
        if self.state == TxnState::Write {
            return Err(misuse("write transaction already open"));
        }
        if let Some(error) = &self.freelist_error {
            return Err(error.clone());
        }
        // sqlite3BtreeBeginTrans, sqlite3.c:73810-73819: legacy writers can
        // leave an invalid size. Repair it before the commit validates it, but
        // do not dirty an already-correct header merely by beginning a write.
        if self.view.count != 0 {
            let page = self.raw(1)?;
            if u32_at(&page, 28)? != self.view.count {
                let mut page = page.to_vec();
                set_u32(&mut page, 28, self.view.count);
                self.dirty(1, &page);
            }
        }
        self.state = TxnState::Write;
        Ok(())
    }
    fn commit(&mut self) -> Result<()> {
        self.require_txn()?;
        if self.state == TxnState::Write {
            if let Err(e) = self.durable_commit() {
                self.poisoned = true;
                self.state = TxnState::None;
                return Err(e);
            }
            self.view.dirty.clear();
            self.base_count = self.view.count;
            self.base_head = self.view.head;
            self.free_undo.clear();
            self.clean.clear();
            self.fifo.clear();
        }
        self.state = TxnState::None;
        self.savepoints.clear();
        self.undo.clear();
        Ok(())
    }
    fn rollback(&mut self) -> Result<()> {
        self.healthy()?;
        self.view.count = self.base_count;
        self.view.head = self.base_head;
        self.view.dirty.clear();
        for (pgno, free) in std::mem::take(&mut self.free_undo) {
            if free {
                self.view.free.insert(pgno);
            } else {
                self.view.free.remove(&pgno);
            }
        }
        self.savepoints.clear();
        self.undo.clear();
        self.state = TxnState::None;
        Ok(())
    }
    fn page_count(&mut self) -> Result<Pgno> {
        self.require_txn()?;
        Ok(self.view.count)
    }
    fn freelist_count(&mut self) -> Result<u32> {
        self.require_txn()?;
        if self.freelist_error.is_some() {
            return u32_at(&self.raw(1)?, 36);
        }
        Ok(self.view.free.len() as u32)
    }
    fn read(&mut self, pgno: Pgno) -> Result<PageRef> {
        self.require_txn()?;
        self.raw(pgno)
    }
    fn write(&mut self, pgno: Pgno, data: &[u8]) -> Result<()> {
        self.require_write()?;
        self.check_page(pgno)?;
        if data.len() != self.page_size {
            return Err(misuse("page buffer has the wrong length"));
        }
        let current = self.raw(pgno)?;
        if data == current.as_ref() {
            return Ok(());
        }
        if pgno == 1 {
            let mut page = data.to_vec();
            for range in PAGER_OWNED_HEADER {
                page[range.clone()].copy_from_slice(&current[range]);
            }
            if page.as_slice() == current.as_ref() {
                return Ok(());
            }
            drop(current);
            self.dirty(pgno, &page);
        } else {
            // raw() returned a shared handle. Drop it before copy-on-write so
            // only actual readers or undo pre-images require another allocation.
            drop(current);
            self.dirty(pgno, data);
        }
        Ok(())
    }
    fn allocate(&mut self) -> Result<Pgno> {
        self.require_write()?;
        let pgno = if self.view.head != 0 {
            let head = self.view.head;
            let mut trunk = self.raw(head)?.to_vec();
            let n = u32_at(&trunk, 4)? as usize;
            if n > self.usable_size() / 4 - 2 {
                return Err(corrupt("oversized freelist trunk"));
            }
            if n == 0 {
                self.view.head = u32_at(&trunk, 0)?;
                head
            } else {
                let page = u32_at(&trunk, 8 + 4 * (n - 1))?;
                set_u32(&mut trunk, 4, (n - 1) as u32);
                self.dirty(head, &trunk);
                page
            }
        } else {
            let next = self
                .view
                .count
                .checked_add(1)
                .ok_or_else(|| Error::new(ResultCode::Full, "database full"))?;
            // sqlite3.c:76747-76748: count the lock-byte page but never hand
            // it out. Extending past it leaves a zero-filled hole in the file.
            self.view.count = next
                .checked_add(u32::from(next == pending_byte_page(self.page_size)))
                .ok_or_else(|| Error::new(ResultCode::Full, "database full"))?;
            self.view.count
        };
        self.free_member(pgno, false);
        let page = if pgno == 1 {
            self.new_page1()
        } else {
            vec![0; self.page_size]
        };
        self.dirty(pgno, &page);
        self.sync_header()?;
        Ok(pgno)
    }
    fn free(&mut self, pgno: Pgno) -> Result<()> {
        self.require_write()?;
        self.check_page(pgno)?;
        if pgno == 1 || self.view.free.contains(&pgno) {
            return Err(misuse("page cannot be freed"));
        }
        if self.view.head != 0 {
            let head = self.view.head;
            let mut trunk = self.raw(head)?.to_vec();
            let n = u32_at(&trunk, 4)? as usize;
            if n < self.usable_size() / 4 - 8 {
                set_u32(&mut trunk, 8 + 4 * n, pgno);
                set_u32(&mut trunk, 4, (n + 1) as u32);
                self.dirty(head, &trunk);
                self.free_member(pgno, true);
                return self.sync_header();
            }
        }
        let mut trunk = vec![0; self.page_size];
        set_u32(&mut trunk, 0, self.view.head);
        self.dirty(pgno, &trunk);
        self.view.head = pgno;
        self.free_member(pgno, true);
        self.sync_header()
    }
    fn savepoint(&mut self) -> Result<SavepointId> {
        self.require_write()?;
        let id = NEXT_SAVEPOINT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::new(ResultCode::Full, "savepoint handles exhausted"))?
            + 1;
        let id = SavepointId(id);
        self.savepoints.push(Savepoint {
            id,
            count: self.view.count,
            head: self.view.head,
            undo: self.undo.len(),
            dirty: BTreeSet::new(),
        });
        Ok(id)
    }
    fn release(&mut self, sp: SavepointId) -> Result<()> {
        self.require_write()?;
        let i = self
            .savepoints
            .iter()
            .position(|frame| frame.id == sp)
            .ok_or_else(|| misuse("unknown savepoint"))?;
        let start = self.savepoints[i].undo;
        self.savepoints.truncate(i);
        if let Some(parent) = self.savepoints.last_mut() {
            // Released children no longer need their intermediate images. Keep
            // only the earliest image still needed by the surviving parent.
            for undo in self.undo.split_off(start) {
                let keep = match &undo {
                    Undo::Dirty(pgno, _) => parent.dirty.insert(*pgno),
                    Undo::Free(..) => true,
                };
                if keep {
                    self.undo.push(undo);
                }
            }
        } else {
            self.undo.clear();
        }
        Ok(())
    }
    fn rollback_to(&mut self, sp: SavepointId) -> Result<()> {
        self.require_write()?;
        let i = self
            .savepoints
            .iter()
            .position(|frame| frame.id == sp)
            .ok_or_else(|| misuse("unknown savepoint"))?;
        let frame = &self.savepoints[i];
        self.view.count = frame.count;
        self.view.head = frame.head;
        while self.undo.len() > frame.undo {
            match self.undo.pop() {
                Some(Undo::Dirty(pgno, Some(page))) => {
                    self.view.dirty.insert(pgno, page);
                }
                Some(Undo::Dirty(pgno, None)) => {
                    self.view.dirty.remove(&pgno);
                }
                Some(Undo::Free(pgno, true)) => {
                    self.view.free.insert(pgno);
                }
                Some(Undo::Free(pgno, false)) => {
                    self.view.free.remove(&pgno);
                }
                None => break,
            }
        }
        self.savepoints.truncate(i + 1);
        self.savepoints[i].dirty.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
