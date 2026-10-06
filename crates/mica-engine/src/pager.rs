//! Shared access to pager diagnostics without extending the frozen B-tree API.

use mica_storage::{
    pager::{PageRef, Pager, Pgno, SavepointId, TxnState},
    txn_pager::TxnPager,
    vfs::{Vfs, VfsFile},
};
use mica_types::Result;
use std::{cell::RefCell, rc::Rc};

/// Reserve the file at sqlite3_open time, but interpret it only on schema access.
pub(crate) struct EnginePager<V: Vfs> {
    source: DeferredVfs<V>,
    options: crate::OpenOptions,
    inner: Option<TxnPager<DeferredVfs<V>>>,
    failure: Option<crate::Error>,
}

struct DeferredVfs<V: Vfs> {
    vfs: Rc<V>,
    path: String,
    file: Rc<RefCell<Option<V::File>>>,
    page_size: usize,
}
impl<V: Vfs> Clone for DeferredVfs<V> {
    fn clone(&self) -> Self {
        Self {
            vfs: Rc::clone(&self.vfs),
            path: self.path.clone(),
            file: Rc::clone(&self.file),
            page_size: self.page_size,
        }
    }
}
struct SqliteFile<F: VfsFile> {
    file: F,
    page_size: Option<usize>,
}
impl<F: VfsFile> VfsFile for SqliteFile<F> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let read = self.file.read_at(offset, buf)?;
        if self.page_size.is_some() && read < buf.len() {
            // sqlite3.c:59708-59782,59982-59996: a partial final database
            // page is zero-filled. The frozen pager requires whole-page reads.
            let available = self.size()?.saturating_sub(offset).min(buf.len() as u64) as usize;
            if let Some(padding) = buf.get_mut(read..available) {
                padding.fill(0);
            }
            return Ok(available.max(read));
        }
        Ok(read)
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        self.file.write_at(offset, data)?;
        // Round with the page size the header now records: hot-journal playback can restore a
        // page 1 of another size than the one read at open (readJournalHdr sqlite3.c:58363-58367,
        // lockBtree 73458-73473 adopts the size found in page 1).
        if let Some(page_size) = &mut self.page_size
            && let Some(field) = 16u64
                .checked_sub(offset)
                .and_then(|start| data.get(start as usize..start as usize + 2))
        {
            let size = match u16::from_be_bytes([field[0], field[1]]) {
                1 => 65536,
                n => usize::from(n),
            };
            if (512..=65536).contains(&size) && size.is_power_of_two() {
                *page_size = size;
            }
        }
        Ok(())
    }
    fn sync(&mut self) -> Result<()> {
        self.file.sync()
    }
    fn truncate(&mut self, len: u64) -> Result<()> {
        self.file.truncate(len)
    }
    fn size(&mut self) -> Result<u64> {
        let size = self.file.size()?;
        if let Some(page_size) = self.page_size {
            // unixFileSize, sqlite3.c:41845-41852 (ticket #3260): the single
            // sentinel byte left by some filesystems represents an empty DB.
            if size == 1 {
                return Ok(0);
            }
            let page_size = page_size as u64;
            return size
                .checked_add(page_size - 1)
                .map(|n| n / page_size * page_size)
                .ok_or_else(|| {
                    crate::Error::new(crate::ResultCode::Full, "database or disk is full")
                });
        }
        Ok(size)
    }
}
impl<V: Vfs> Vfs for DeferredVfs<V> {
    type File = SqliteFile<V::File>;
    fn current_time(&self) -> Result<i64> {
        self.vfs.current_time()
    }
    fn local_time(&self, unix_seconds: i64) -> Result<mica_types::datetime::LocalTime> {
        self.vfs.local_time(unix_seconds)
    }
    fn open(&self, path: &str, options: mica_storage::vfs::OpenOptions) -> Result<Self::File> {
        let main = path == self.path;
        let file = if main {
            self.file.borrow_mut().take()
        } else {
            None
        };
        Ok(SqliteFile {
            file: match file {
                Some(file) => file,
                None => self.vfs.open(path, options)?,
            },
            page_size: main.then_some(self.page_size),
        })
    }
    fn delete(&self, path: &str) -> Result<()> {
        self.vfs.delete(path)
    }
    fn exists(&self, path: &str) -> Result<bool> {
        self.vfs.exists(path)
    }
    fn sync_dir(&self, path: &str) -> Result<()> {
        self.vfs.sync_dir(path)
    }
    fn full_path(&self, path: &str) -> Result<String> {
        // The reserved file's path was resolved when it was opened; resolving it again could
        // name another file and break the handoff in `open`.
        if path == self.path {
            Ok(path.to_owned())
        } else {
            self.vfs.full_path(path)
        }
    }
}

