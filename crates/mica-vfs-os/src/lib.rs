//! Native filesystem implementation of Mica's VFS.
#![forbid(unsafe_code)]

mod clock;
mod timezone;

use mica_storage::vfs::{MemoryFile, MemoryVfs, OpenOptions, Vfs, VfsFile};
use mica_types::{Error, Result, ResultCode};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

static LOCKED: LazyLock<Mutex<BTreeSet<PathBuf>>> = LazyLock::new(|| Mutex::new(BTreeSet::new()));

// Errors carry the result code's fixed text, not the OS message (sqlite3ErrStr,
// sqlite3.c:179755-179759). Only unixWrite reports ENOSPC as SQLITE_FULL
// (sqlite3.c:41533-41539), and so does a write that makes no progress; sync, truncate and
// delete failures are IOERR (41757, 41802, 44512).
fn io(_error: std::io::Error) -> Error {
    Error::new(ResultCode::IoErr, "disk I/O error")
}
fn io_write(error: std::io::Error) -> Error {
    if matches!(
        error.kind(),
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::WriteZero
    ) {
        Error::new(ResultCode::Full, "database or disk is full")
    } else {
        io(error)
    }
}
fn busy() -> Error {
    Error::new(ResultCode::Busy, "database is locked")
}
fn cant_open() -> Error {
    Error::new(ResultCode::CantOpen, "unable to open database file")
}

/// OS-backed namespace.
///
/// An exclusive handle holds, for its whole lifetime, the lock SQLite's unix VFS holds while it
/// writes a database: a write lock on the PENDING and RESERVED bytes and all 510 SHARED bytes
/// (sqlite3.c:15623-15629, 39778-39853). SQLite processes therefore find the database locked
/// while Mica has it open, and Mica refuses a database that a SQLite process has locked, before
/// it looks at a journal that might belong to that process. The lock is one nonblocking request,
/// so no other process ever sees part of it. On Linux and Android it is an open file description
/// lock, which closing another descriptor of the file does not release; on Apple platforms it is
/// SQLite's own POSIX record lock. Elsewhere Mica keeps the standard library's file lock (`flock`
/// on most Unix systems), which SQLite does not see.
///
/// An open file description lock or a `flock` belongs to the open file description, which a child
/// process forked while the handle is open shares until it execs or closes its copy. Dropping the
/// handle in the process that took the lock therefore unlocks before it closes the descriptor, as
/// unixClose does (sqlite3.c:40146), so the lock ends with the handle even then; if that request
/// fails, the lock ends when the descriptor closes (an open file description lock or a `flock`
/// when the last copy closes). Dropping a handle that a child process inherited only closes the
/// child's copy and leaves the parent's lock alone, as a SQLite child's close does (record locks
/// are not inherited). As with SQLite, a child must not use a connection it inherited.
///
/// A canonical-path registry refuses a second exclusive handle in this process before a second
/// descriptor exists. As in SQLite, one database must not be opened through hard links or bind
/// mounts, nor by SQLite and Mica within one process: closing a descriptor drops that process's
/// POSIX locks (sqlite3.c:39043-39104).
#[derive(Clone, Copy, Debug, Default)]
pub struct OsVfs;

/// Private memory storage with the same host clock and time zone as [`OsVfs`].
/// The native CLI uses this for `:memory:` databases.
#[derive(Clone, Default)]
pub struct OsMemoryVfs(MemoryVfs);

impl OsMemoryVfs {
    /// Creates a fresh in-memory namespace with host time services.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Vfs for OsMemoryVfs {
    type File = MemoryFile;
    fn current_time(&self) -> Result<i64> {
        clock::current_time()
    }
    fn local_time(&self, unix_seconds: i64) -> Result<mica_types::datetime::LocalTime> {
        timezone::local_time(unix_seconds)
    }
    fn open(&self, path: &str, options: OpenOptions) -> Result<Self::File> {
        self.0.open(path, options)
    }
    fn delete(&self, path: &str) -> Result<()> {
        self.0.delete(path)
    }
    fn exists(&self, path: &str) -> Result<bool> {
        self.0.exists(path)
    }
    fn sync_dir(&self, path: &str) -> Result<()> {
        self.0.sync_dir(path)
    }
    fn full_path(&self, path: &str) -> Result<String> {
        self.0.full_path(path)
    }
}

