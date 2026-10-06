//! Changing the page size of an empty database keeps the database file's handle, and with it the
//! lock an exclusive handle holds for the connection's lifetime, instead of closing and reopening
//! the file (sqlite3BtreeSetPageSize, sqlite3.c:73146-73189, changes no file handle either).
use mica_engine::{Connection, OpenOptions, Result, Step, Value};
use mica_storage::vfs::{MemoryFile, MemoryVfs, OpenOptions as FileOptions, Vfs, VfsFile};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

#[derive(Default)]
struct Counts {
    opened: BTreeMap<String, usize>,
    closed: BTreeMap<String, usize>,
}
#[derive(Clone)]
struct Counting {
    inner: MemoryVfs,
    counts: Rc<RefCell<Counts>>,
}
struct CountingFile {
    inner: MemoryFile,
    path: String,
    counts: Rc<RefCell<Counts>>,
}
impl Drop for CountingFile {
    fn drop(&mut self) {
        *self
            .counts
            .borrow_mut()
            .closed
            .entry(self.path.clone())
            .or_default() += 1;
    }
}
impl Vfs for Counting {
    type File = CountingFile;
    fn open(&self, path: &str, options: FileOptions) -> Result<Self::File> {
        let inner = self.inner.open(path, options)?;
        *self
            .counts
            .borrow_mut()
            .opened
            .entry(path.to_owned())
            .or_default() += 1;
        Ok(CountingFile {
            inner,
            path: path.to_owned(),
            counts: Rc::clone(&self.counts),
        })
    }
    fn delete(&self, path: &str) -> Result<()> {
        self.inner.delete(path)
    }
    fn exists(&self, path: &str) -> Result<bool> {
        self.inner.exists(path)
    }
    fn sync_dir(&self, path: &str) -> Result<()> {
        self.inner.sync_dir(path)
    }
    fn full_path(&self, path: &str) -> Result<String> {
        self.inner.full_path(path)
    }
}
impl VfsFile for CountingFile {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        self.inner.read_at(offset, buf)
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        self.inner.write_at(offset, data)
    }
    fn sync(&mut self) -> Result<()> {
        self.inner.sync()
    }
    fn truncate(&mut self, len: u64) -> Result<()> {
        self.inner.truncate(len)
    }
    fn size(&mut self) -> Result<u64> {
        self.inner.size()
    }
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

fn check(read_schema_first: bool) {
    let counts = Rc::new(RefCell::new(Counts::default()));
    let vfs = Counting {
        inner: MemoryVfs::new(),
        counts: Rc::clone(&counts),
    };
    let db = Connection::open(vfs, "db", OpenOptions::default()).unwrap();
    if read_schema_first {
        // Opens the pager and loads the empty catalog, which later statements reuse.
        assert_eq!(
            run(&db, "SELECT count(*) FROM sqlite_schema"),
            [vec![Value::Integer(0)]]
        );
    }
    run(
        &db,
        "PRAGMA page_size=1024; CREATE TABLE t(x); INSERT INTO t VALUES(1);",
    );
    assert_eq!(run(&db, "PRAGMA page_size"), [vec![Value::Integer(1024)]]);
    assert_eq!(counts.borrow().opened.get("db"), Some(&1));
    assert_eq!(counts.borrow().closed.get("db"), None);
    drop(db);
    assert_eq!(counts.borrow().closed.get("db"), Some(&1));
}

#[test]
fn page_size_change_on_an_opened_empty_database_keeps_the_file() {
    check(true);
}

#[test]
fn page_size_change_before_the_pager_opens_keeps_the_file() {
    check(false);
}