pub(crate) fn database_error(error: crate::Error) -> crate::Error {
    match error.message.as_str() {
        "invalid database header"
        | "invalid database geometry"
        | "unsupported database file format version" => {
            crate::Error::new(crate::ResultCode::NotADb, "file is not a database")
        }
        // moveToRoot/moveToChild (sqlite3.c:75473-75477,75611,76219-76222):
        // a schema root's physical kind/layout is disk corruption. The storage
        // API retains its Misuse contract for callers supplying the wrong kind.
        // moveToRoot, sqlite3.c:75574-75595: missing/out-of-range roots in
        // a stored schema are damaged files, not misuse of the storage API.
        "cursor kind does not match tree"
        | "index KeySpec mismatch"
        | "max_rowid on index"
        | "no such tree"
            if error.code == crate::ResultCode::Misuse =>
        {
            crate::corrupt()
        }
        _ if error.code == crate::ResultCode::Corrupt
            && !error.message.starts_with("malformed database schema (") =>
        {
            crate::corrupt()
        }
        _ => error,
    }
}

impl<V: Vfs> EnginePager<V> {
    pub(crate) fn vfs(&self) -> Rc<V> {
        Rc::clone(&self.source.vfs)
    }
    pub(crate) fn new(vfs: V, path: &str, options: crate::OpenOptions) -> Result<Self> {
        // sqlite3PagerOpen, sqlite3.c:61455-61495: the database is known by its full pathname.
        let path = vfs.full_path(path)?;
        let mut file = vfs.open(
            &path,
            mica_storage::vfs::OpenOptions {
                create: options.create,
                exclusive: true,
            },
        )?;
        let mut header = [0; 100];
        file.read_at(0, &mut header)?;
        let encoded = u16::from_be_bytes([header[16], header[17]]);
        let size = if encoded == 1 {
            65536
        } else {
            usize::from(encoded)
        };
        // sqlite3BtreeOpen (sqlite3.c:72760-72803) reads geometry without validating the header. Even
        // PRAGMA page_size on a corrupt database can report the encoded size.
        let page_size = if (512..=65536).contains(&size) && size.is_power_of_two() {
            size
        } else {
            options.page_size as usize
        };
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(crate::Error::new(
                crate::ResultCode::Misuse,
                "invalid page geometry",
            ));
        }
        Ok(Self {
            source: DeferredVfs {
                vfs: Rc::new(vfs),
                path,
                file: Rc::new(RefCell::new(Some(file))),
                page_size,
            },
            options,
            inner: None,
            failure: None,
        })
    }
    fn opened(&mut self) -> Result<&mut TxnPager<DeferredVfs<V>>> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        if self.inner.is_none() {
            match TxnPager::open_for_diagnostics(
                self.source.clone(),
                &self.source.path,
                self.options.create,
                self.source.page_size,
                0,
                self.options.cache_pages,
            ) {
                Ok(pager) => self.inner = Some(pager),
                Err(error) => {
                    let error = database_error(error);
                    self.failure = Some(error.clone());
                    return Err(error);
                }
            }
        }
        self.inner.as_mut().ok_or_else(crate::corrupt)
    }
    fn set_empty_page_size(&mut self, size: u32) -> Result<bool> {
        // sqlite3BtreeSetPageSize, sqlite3.c:73146-73189: only a database
        // with no allocated pages can adopt a new geometry without VACUUM.
        if !(512..=65536).contains(&size) || !size.is_power_of_two() {
            return Ok(false);
        }
        let empty = if let Some(pager) = &mut self.inner {
            let idle = pager.txn_state() == TxnState::None;
            if idle {
                pager.begin_read()?;
            }
            let count = pager.page_count();
            if idle {
                pager.commit()?;
            }
            count? == 0
        } else if let Some(file) = &mut *self.source.file.borrow_mut() {
            file.size()? <= 1
        } else {
            false
        };
        if !empty {
            return Ok(false);
        }
        // Keep the reserved file, and the lock an exclusive handle holds for the connection's
        // lifetime: closing and reopening it would let another connection change the database
        // this connection has already read.
        if let Some(pager) = self.inner.take() {
            *self.source.file.borrow_mut() = Some(pager.into_file().file);
        }
        self.source.page_size = size as usize;
        self.options.page_size = size;
        Ok(true)
    }
}