/// Open OS file. The exclusive lock, when requested, is released on drop.
pub struct OsFile {
    file: File,
    // `Drop` unlocks first; then the fields drop in declaration order: the descriptor goes, and
    // only then may another handle in this process register the path.
    registration: Option<Registration>,
}

impl Drop for OsFile {
    fn drop(&mut self) {
        // Only an exclusive handle holds a lock, and only the process that took it releases it.
        if let Some(registration) = &self.registration
            && registration.process == std::process::id()
        {
            lock::unlock(&self.file);
        }
    }
}

struct Registration {
    path: PathBuf,
    process: u32,
}
impl Drop for Registration {
    fn drop(&mut self) {
        LOCKED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.path);
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
mod lock {
    use super::{Error, File, Result, ResultCode, busy};
    use nix::errno::Errno;
    use nix::fcntl::{FcntlArg, fcntl};
    use nix::libc;

    /// sqlite3.c:15623-15629: PENDING_BYTE, then RESERVED, then the 510 SHARED bytes.
    pub(super) const PENDING_BYTE: i64 = 0x4000_0000;

    /// Takes the database lock with one nonblocking request (see [`super::OsVfs`]).
    pub(super) fn exclusive(file: &File) -> Result<()> {
        acquire(file, |file, request| fcntl(file, request).map(drop))
    }

    /// Releases the lock (see [`super::OsVfs`]).
    pub(super) fn unlock(file: &File) {
        release(file, |file, request| fcntl(file, request).map(drop));
    }

