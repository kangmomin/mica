//! File system abstraction.
//!
//! Engine crates never touch `std::fs`; every byte goes through [`Vfs`]. Implementations:
//! [`MemoryVfs`] (here; native and wasm), `OsVfs` (`mica-vfs-os`) and the fault-injecting
//! simulator (`mica-testkit`, §6.6 of the failure model).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use mica_types::{Error, Result, ResultCode, datetime::LocalTime};

/// Options for [`Vfs::open`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenOptions {
    /// Create the file if it does not exist; otherwise a missing file is `CantOpen`.
    pub create: bool,
    /// Hold an exclusive lock for the lifetime of the handle. A second exclusive open of the same
    /// path fails with `Busy` (Mica supports one connection per database file).
    pub exclusive: bool,
}

/// A file system namespace.
pub trait Vfs {
    /// Open file handle type.
    type File: VfsFile;

    /// Julian milliseconds, like SQLite's xCurrentTimeInt64. Hosts may inject a clock.
    fn current_time(&self) -> Result<i64> {
        Err(Error::new(ResultCode::Error, "current time unavailable"))
    }

    /// Local civil fields for Unix seconds, including a possible leap second.
    fn local_time(&self, _unix_seconds: i64) -> Result<LocalTime> {
        Err(Error::new(ResultCode::Error, "local time unavailable"))
    }

    /// Opens (or creates, see [`OpenOptions`]) the file at `path`.
    fn open(&self, path: &str, options: OpenOptions) -> Result<Self::File>;

    /// Removes `path` from the namespace. Deleting a missing file succeeds. Already open handles
    /// keep working (POSIX unlink semantics).
    fn delete(&self, path: &str) -> Result<()>;

    /// Whether `path` exists.
    fn exists(&self, path: &str) -> Result<bool>;

    /// Makes completed namespace operations (create, delete) in the directory of `path` durable.
    fn sync_dir(&self, path: &str) -> Result<()>;

    /// The name under which this namespace opens `path` as a database. Pagers derive the journal
    /// and WAL names from it, as SQLite derives them from xFullPathname (sqlite3.c:61462,
    /// 61583-61599), so a database reached through a symbolic link shares its recovery files with
    /// SQLite. There is no default: a VFS that wraps another must forward this call.
    fn full_path(&self, path: &str) -> Result<String>;
}

/// An open file.
pub trait VfsFile {
    /// Reads into `buf` starting at `offset` and returns the number of bytes read, which is less
    /// than `buf.len()` only at end of file.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize>;

    /// Writes all of `data` at `offset`, extending the file; a gap before `offset` reads as zeros.
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<()>;

    /// Makes every completed write and truncate of this file durable.
    fn sync(&mut self) -> Result<()>;

    /// Sets the length of the file, discarding or zero-extending.
    fn truncate(&mut self, len: u64) -> Result<()>;

    /// Current length of the file in bytes.
    fn size(&mut self) -> Result<u64>;
}

/// In-memory file system. Clones share one namespace, so a test can keep a handle to inspect
/// or corrupt files the engine has written.
///
/// Like SQLite's `memdb` VFS, a file may not grow beyond a maximum size (default
/// [`MemoryVfs::DEFAULT_MAX_FILE_SIZE`]); a write or truncate past it fails with
/// `ResultCode::Full` and leaves the file unchanged, and a failed allocation is `ResultCode::NoMem`.
#[derive(Clone)]
pub struct MemoryVfs {
    state: Rc<RefCell<MemState>>,
    clock: Option<Rc<dyn Fn() -> Result<i64>>>,
    local_time: Option<Rc<dyn Fn(i64) -> Result<LocalTime>>>,
}

struct MemState {
    files: BTreeMap<String, Rc<RefCell<Vec<u8>>>>,
    locked: BTreeSet<String>,
    max_file_size: u64,
}

impl Default for MemoryVfs {
    fn default() -> Self {
        Self::with_max_file_size(Self::DEFAULT_MAX_FILE_SIZE)
    }
}

impl MemoryVfs {
    /// Default maximum file size: 1 GiB, as `SQLITE_MEMDB_DEFAULT_MAXSIZE` (sqlite3.c:22796; `memdbEnlarge` returns `SQLITE_FULL` beyond it, sqlite3.c:52737).
    pub const DEFAULT_MAX_FILE_SIZE: u64 = 1 << 30;

    /// Empty file system.
    pub fn new() -> Self {
        Self::default()
    }