macro_rules! pager_forward {
    ($($name:ident ($($arg:ident: $ty:ty),*) -> $result:ty;)+) => {
        $(fn $name(&mut self, $($arg: $ty),*) -> Result<$result> {
            self.opened()?.$name($($arg),*).map_err(database_error)
        })+
    };
}
impl<V: Vfs> Pager for EnginePager<V> {
    fn page_size(&self) -> usize {
        self.inner
            .as_ref()
            .map_or(self.source.page_size, Pager::page_size)
    }
    fn usable_size(&self) -> usize {
        self.inner
            .as_ref()
            .map_or(self.source.page_size, Pager::usable_size)
    }
    fn txn_state(&self) -> TxnState {
        self.inner.as_ref().map_or(TxnState::None, Pager::txn_state)
    }
    fn commit(&mut self) -> Result<()> {
        self.inner
            .as_mut()
            .map_or(Ok(()), Pager::commit)
            .map_err(database_error)
    }
    fn rollback(&mut self) -> Result<()> {
        self.inner
            .as_mut()
            .map_or(Ok(()), Pager::rollback)
            .map_err(database_error)
    }
    fn begin_write(&mut self) -> Result<()> {
        let pager = self.opened()?;
        let started = pager.txn_state() == TxnState::None;
        pager.begin_read().map_err(database_error)?;
        let writable = (|| {
            // lockBtree, sqlite3.c:73395-73400: check the recovered page one,
            // before begin_write can dirty even an inconsistent page count.
            if pager.page_count()? != 0 && pager.read(1)?.get(18).is_some_and(|v| *v > 2) {
                return Err(crate::Error::new(
                    crate::ResultCode::ReadOnly,
                    "attempt to write a readonly database",
                ));
            }
            Ok(())
        })();
        if let Err(error) = writable {
            if started {
                pager.commit().map_err(database_error)?;
            }
            return Err(database_error(error));
        }
        pager.begin_write().map_err(database_error)
    }
    pager_forward! {
        begin_read() -> ();
        page_count() -> Pgno;
        freelist_count() -> u32;
        read(pgno: Pgno) -> PageRef;
        write(pgno: Pgno, data: &[u8]) -> ();
        allocate() -> Pgno;
        free(pgno: Pgno) -> ();
        savepoint() -> SavepointId;
        release(sp: SavepointId) -> ();
        rollback_to(sp: SavepointId) -> ();
    }
}

pub(crate) struct SharedPager<V: Vfs>(pub Rc<RefCell<EnginePager<V>>>);