    /// Unlocks the bytes [`acquire`] locks, repeating the request while it is interrupted, as
    /// SQLite's robust_* wrappers do. Any other error leaves the lock to the descriptor's close.
    pub(super) fn release(file: &File, fcntl: impl Fn(&File, FcntlArg<'_>) -> nix::Result<()>) {
        let unlock = libc::flock {
            l_type: libc::F_UNLCK as libc::c_short,
            ..region()
        };
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let request = || FcntlArg::F_OFD_SETLK(&unlock);
        #[cfg(target_vendor = "apple")]
        let request = || FcntlArg::F_SETLK(&unlock);
        while fcntl(file, request()) == Err(Errno::EINTR) {}
    }

    /// The request the lock takes.
    pub(super) fn region() -> libc::flock {
        libc::flock {
            l_type: libc::F_WRLCK as libc::c_short,
            l_whence: libc::SEEK_SET as libc::c_short,
            l_start: PENDING_BYTE,
            l_len: 512,
            // Open file description locks require zero (fcntl(2)); POSIX locks ignore it.
            l_pid: 0,
        }
    }

    /// Issues one request through `fcntl`, the system call outside tests. A kernel without open
    /// file description locks (EINVAL, Linux before 3.15) fails the open: falling back to POSIX
    /// locks would let this process release them by closing any other descriptor of the file.
    pub(super) fn acquire(
        file: &File,
        fcntl: impl Fn(&File, FcntlArg<'_>) -> nix::Result<()>,
    ) -> Result<()> {
        let lock = region();
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let request = FcntlArg::F_OFD_SETLK(&lock);
        #[cfg(target_vendor = "apple")]
        let request = FcntlArg::F_SETLK(&lock);
        fcntl(file, request).map_err(error)
    }

    /// sqliteErrorFromPosixError, sqlite3.c:38877-38895.
    pub(super) fn error(errno: Errno) -> Error {
        match errno {
            Errno::EACCES
            | Errno::EAGAIN
            | Errno::ETIMEDOUT
            | Errno::EBUSY
            | Errno::EINTR
            | Errno::ENOLCK => busy(),
            Errno::EPERM => Error::new(ResultCode::Perm, "access permission denied"),
            _ => Error::new(ResultCode::IoErr, "disk I/O error"),
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
mod lock {
    use super::{File, Result, busy, io};
    use std::fs::TryLockError;

    pub(super) fn exclusive(file: &File) -> Result<()> {
        match file.try_lock() {
            Ok(()) => Ok(()),
            Err(TryLockError::WouldBlock) => Err(busy()),
            Err(TryLockError::Error(e)) => Err(io(e)),
        }
    }

    pub(super) fn unlock(file: &File) {
        let _ = file.unlock();
    }
}

/// [`OsVfs::open`] with the lock request as a parameter, so tests can make it fail.
fn open_with(
    path: &str,
    options: OpenOptions,
    lock: impl Fn(&File) -> Result<()>,
) -> Result<OsFile> {
    let open = || {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(options.create)
            .truncate(false)
            .open(path)
            .map_err(|_| cant_open())
    };
    if !options.exclusive {
        return Ok(OsFile {
            file: open()?,
            registration: None,
        });
    }
    // Look the path up before opening a descriptor, and keep the registry locked until the new
    // handle is registered, so no second descriptor of a registered file exists in this process.
    let mut registry = LOCKED.lock().unwrap_or_else(|e| e.into_inner());
    let known = std::fs::canonicalize(path).ok();
    if known.as_ref().is_some_and(|c| registry.contains(c)) {
        return Err(busy());
    }
    let file = open()?;
    let canonical = std::fs::canonicalize(path).map_err(io)?;
    // Only a file created just now, or a path changed since the lookup, gets here.
    if known.as_ref() != Some(&canonical) && registry.contains(&canonical) {
        return Err(busy());
    }
    lock(&file)?;
    registry.insert(canonical.clone());
    Ok(OsFile {
        file,
        registration: Some(Registration {
            path: canonical,
            process: std::process::id(),
        }),
    })
}

/// unixFullPathname and appendOnePathElement (sqlite3.c:44586-44690): the absolute path with every
/// symbolic link resolved element by element, within the limits that follow from mxPathname (512,
/// sqlite3.c:38147) and the journal name sqlite3PagerOpen must be able to form (61480).
#[cfg(unix)]
fn full_path(path: &str) -> Result<String> {
    use std::collections::VecDeque;
    const MX_PATHNAME: usize = 512;
    const MAX_SYMLINK: usize = 200; // SQLITE_MAX_SYMLINK, sqlite3.c:15509
    // SQLITE_MAX_PATHLEN (FILENAME_MAX, sqlite3.c:15502) bounds a link's contents.
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    const MAX_PATHLEN: usize = nix::libc::FILENAME_MAX as usize;
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    const MAX_PATHLEN: usize = 4096;
    fn elements(path: &str) -> impl DoubleEndedIterator<Item = String> + '_ {
        path.split('/')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    }
    let mut pending = VecDeque::new();
    if !path.starts_with('/') {
        let cwd = std::env::current_dir().map_err(|_| cant_open())?;
        pending.extend(elements(cwd.to_str().ok_or_else(cant_open)?));
    }
    pending.extend(elements(path));
    let mut out = String::new();
    let mut links = 0;
    while let Some(name) = pending.pop_front() {
        if name == "." {
            continue;
        }
        if name == ".." {
            if let Some(slash) = out.rfind('/') {
                out.truncate(slash);
            }
            continue;
        }
        // The path under construction, NUL included, must fit mxPathname + 1 bytes.
        if out.len() + name.len() + 2 > MX_PATHNAME {
            return Err(cant_open());
        }
        out.push('/');
        out.push_str(&name);
        let metadata = match std::fs::symlink_metadata(&out) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(cant_open()),
        };
        if !metadata.file_type().is_symlink() {
            continue;
        }
        if links > MAX_SYMLINK {
            return Err(cant_open());
        }
        links += 1;
        let target = std::fs::read_link(&out).map_err(|_| cant_open())?;
        // Mica paths are UTF-8; a lossy conversion could name another file.
        let target = target.to_str().ok_or_else(cant_open)?;
        if target.is_empty() || target.len() >= MAX_PATHLEN {
            return Err(cant_open());
        }
        if target.starts_with('/') {
            out.clear();
        } else {
            out.truncate(out.len() - name.len() - 1);
        }
        for name in elements(target).rev() {
            pending.push_front(name);
        }
    }
    if out.len() < 2 || out.len() + 8 > MX_PATHNAME {
        return Err(cant_open());
    }
    Ok(out)
}

impl Vfs for OsVfs {
    type File = OsFile;
    fn current_time(&self) -> Result<i64> {
        clock::current_time()
    }
    fn local_time(&self, unix_seconds: i64) -> Result<mica_types::datetime::LocalTime> {
        timezone::local_time(unix_seconds)
    }
    fn open(&self, path: &str, options: OpenOptions) -> Result<OsFile> {
        open_with(path, options, lock::exclusive)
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
    fn full_path(&self, path: &str) -> Result<String> {
        #[cfg(unix)]
        return full_path(path);
        #[cfg(not(unix))]
        Ok(path.to_owned())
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
        self.file.write_all(data).map_err(io_write)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    fn os(kind: ErrorKind) -> std::io::Error {
        std::io::Error::new(kind, "os detail")
    }

    #[test]
    fn os_errors_carry_sqlite_codes_and_texts() {
        // sqlite3ErrStr, sqlite3.c:179755-179759: the message is the result code's fixed text.
        let ioerr = Error::new(ResultCode::IoErr, "disk I/O error");
        // Only unixWrite turns ENOSPC into SQLITE_FULL (sqlite3.c:41533-41539); fsync, truncate
        // and delete failures are IOERR whatever the errno (sqlite3.c:41757, 41802, 44512).
        assert_eq!(io(os(ErrorKind::StorageFull)), ioerr);
        assert_eq!(io(os(ErrorKind::Other)), ioerr);
        assert_eq!(
            io_write(os(ErrorKind::StorageFull)),
            Error::new(ResultCode::Full, "database or disk is full")
        );
        assert_eq!(
            io_write(os(ErrorKind::WriteZero)),
            Error::new(ResultCode::Full, "database or disk is full")
        );
        assert_eq!(io_write(os(ErrorKind::Other)), ioerr);
    }

    #[test]
    fn open_failure_is_cantopen_with_sqlite_text() {
        let opts = OpenOptions {
            create: true,
            ..OpenOptions::default()
        };
        // A NUL byte makes every open fail, whatever exists on this machine.
        let err = OsVfs
            .open("mica-\0-x.db", opts)
            .err()
            .expect("a path with a NUL byte cannot be opened");
        assert_eq!(
            err,
            Error::new(ResultCode::CantOpen, "unable to open database file")
        );
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn lock_errors_map_like_sqlite() {
        use nix::errno::Errno;
        // sqliteErrorFromPosixError, sqlite3.c:38877-38895.
        for errno in [
            Errno::EACCES,
            Errno::EAGAIN,
            Errno::ETIMEDOUT,
            Errno::EBUSY,
            Errno::EINTR,
            Errno::ENOLCK,
        ] {
            assert_eq!(lock::error(errno), busy(), "{errno}");
        }
        assert_eq!(
            lock::error(Errno::EPERM),
            Error::new(ResultCode::Perm, "access permission denied")
        );
        for errno in [Errno::EINVAL, Errno::EIO, Errno::EDEADLK] {
            assert_eq!(
                lock::error(errno),
                Error::new(ResultCode::IoErr, "disk I/O error"),
                "{errno}"
            );
        }
    }

    /// A kernel without open file description locks answers EINVAL. The open fails after that
    /// single request, with no fallback, and leaves neither a registration nor a lock behind.
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn an_unsupported_lock_fails_the_open_after_one_request() {
        use std::cell::Cell;
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp/vfs-os-unit")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db").to_str().unwrap().to_owned();
        let options = OpenOptions {
            create: true,
            exclusive: true,
        };
        let calls = Cell::new(0);
        let region = lock::region();
        assert_eq!(
            (
                i32::from(region.l_type),
                region.l_start,
                region.l_len,
                region.l_pid
            ),
            (nix::libc::F_WRLCK, lock::PENDING_BYTE, 512, 0)
        );
        let unsupported = |file: &File| {
            lock::acquire(file, |_, request| {
                calls.set(calls.get() + 1);
                #[cfg(any(target_os = "linux", target_os = "android"))]
                assert_eq!(request, nix::fcntl::FcntlArg::F_OFD_SETLK(&region));
                #[cfg(target_vendor = "apple")]
                assert_eq!(request, nix::fcntl::FcntlArg::F_SETLK(&region));
                Err(nix::errno::Errno::EINVAL)
            })
        };
        assert_eq!(
            open_with(&path, options, unsupported).err(),
            Some(Error::new(ResultCode::IoErr, "disk I/O error"))
        );
        assert_eq!(calls.get(), 1);
        drop(OsVfs.open(&path, options).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn unit_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp/vfs-os-unit")
            .join(format!("{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    const EXCLUSIVE: OpenOptions = OpenOptions {
        create: true,
        exclusive: true,
    };

    /// A copy of the descriptor shares the handle's open file description, as the descriptor of a
    /// child process forked while the handle is open does until the child execs. Dropping the
    /// handle must end its lock all the same.
    #[test]
    fn dropping_a_handle_releases_the_lock_a_copy_of_its_descriptor_shares() {
        let dir = unit_dir("release");
        let path = dir.join("db").to_str().unwrap().to_owned();
        let handle = OsVfs.open(&path, EXCLUSIVE).unwrap();
        let copy = handle.file.try_clone().unwrap();
        drop(handle);
        drop(OsVfs.open(&path, EXCLUSIVE).unwrap());
        drop(copy);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A handle that a forked child inherited (its registration names another process) only
    /// closes the child's descriptor: the parent's descriptor keeps the shared lock.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn dropping_an_inherited_handle_leaves_the_parents_lock() {
        let dir = unit_dir("inherited");
        let path = dir.join("db").to_str().unwrap().to_owned();
        let mut inherited = OsVfs.open(&path, EXCLUSIVE).unwrap();
        let parent = inherited.file.try_clone().unwrap();
        inherited.registration.as_mut().unwrap().process = std::process::id().wrapping_add(1);
        drop(inherited);
        assert_eq!(OsVfs.open(&path, EXCLUSIVE).err(), Some(busy()));
        drop(parent);
        drop(OsVfs.open(&path, EXCLUSIVE).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The unlock request repeats while it is interrupted and gives up on any other error.
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn an_interrupted_unlock_is_repeated() {
        use nix::errno::Errno;
        use std::cell::RefCell;
        let dir = unit_dir("interrupted");
        let file = File::create(dir.join("db")).unwrap();
        let mut unlock = lock::region();
        unlock.l_type = nix::libc::F_UNLCK as nix::libc::c_short;
        for (answers, calls) in [
            (vec![Err(Errno::EINTR), Ok(())], 2),
            (
                vec![Err(Errno::EINTR), Err(Errno::EINTR), Err(Errno::EINVAL)],
                3,
            ),
            (vec![Err(Errno::EINVAL)], 1),
        ] {
            let answers = RefCell::new(answers.into_iter());
            let made = RefCell::new(0);
            lock::release(&file, |_, request| {
                *made.borrow_mut() += 1;
                #[cfg(any(target_os = "linux", target_os = "android"))]
                assert_eq!(request, nix::fcntl::FcntlArg::F_OFD_SETLK(&unlock));
                #[cfg(target_vendor = "apple")]
                assert_eq!(request, nix::fcntl::FcntlArg::F_SETLK(&unlock));
                answers.borrow_mut().next().unwrap()
            });
            assert_eq!(*made.borrow(), calls);
        }
        drop(file);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