    /// Empty file system whose files may grow to at most `max_file_size` bytes.
    pub fn with_max_file_size(max_file_size: u64) -> Self {
        MemoryVfs {
            clock: None,
            local_time: None,
            state: Rc::new(RefCell::new(MemState {
                files: BTreeMap::new(),
                locked: BTreeSet::new(),
                max_file_size,
            })),
        }
    }

    /// Supplies a clock without accessing host services. Clones share the callback.
    pub fn with_clock(mut self, clock: impl Fn() -> Result<i64> + 'static) -> Self {
        self.clock = Some(Rc::new(clock));
        self
    }

    /// Supplies a local-time converter without accessing host services.
    pub fn with_local_time(
        mut self,
        local_time: impl Fn(i64) -> Result<LocalTime> + 'static,
    ) -> Self {
        self.local_time = Some(Rc::new(local_time));
        self
    }

    /// Copy of the contents of `path`, if it exists.
    pub fn file_bytes(&self, path: &str) -> Option<Vec<u8>> {
        self.state
            .borrow()
            .files
            .get(path)
            .map(|f| f.borrow().clone())
    }

    /// Replaces (or creates) `path` with `bytes`.
    pub fn set_file_bytes(&self, path: &str, bytes: Vec<u8>) {
        let mut state = self.state.borrow_mut();
        match state.files.get(path) {
            Some(file) => *file.borrow_mut() = bytes,
            None => {
                state
                    .files
                    .insert(path.to_owned(), Rc::new(RefCell::new(bytes)));
            }
        }
    }
}

impl Vfs for MemoryVfs {
    type File = MemoryFile;

    fn current_time(&self) -> Result<i64> {
        self.clock
            .as_ref()
            .ok_or_else(|| Error::new(ResultCode::Error, "current time unavailable"))?()
    }

    fn local_time(&self, unix_seconds: i64) -> Result<LocalTime> {
        self.local_time
            .as_ref()
            .ok_or_else(|| Error::new(ResultCode::Error, "local time unavailable"))?(
            unix_seconds
        )
    }

    fn open(&self, path: &str, options: OpenOptions) -> Result<MemoryFile> {
        let mut state = self.state.borrow_mut();
        if options.exclusive && state.locked.contains(path) {
            return Err(Error::new(
                ResultCode::Busy,
                format!("database is locked: {path}"),
            ));
        }
        let data = match state.files.get(path) {
            Some(file) => Rc::clone(file),
            None if options.create => {
                let file = Rc::new(RefCell::new(Vec::new()));
                state.files.insert(path.to_owned(), Rc::clone(&file));
                file
            }
            None => {
                return Err(Error::new(
                    ResultCode::CantOpen,
                    format!("unable to open file: {path}"),
                ));
            }
        };
        let lock = if options.exclusive {
            state.locked.insert(path.to_owned());
            Some((Rc::clone(&self.state), path.to_owned()))
        } else {
            None
        };
        Ok(MemoryFile {
            data,
            lock,
            max_size: state.max_file_size,
        })
    }

    fn delete(&self, path: &str) -> Result<()> {
        self.state.borrow_mut().files.remove(path);
        Ok(())
    }

    fn exists(&self, path: &str) -> Result<bool> {
        Ok(self.state.borrow().files.contains_key(path))
    }

    fn sync_dir(&self, _path: &str) -> Result<()> {
        Ok(())
    }

    fn full_path(&self, path: &str) -> Result<String> {
        Ok(path.to_owned())
    }
}

/// Handle returned by [`MemoryVfs::open`].
pub struct MemoryFile {
    data: Rc<RefCell<Vec<u8>>>,
    lock: Option<(Rc<RefCell<MemState>>, String)>,
    max_size: u64,
}

impl Drop for MemoryFile {
    fn drop(&mut self) {
        if let Some((state, path)) = self.lock.take() {
            state.borrow_mut().locked.remove(&path);
        }
    }
}

fn to_index(offset: u64) -> Result<usize> {
    usize::try_from(offset)
        .map_err(|_| Error::new(ResultCode::TooBig, "file offset exceeds address space"))
}

impl MemoryFile {
    /// Resizes the file to `len` bytes (zero-extending) without panicking: lengths above the
    /// maximum file size are `Full`, failed allocations `NoMem`.
    fn resize(&self, data: &mut Vec<u8>, len: u64) -> Result<()> {
        if len > self.max_size {
            return Err(Error::new(ResultCode::Full, "database or disk is full"));
        }
        let len = to_index(len)?;
        if len > data.len() {
            data.try_reserve_exact(len - data.len())
                .map_err(|_| Error::new(ResultCode::NoMem, "out of memory"))?;
        }
        data.resize(len, 0);
        Ok(())
    }
}

