//! SQLite's file locks (sqlite3.c:39672-39865): while a Mica connection has a database open,
//! SQLite processes find it locked, and Mica refuses a database a SQLite process has locked,
//! including one whose rollback journal belongs to a SQLite transaction still in progress.
//! Mica also names a database's journal and WAL as SQLite does, after resolving symbolic links
//! (unixFullPathname, sqlite3.c:44586-44690), so both engines find the same recovery files.
use mica_engine::{Connection, OpenOptions, ResultCode, Step, Value};
use mica_storage::txn_pager::TxnPager;
use mica_storage::vfs::{OpenOptions as VfsOptions, Vfs};
use mica_vfs_os::OsVfs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp/lock-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn o2_binary() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.oracles/build/sqlite3")
}
fn o2(db: &str, sql: &str) -> Output {
    Command::new(o2_binary()).arg(db).arg(sql).output().unwrap()
}
fn assert_locked(out: &Output) {
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("database is locked"),
        "expected SQLITE_BUSY: {out:?}"
    );
}
fn run<V: Vfs>(db: &Connection<V>, sql: &str) -> Vec<Vec<Value>> {
    let mut tail = sql;
    let mut rows = Vec::new();
    while let Some((mut statement, used)) = db.prepare(tail).unwrap() {
        while statement.step().unwrap() == Step::Row {
            rows.push(
                (0..statement.column_count())
                    .map(|i| statement.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        tail = &tail[used..];
    }
    rows
}
fn open(path: &str) -> mica_engine::Result<Connection<OsVfs>> {
    Connection::open(OsVfs, path, OpenOptions::default())
}
fn busy(error: mica_engine::Error) {
    assert_eq!(
        (error.code, error.message.as_str()),
        (ResultCode::Busy, "database is locked")
    );
}
const EXCLUSIVE: VfsOptions = VfsOptions {
    create: false,
    exclusive: true,
};

/// An O2 shell that keeps one connection open between statements.
struct Peer {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Peer {
    fn new(db: &str) -> Self {
        let mut child = Command::new(o2_binary())
            .arg(db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }
    /// Runs `sql` and returns its output once the shell has finished it.
    fn send(&mut self, sql: &str) -> String {
        writeln!(self.input, "{sql}\n.print --done--").unwrap();
        self.input.flush().unwrap();
        let mut text = String::new();
        loop {
            let mut line = String::new();
            assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "O2 exited");
            if line == "--done--\n" {
                return text;
            }
            text.push_str(&line);
        }
    }
    fn close(mut self) {
        writeln!(self.input, ".quit").unwrap();
        assert!(self.child.wait().unwrap().success());
    }
    /// Ends the process without letting SQLite finish or roll back its transaction.
    fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

const ROWS: &str = "CREATE TABLE t(id INTEGER PRIMARY KEY, a TEXT, b BLOB);
WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < 300)
INSERT INTO t(a, b) SELECT 'row' || i, zeroblob(i * 97 % 9000 + 100) FROM c;";

/// Leaves `path` with the hot journal of an O2 transaction that spilled into the database file
/// before its process died, and returns the database bytes from before that transaction.
fn hot_journal(path: &str) -> Vec<u8> {
    assert!(o2(path, ROWS).status.success());
    let before = std::fs::read(path).unwrap();
    let mut peer = Peer::new(path);
    peer.send("PRAGMA cache_size=3; BEGIN; DELETE FROM t WHERE id % 4 <> 0;");
    peer.kill();
    assert_ne!(std::fs::read(path).unwrap(), before, "O2 did not spill");
    assert!(Path::new(&format!("{path}-journal")).exists());
    before
}

#[test]
fn sqlite_finds_a_database_mica_has_open_locked() {
    let temp = Temp::new();
    // A rollback-journal database written by O2, and a Mica database (WAL format bytes).
    let sqlite = temp.path("sqlite.db");
    assert!(
        o2(&sqlite, "CREATE TABLE t(x); INSERT INTO t VALUES(1),(2);")
            .status
            .success()
    );
    let mica = temp.path("mica.db");
    run(
        &open(&mica).unwrap(),
        "CREATE TABLE t(x); INSERT INTO t VALUES(1),(2);",
    );
    for path in [sqlite, mica] {
        let db = open(&path).unwrap();
        assert_locked(&o2(&path, "SELECT count(*) FROM t"));
        assert_locked(&o2(&path, "INSERT INTO t VALUES(3)"));
        assert_eq!(
            run(&db, "SELECT count(*) FROM t"),
            [vec![Value::Integer(2)]]
        );
        drop(db);
        let out = o2(&path, "SELECT count(*) FROM t; PRAGMA integrity_check;");
        assert_eq!(out.stdout, b"2\nok\n", "{out:?}");
    }
}

#[test]
fn mica_finds_a_database_sqlite_has_open_locked() {
    let temp = Temp::new();
    let sqlite = temp.path("sqlite.db");
    assert!(
        o2(&sqlite, "CREATE TABLE t(x); INSERT INTO t VALUES(1),(2);")
            .status
            .success()
    );
    // A read transaction holds SHARED on a rollback-journal database.
    let mut peer = Peer::new(&sqlite);
    assert_eq!(peer.send("BEGIN; SELECT count(*) FROM t;"), "2\n");
    busy(open(&sqlite).err().unwrap());
    peer.send("COMMIT;");
    peer.close();
    assert_eq!(
        run(&open(&sqlite).unwrap(), "SELECT count(*) FROM t"),
        [vec![Value::Integer(2)]]
    );
    // On a WAL-format file an idle O2 connection keeps SHARED (sqlite3.c:58551-58555).
    let mica = temp.path("mica.db");
    run(
        &open(&mica).unwrap(),
        "CREATE TABLE t(x); INSERT INTO t VALUES(1),(2);",
    );
    let mut peer = Peer::new(&mica);
    assert_eq!(peer.send("SELECT count(*) FROM t;"), "2\n");
    busy(open(&mica).err().unwrap());
    peer.close();
    assert_eq!(
        run(&open(&mica).unwrap(), "SELECT count(*) FROM t"),
        [vec![Value::Integer(2)]]
    );
}

#[test]
fn mica_leaves_the_journal_of_a_live_sqlite_transaction_alone() {
    let temp = Temp::new();
    let path = temp.path("db");
    assert!(o2(&path, ROWS).status.success());
    // A small cache makes O2 spill pages into the database file mid-transaction: the journal
    // looks hot to anyone who ignores O2's RESERVED and EXCLUSIVE locks.
    let mut peer = Peer::new(&path);
    peer.send("PRAGMA cache_size=3; BEGIN; DELETE FROM t WHERE id % 4 <> 0;");
    let journal = format!("{path}-journal");
    let before = (
        std::fs::read(&path).unwrap(),
        std::fs::read(&journal).unwrap(),
    );
    busy(open(&path).err().unwrap());
    assert_eq!(
        (
            std::fs::read(&path).unwrap(),
            std::fs::read(&journal).unwrap()
        ),
        before
    );
    peer.send("COMMIT;");
    peer.close();
    assert_eq!(
        run(&open(&path).unwrap(), "SELECT count(*) FROM t"),
        [vec![Value::Integer(75)]]
    );
    assert_eq!(o2(&path, "PRAGMA integrity_check").stdout, b"ok\n");
}

#[test]
fn a_second_handle_in_this_process_is_busy() {
    let temp = Temp::new();
    let path = temp.path("db");
    assert!(o2(&path, "CREATE TABLE t(x)").status.success());
    let held = OsVfs.open(&path, EXCLUSIVE).unwrap();
    busy(OsVfs.open(&path, EXCLUSIVE).err().unwrap());
    // The refused open must not have released the first handle's lock.
    assert_locked(&o2(&path, "SELECT count(*) FROM t"));
    drop(held);
    drop(OsVfs.open(&path, EXCLUSIVE).unwrap());
    assert!(o2(&path, "SELECT count(*) FROM t").status.success());
}

#[test]
fn sqlite_sees_what_mica_wrote_between_its_transactions() {
    let temp = Temp::new();
    let path = temp.path("db");
    assert!(o2(&path, ROWS).status.success());
    let mut peer = Peer::new(&path);
    assert_eq!(peer.send("SELECT count(*) FROM t;"), "300\n");
    // Between autocommit statements O2 holds no lock on a rollback-journal database; Mica's
    // commit changes the file change counter, so O2 discards its page cache on the next
    // statement (sqlite3.c:62060-62089).
    run(&open(&path).unwrap(), "DELETE FROM t WHERE id > 100;");
    assert_eq!(
        peer.send("SELECT count(*) FROM t; PRAGMA integrity_check;"),
        "100\nok\n"
    );
    peer.close();
}

/// POSIX record locks belong to the process, and closing any descriptor of the file drops all
/// of them; open file description locks belong to the descriptor (Linux 3.15+).
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn another_name_for_the_file_does_not_release_the_lock() {
    let temp = Temp::new();
    let path = temp.path("db");
    let alias = temp.path("alias");
    assert!(o2(&path, "CREATE TABLE t(x)").status.success());
    std::fs::hard_link(&path, &alias).unwrap();
    let held = OsVfs.open(&path, EXCLUSIVE).unwrap();
    // The registry does not know the second name; the lock itself refuses it, and closing the
    // refused descriptor leaves the first handle's lock in place.
    busy(OsVfs.open(&alias, EXCLUSIVE).err().unwrap());
    assert_locked(&o2(&path, "SELECT count(*) FROM t"));
    drop(held);
    assert!(o2(&alias, "SELECT count(*) FROM t").status.success());
}

/// A VFS that wraps another and forwards everything, as wrappers must for `full_path`.
#[derive(Clone, Copy)]
struct Forward(OsVfs);
impl Vfs for Forward {
    type File = <OsVfs as Vfs>::File;
    fn open(&self, path: &str, options: VfsOptions) -> mica_types::Result<Self::File> {
        self.0.open(path, options)
    }
    fn delete(&self, path: &str) -> mica_types::Result<()> {
        self.0.delete(path)
    }
    fn exists(&self, path: &str) -> mica_types::Result<bool> {
        self.0.exists(path)
    }
    fn sync_dir(&self, path: &str) -> mica_types::Result<()> {
        self.0.sync_dir(path)
    }
    fn full_path(&self, path: &str) -> mica_types::Result<String> {
        self.0.full_path(path)
    }
}

/// Every public way to open a database through `alias.db -> real.db` uses SQLite's names for
/// the journal and the WAL, those of the resolved path (sqlite3.c:61583-61599).
#[cfg(unix)]
#[test]
fn a_symbolic_link_names_the_recovery_files_of_its_target() {
    type Opener = fn(&str) -> mica_types::Result<()>;
    fn connection<V: Vfs>(vfs: V, path: &str) -> mica_types::Result<()> {
        let db = Connection::open(vfs, path, OpenOptions::default())?;
        // Connection::open only reserves the file; the first schema read opens the pager.
        let mut statement = db.prepare("SELECT count(*) FROM sqlite_schema")?.unwrap().0;
        while statement.step()? == Step::Row {}
        Ok(())
    }
    let openers: [(&str, Opener); 3] = [
        ("Connection", |p| connection(OsVfs, p)),
        ("TxnPager", |p| {
            TxnPager::open(OsVfs, p, false, 4096, 0, 16).map(drop)
        }),
        ("wrapped Connection", |p| connection(Forward(OsVfs), p)),
    ];
    for (label, opener) in openers {
        let temp = Temp::new();
        let real = temp.path("real.db");
        let alias = temp.path("alias.db");
        std::os::unix::fs::symlink("real.db", &alias).unwrap();
        let before = hot_journal(&real);
        opener(&alias).unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), before, "{label}");
        assert!(!Path::new(&format!("{real}-journal")).exists(), "{label}");
        assert_eq!(
            o2(&real, "PRAGMA integrity_check").stdout,
            b"ok\n",
            "{label}"
        );
        // A nonempty WAL beside the target is found through the link too.
        std::fs::write(format!("{real}-wal"), b"x").unwrap();
        let error = opener(&alias).err().unwrap();
        assert_eq!(error.code, ResultCode::CantOpen, "{label}: {error:?}");
        assert!(
            error.message.contains(&format!("{real}-wal")),
            "{label}: {error:?}"
        );
    }
}

/// A relative path is resolved once, when the database is opened, so a later change of the
/// current directory cannot move its journal (unixFullPathname, sqlite3.c:44669-44676).
#[cfg(unix)]
#[test]
fn a_relative_path_is_resolved_when_the_database_opens() {
    let temp = Temp::new();
    let real = temp.path("db");
    let cwd = std::env::current_dir().unwrap();
    let relative = pathdiff(&temp.0, &cwd).join("db");
    let pager = TxnPager::open(OsVfs, relative.to_str().unwrap(), true, 4096, 0, 16).unwrap();
    assert_eq!(pager.path(), real);
}

/// `to` relative to `from`, both absolute and free of symbolic links.
fn pathdiff(to: &Path, from: &Path) -> PathBuf {
    let from = from.canonicalize().unwrap();
    let (to, from): (Vec<_>, Vec<_>) = (to.components().collect(), from.components().collect());
    let common = to.iter().zip(&from).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for c in &to[common..] {
        out.push(c);
    }
    out
}
