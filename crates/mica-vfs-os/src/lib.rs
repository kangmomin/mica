//! Native filesystem implementation of Mica's VFS.
#![forbid(unsafe_code)]

use mica_storage::vfs::{OpenOptions, Vfs, VfsFile};
use mica_types::{Error, Result, ResultCode};
use std::collections::BTreeSet;
use std::fs::{File, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

static LOCKED: LazyLock<Mutex<BTreeSet<PathBuf>>> = LazyLock::new(|| Mutex::new(BTreeSet::new()));

fn io(error: std::io::Error) -> Error {
    let code = if error.kind() == std::io::ErrorKind::StorageFull {
        ResultCode::Full
    } else {
        ResultCode::IoErr
    };
    Error::new(code, error.to_string())
}
fn busy() -> Error {
    Error::new(ResultCode::Busy, "database is locked")
}

/// OS-backed namespace. Exclusive handles hold both an OS advisory lock and a
/// canonical-path process lock. SQLite access must be sequential: SQLite uses
/// different advisory byte-range locks from `File::try_lock`.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsVfs;

/// Open OS file. The exclusive lock, when requested, is released on drop.
pub struct OsFile {
    file: File,
    locked_path: Option<PathBuf>,
}

impl Drop for OsFile {
    fn drop(&mut self) {
        if let Some(path) = self.locked_path.take() {
            LOCKED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&path);
        }
    }
}

impl Vfs for OsVfs {
    type File = OsFile;
    fn open(&self, path: &str, options: OpenOptions) -> Result<OsFile> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(options.create)
            .truncate(false)
            .open(path)
            .map_err(|e| Error::new(ResultCode::CantOpen, e.to_string()))?;
        let locked_path = if options.exclusive {
            let canonical = std::fs::canonicalize(path).map_err(io)?;
            let mut registry = LOCKED.lock().unwrap_or_else(|e| e.into_inner());
            if registry.contains(&canonical) {
                return Err(busy());
            }
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Err(busy()),
                Err(TryLockError::Error(e)) => return Err(io(e)),
            }
            registry.insert(canonical.clone());
            Some(canonical)
        } else {
            None
        };
        Ok(OsFile { file, locked_path })
    }
    fn delete(&self, path: &str) -> Result<()> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io(e)),
        }
    }
    fn exists(&self, path: &str) -> Result<bool> {
        Path::new(path).try_exists().map_err(io)
    }
    fn sync_dir(&self, path: &str) -> Result<()> {
        let parent = Path::new(path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        File::open(parent)
            .and_then(|file| file.sync_all())
            .map_err(io)
    }
}
impl VfsFile for OsFile {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        self.file.seek(SeekFrom::Start(offset)).map_err(io)?;
        let mut read = 0;
        while read < buf.len() {
            match self.file.read(&mut buf[read..]) {
                Ok(0) => break,
                Ok(n) => read += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(io(e)),
            }
        }
        Ok(read)
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        self.file.seek(SeekFrom::Start(offset)).map_err(io)?;
        self.file.write_all(data).map_err(io)
    }
    fn sync(&mut self) -> Result<()> {
        // Data and length must be durable; timestamps need not be. SQLite's
        // Unix VFS makes the same distinction (sqlite3.c:41592–41598).
        self.file.sync_data().map_err(io)
    }
    fn truncate(&mut self, len: u64) -> Result<()> {
        self.file.set_len(len).map_err(io)
    }
    fn size(&mut self) -> Result<u64> {
        self.file.metadata().map(|m| m.len()).map_err(io)
    }
}