impl VfsFile for MemoryFile {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let data = self.data.borrow();
        let start = to_index(offset)?;
        if start >= data.len() {
            return Ok(0);
        }
        let n = buf.len().min(data.len() - start);
        buf[..n].copy_from_slice(&data[start..start + n]);
        Ok(n)
    }

    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        let mut data = self.data.borrow_mut();
        let end = offset
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| Error::new(ResultCode::Full, "database or disk is full"))?;
        if end > data.len() as u64 {
            self.resize(&mut data, end)?;
        }
        let (start, end) = (to_index(offset)?, to_index(end)?);
        data[start..end].copy_from_slice(bytes);
        Ok(())
    }

    fn sync(&mut self) -> Result<()> {
        Ok(())
    }

    fn truncate(&mut self, len: u64) -> Result<()> {
        let mut data = self.data.borrow_mut();
        self.resize(&mut data, len)
    }

    fn size(&mut self) -> Result<u64> {
        Ok(self.data.borrow().len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_write_read_truncate() {
        let vfs = MemoryVfs::new();
        assert_eq!(
            vfs.open("a", OpenOptions::default()).err().map(|e| e.code),
            Some(ResultCode::CantOpen)
        );
        let mut f = vfs
            .open(
                "a",
                OpenOptions {
                    create: true,
                    exclusive: false,
                },
            )
            .unwrap();
        f.write_at(4, b"xy").unwrap();
        assert_eq!(f.size().unwrap(), 6);
        let mut buf = [9u8; 8];
        assert_eq!(f.read_at(0, &mut buf).unwrap(), 6);
        assert_eq!(&buf[..6], b"\0\0\0\0xy");
        f.truncate(5).unwrap();
        assert_eq!(vfs.file_bytes("a").unwrap(), b"\0\0\0\0x");
    }

    #[test]
    fn exclusive_lock_is_released_on_drop() {
        let vfs = MemoryVfs::new();
        let opts = OpenOptions {
            create: true,
            exclusive: true,
        };
        let first = vfs.open("db", opts).unwrap();
        assert_eq!(
            vfs.open("db", opts).err().map(|e| e.code),
            Some(ResultCode::Busy)
        );
        drop(first);
        assert!(vfs.open("db", opts).is_ok());
    }

    #[test]
    fn delete_keeps_open_handles() {
        let vfs = MemoryVfs::new();
        let mut f = vfs
            .open(
                "w",
                OpenOptions {
                    create: true,
                    exclusive: false,
                },
            )
            .unwrap();
        f.write_at(0, b"abc").unwrap();
        vfs.delete("w").unwrap();
        assert!(!vfs.exists("w").unwrap());
        let mut buf = [0u8; 3];
        assert_eq!(f.read_at(0, &mut buf).unwrap(), 3);
        vfs.delete("w").unwrap();
    }

    #[test]
    fn growth_is_bounded_and_never_panics() {
        let vfs = MemoryVfs::with_max_file_size(4096);
        let mut f = vfs
            .open(
                "a",
                OpenOptions {
                    create: true,
                    exclusive: false,
                },
            )
            .unwrap();
        f.write_at(0, &[1; 4096]).unwrap();
        let full = Some(ResultCode::Full);
        assert_eq!(f.write_at(4096, b"x").err().map(|e| e.code), full);
        assert_eq!(f.write_at(u64::MAX, b"x").err().map(|e| e.code), full);
        assert_eq!(f.write_at(u64::MAX - 1, b"xy").err().map(|e| e.code), full);
        assert_eq!(f.truncate(4097).err().map(|e| e.code), full);
        assert_eq!(f.truncate(u64::MAX).err().map(|e| e.code), full);
        assert_eq!(
            f.size().unwrap(),
            4096,
            "failed calls leave the file unchanged"
        );
        f.truncate(10).unwrap();
        assert_eq!(f.size().unwrap(), 10);
        let unbounded = MemoryVfs::with_max_file_size(u64::MAX);
        let mut g = unbounded
            .open(
                "b",
                OpenOptions {
                    create: true,
                    exclusive: false,
                },
            )
            .unwrap();
        assert!(
            g.truncate(u64::MAX).is_err(),
            "unrepresentable size is an error, not a panic"
        );
        assert!(g.write_at(1 << 62, b"x").is_err());
        assert_eq!(g.size().unwrap(), 0);
    }
}