impl<V: Vfs> Pager for SharedPager<V> {
    fn page_size(&self) -> usize {
        self.0.borrow().page_size()
    }
    fn usable_size(&self) -> usize {
        self.0.borrow().usable_size()
    }
    fn txn_state(&self) -> TxnState {
        self.0.borrow().txn_state()
    }
    fn begin_read(&mut self) -> Result<()> {
        self.0.borrow_mut().begin_read()
    }
    fn begin_write(&mut self) -> Result<()> {
        self.0.borrow_mut().begin_write()
    }
    fn commit(&mut self) -> Result<()> {
        self.0.borrow_mut().commit()
    }
    fn rollback(&mut self) -> Result<()> {
        self.0.borrow_mut().rollback()
    }
    fn page_count(&mut self) -> Result<Pgno> {
        self.0.borrow_mut().page_count()
    }
    fn freelist_count(&mut self) -> Result<u32> {
        self.0.borrow_mut().freelist_count()
    }
    fn read(&mut self, pgno: Pgno) -> Result<PageRef> {
        self.0.borrow_mut().read(pgno)
    }
    fn write(&mut self, pgno: Pgno, data: &[u8]) -> Result<()> {
        self.0.borrow_mut().write(pgno, data)
    }
    fn allocate(&mut self) -> Result<Pgno> {
        self.0.borrow_mut().allocate()
    }
    fn free(&mut self, pgno: Pgno) -> Result<()> {
        self.0.borrow_mut().free(pgno)
    }
    fn savepoint(&mut self) -> Result<SavepointId> {
        self.0.borrow_mut().savepoint()
    }
    fn release(&mut self, sp: SavepointId) -> Result<()> {
        self.0.borrow_mut().release(sp)
    }
    fn rollback_to(&mut self, sp: SavepointId) -> Result<()> {
        self.0.borrow_mut().rollback_to(sp)
    }
}

