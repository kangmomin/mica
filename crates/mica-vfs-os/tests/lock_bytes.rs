//! The bytes an exclusive handle locks (sqlite3.c:15623-15629) and the path SQLite would use for
//! the database (unixFullPathname, sqlite3.c:44586-44690; sqlite3PagerOpen, 61455-61495).
use mica_storage::vfs::{OpenOptions, Vfs};
use mica_types::ResultCode;
use mica_vfs_os::OsVfs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp/lock-bytes-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }
    fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.base())
    }
    fn base(&self) -> &str {
        self.0.to_str().unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn an_exclusive_handle_write_locks_exactly_sqlites_locking_region() {
    use nix::fcntl::{FcntlArg, fcntl};
    use nix::libc;
    const PENDING_BYTE: i64 = 0x4000_0000;
    let temp = Temp::new();
    let path = temp.path("db");
    let held = OsVfs
        .open(
            &path,
            OpenOptions {
                create: true,
                exclusive: true,
            },
        )
        .unwrap();
    // A new open file description: a dup would share the handle's own locks and see none.
    let probe = std::fs::File::open(&path).unwrap();
    let state = |offset: i64| {
        let mut lock = libc::flock {
            l_type: libc::F_WRLCK as libc::c_short,
            l_whence: libc::SEEK_SET as libc::c_short,
            l_start: offset,
            l_len: 1,
            l_pid: 0,
        };
        fcntl(&probe, FcntlArg::F_OFD_GETLK(&mut lock)).unwrap();
        i32::from(lock.l_type)
    };
    for (offset, expected) in [
        (PENDING_BYTE - 1, libc::F_UNLCK),
        (PENDING_BYTE, libc::F_WRLCK),       // PENDING
        (PENDING_BYTE + 1, libc::F_WRLCK),   // RESERVED
        (PENDING_BYTE + 2, libc::F_WRLCK),   // first SHARED byte
        (PENDING_BYTE + 511, libc::F_WRLCK), // last SHARED byte
        (PENDING_BYTE + 512, libc::F_UNLCK),
    ] {
        assert_eq!(state(offset), expected, "byte {offset:#x}");
    }
    // Closing another descriptor of the file leaves the handle's lock in place.
    drop(probe);
    let probe = std::fs::File::open(&path).unwrap();
    let mut lock = libc::flock {
        l_type: libc::F_RDLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: PENDING_BYTE + 2,
        l_len: 510,
        l_pid: 0,
    };
    assert_eq!(
        fcntl(&probe, FcntlArg::F_OFD_SETLK(&lock)),
        Err(nix::errno::Errno::EAGAIN)
    );
    drop(held);
    fcntl(&probe, FcntlArg::F_OFD_SETLK(&lock)).unwrap();
    lock.l_type = libc::F_UNLCK as libc::c_short;
    fcntl(&probe, FcntlArg::F_OFD_SETLK(&lock)).unwrap();
}

fn cant_open(path: &str) {
    let error = OsVfs.full_path(path).unwrap_err();
    assert_eq!(
        (error.code, error.message.as_str()),
        (ResultCode::CantOpen, "unable to open database file"),
        "{path}"
    );
}

#[cfg(unix)]
#[test]
fn paths_resolve_like_unix_full_pathname() {
    use std::os::unix::fs::symlink;
    let temp = Temp::new();
    let base = temp.base();
    std::fs::write(temp.path("real.db"), b"").unwrap();
    std::fs::create_dir_all(temp.path("a/b")).unwrap();
    let full = |p: &str| OsVfs.full_path(p).unwrap();
    // Relative paths start from the current directory.
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(full("rel.db"), format!("{}/rel.db", cwd.to_str().unwrap()));
    // "." is skipped; ".." removes the previous element even when it does not exist, and is
    // ignored at the root.
    assert_eq!(
        full(&format!("{base}/./missing/../real.db")),
        temp.path("real.db")
    );
    assert_eq!(
        full(&format!("/../..{base}//real.db")),
        temp.path("real.db")
    );
    assert_eq!(full(&format!("{base}/missing.db")), temp.path("missing.db"));
    // Relative and absolute links, chains, and ".." after a link to a directory, which applies
    // to the link's target.
    symlink("real.db", temp.path("rel-link")).unwrap();
    symlink(temp.path("real.db"), temp.path("abs-link")).unwrap();
    symlink("rel-link", temp.path("chain")).unwrap();
    symlink(temp.path("a/b"), temp.path("deep")).unwrap();
    symlink("nowhere.db", temp.path("dangling")).unwrap();
    for link in ["rel-link", "abs-link", "chain"] {
        assert_eq!(full(&temp.path(link)), temp.path("real.db"), "{link}");
    }
    assert_eq!(full(&temp.path("deep/../x.db")), temp.path("a/x.db"));
    assert_eq!(full(&temp.path("dangling")), temp.path("nowhere.db"));
    // SQLite follows at most 201 links (nSymlink++ > SQLITE_MAX_SYMLINK, sqlite3.c:44623).
    let mut previous = "real.db".to_owned();
    for i in 1..=202 {
        let name = format!("c{i}");
        symlink(&previous, temp.path(&name)).unwrap();
        previous = name;
    }
    assert_eq!(full(&temp.path("c201")), temp.path("real.db"));
    cant_open(&temp.path("c202"));
    symlink("loop-b", temp.path("loop-a")).unwrap();
    symlink("loop-a", temp.path("loop-b")).unwrap();
    cant_open(&temp.path("loop-a"));
    // Mica paths are UTF-8; a link to another name cannot be represented.
    symlink(
        <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff.db"),
        temp.path("binary"),
    )
    .unwrap();
    cant_open(&temp.path("binary"));
    cant_open("/");
    cant_open("/..");
}

/// mxPathname is 512 (sqlite3.c:38147): an element may not bring the path under construction
/// to 512 bytes (44603-44605), and the journal name, eight bytes longer, must fit (61480).
#[cfg(unix)]
#[test]
fn path_lengths_follow_sqlite_limits() {
    let temp = Temp::new();
    let base = temp.base();
    // Missing directories: each element at most 200 bytes, so lstat reports ENOENT.
    let padded = |total: usize| {
        let mut path = base.to_owned();
        while path.len() < total {
            let n = (total - path.len() - 1).min(200);
            path.push('/');
            path.push_str(&"d".repeat(n.max(1)));
        }
        assert_eq!(path.len(), total);
        path
    };
    assert_eq!(OsVfs.full_path(&padded(504)).unwrap(), padded(504));
    cant_open(&padded(505));
    // Two elements reach 511 or 512 bytes, then ".." shortens the path again.
    let intermediate = |total: usize| {
        let both = total - base.len() - 2;
        let (x, y) = ("x".repeat(both / 2), "y".repeat(both - both / 2));
        format!("{base}/{x}/{y}/../../real.db")
    };
    assert_eq!(
        OsVfs.full_path(&intermediate(511)).unwrap(),
        temp.path("real.db")
    );
    cant_open(&intermediate(512));
}