impl<V: Vfs> crate::ConnectionState<V> {
    pub(crate) fn open_temp(&mut self) -> Result<()> {
        // sqlite3OpenTempDatabase, sqlite3.c:125775-125800: TEMP adopts the
        // connection's nextPagesize once, even if main already has pages.
        if !self.temp_opened {
            if self
                .temp_pager
                .borrow_mut()
                .set_empty_page_size(self.next_page_size)?
            {
                self.temp_db = mica_storage::paged_btree::PagedBtree::new(SharedPager(Rc::clone(
                    &self.temp_pager,
                )));
            }
            self.temp_opened = true;
        }
        Ok(())
    }
    pub(crate) fn set_page_size(
        &mut self,
        schema: crate::catalog::Schema,
        size: u32,
    ) -> Result<()> {
        use crate::catalog::Schema;
        use mica_storage::paged_btree::PagedBtree;
        if schema == Schema::Temp {
            self.open_temp()?;
        }
        // sqlite3Pragma, sqlite3.c:138276: remember even an invalid request;
        // an unopened TEMP database then retains its default geometry.
        self.next_page_size = size;
        match schema {
            Schema::Main => {
                if self.pager.borrow_mut().set_empty_page_size(size)? {
                    self.db = PagedBtree::new(SharedPager(Rc::clone(&self.pager)));
                }
            }
            Schema::Temp => {
                if self.temp_pager.borrow_mut().set_empty_page_size(size)? {
                    self.temp_db = PagedBtree::new(SharedPager(Rc::clone(&self.temp_pager)));
                }
            }
        }
        Ok(())
    }
    pub(crate) fn database(
        &mut self,
        schema: crate::catalog::Schema,
    ) -> &mut dyn mica_storage::btree::Diagnostics<Cursor = mica_storage::paged_btree::PagedCursor>
    {
        match schema {
            crate::catalog::Schema::Main => &mut self.db,
            crate::catalog::Schema::Temp => &mut self.temp_db,
        }
    }
    pub(crate) fn schema(&self, schema: crate::catalog::Schema) -> &crate::catalog::Catalog {
        match schema {
            crate::catalog::Schema::Main => &self.catalog,
            crate::catalog::Schema::Temp => &self.temp_catalog,
        }
    }
    pub(crate) fn schema_pager(
        &self,
        schema: crate::catalog::Schema,
    ) -> std::cell::RefMut<'_, dyn Pager + '_> {
        match schema {
            crate::catalog::Schema::Main => {
                std::cell::RefMut::map(self.pager.borrow_mut(), |p| p as &mut dyn Pager)
            }
            crate::catalog::Schema::Temp => {
                std::cell::RefMut::map(self.temp_pager.borrow_mut(), |p| p as &mut dyn Pager)
            }
        }
    }
    pub(crate) fn begin_reads(&mut self) -> Result<()> {
        for schema in crate::catalog::Schema::ALL {
            self.database(schema).begin_read()?;
        }
        Ok(())
    }
    pub(crate) fn commit_databases(&mut self) -> Result<()> {
        use crate::catalog::{Catalog, Schema};
        use mica_storage::{btree::Btree, paged_btree::PagedBtree, vfs::MemoryVfs};
        // TEMP is private. Stage a complete, validated TEMP image before committing
        // main so no fallible TEMP writes can leave a half-committed transaction.
        let prepared = if self.db.txn_state() == TxnState::Write
            && self.temp_db.txn_state() == TxnState::Write
        {
            let mut pager = self.temp_pager.borrow_mut();
            let page_size = pager.page_size();
            let count = pager.page_count()?;
            let size = usize::try_from(count)
                .ok()
                .and_then(|n| n.checked_mul(page_size))
                .filter(|n| *n as u64 <= MemoryVfs::DEFAULT_MAX_FILE_SIZE)
                .ok_or_else(|| {
                    crate::Error::new(crate::ResultCode::Full, "database or disk is full")
                })?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(size)
                .map_err(|_| crate::Error::new(crate::ResultCode::NoMem, "out of memory"))?;
            for pgno in 1..=count {
                bytes.extend_from_slice(&pager.read(pgno)?);
            }
            drop(pager);
            let vfs = MemoryVfs::new();
            vfs.set_file_bytes("temp.db", bytes);
            let pager = Rc::new(RefCell::new(EnginePager::new(
                vfs,
                "temp.db",
                crate::OpenOptions {
                    create: false,
                    page_size: page_size as u32,
                    cache_pages: self.temp_cache_pages,
                },
            )?));
            let mut db = PagedBtree::new(SharedPager(Rc::clone(&pager)));
            db.begin_read()?;
            let mut catalog = Catalog::load(&mut db, Schema::Temp, count)?;
            catalog.rebind_temp_triggers(&self.temp_catalog)?;
            db.commit()?;
            Some((db, pager, catalog))
        } else {
            None
        };
        if self.db.txn_state() != TxnState::None {
            self.db.commit()?;
        }
        if let Some((db, pager, catalog)) = prepared {
            self.temp_db = db;
            self.temp_pager = pager;
            self.temp_catalog = catalog;
        } else if self.temp_db.txn_state() != TxnState::None {
            self.temp_db.commit()?;
        }
        Ok(())
    }
    pub(crate) fn rollback_databases(&mut self) -> Result<()> {
        let mut result = Ok(());
        for schema in crate::catalog::Schema::ALL {
            if let Err(e) = self.database(schema).rollback() {
                result = Err(e);
            }
        }
        self.statement_savepoints.fill(None);
        result
    }
    pub(crate) fn ensure_write(&mut self, schema: crate::catalog::Schema) -> Result<()> {
        self.schema(schema).check_storage_write(schema.name())?;
        let db = self.database(schema);
        if db.txn_state() != TxnState::Write {
            db.begin_write()?;
        }
        if self.statement_savepoints[schema.slot()].is_none() {
            self.statement_savepoints[schema.slot()] = Some(self.database(schema).savepoint()?);
        }
        Ok(())
    }
}
