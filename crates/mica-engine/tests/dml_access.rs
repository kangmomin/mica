//! Candidate collection must seek the same B-trees as SELECT before the two-pass writes.
use mica_engine::{Connection, OpenOptions, Result, Step};
use mica_storage::vfs::{MemoryFile, MemoryVfs, OpenOptions as FileOptions, Vfs, VfsFile};
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
struct CountReads {
    inner: MemoryVfs,
    reads: Rc<Cell<usize>>,
}
struct CountFile {
    inner: MemoryFile,
    reads: Rc<Cell<usize>>,
}
impl Vfs for CountReads {
    type File = CountFile;
    fn open(&self, path: &str, options: FileOptions) -> Result<Self::File> {
        Ok(CountFile {
            inner: self.inner.open(path, options)?,
            reads: self.reads.clone(),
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
impl VfsFile for CountFile {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        self.reads.set(self.reads.get() + 1);
        self.inner.read_at(offset, buf)
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        self.inner.write_at(offset, data)
    }
    fn truncate(&mut self, len: u64) -> Result<()> {
        self.inner.truncate(len)
    }
    fn size(&mut self) -> Result<u64> {
        self.inner.size()
    }
    fn sync(&mut self) -> Result<()> {
        self.inner.sync()
    }
}

fn run<V: Vfs>(db: &Connection<V>, sql: &str) {
    let mut tail = sql;
    while let Some((mut statement, used)) = db.prepare(tail).unwrap() {
        while statement.step().unwrap() == Step::Row {}
        tail = &tail[used..];
    }
}

#[test]
fn update_and_delete_probe_without_reading_the_whole_table() {
    let vfs = MemoryVfs::new();
    let options = OpenOptions {
        page_size: 512,
        cache_pages: 0,
        ..OpenOptions::default()
    };
    let db = Connection::open(vfs.clone(), "db", options).unwrap();
    run(
        &db,
        "CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT, c INT); CREATE INDEX tc ON t(c); BEGIN;",
    );
    let payload = "payload".repeat(40);
    for n in 1..=1000 {
        run(&db, &format!("INSERT INTO t VALUES({n},'{payload}',{n});"));
    }
    run(&db, "COMMIT;");
    db.close().unwrap();
    let fixture = vfs.file_bytes("db").unwrap();
    for (predicate, expected) in [
        ("a = 500", 1),
        ("rowid = 500", 1),
        ("a >= 999", 2),
        ("998 < a", 2),
        ("a <= 2", 2),
        ("3 > a", 2),
        ("c = 500", 1),
        ("500 = c", 1),
        ("a = -1", 0),
        ("c = -1", 0),
    ] {
        for action in ["UPDATE t SET b = b || 'x'", "DELETE FROM t"] {
            vfs.set_file_bytes("db", fixture.clone());
            let counter = CountReads {
                inner: vfs.clone(),
                reads: Rc::new(Cell::new(0)),
            };
            let db = Connection::open(counter.clone(), "db", options).unwrap();
            let sql = format!("{action} WHERE {predicate}");
            let (mut statement, _) = db.prepare(&sql).unwrap().unwrap();
            counter.reads.set(0);
            assert_eq!(statement.step().unwrap(), Step::Done);
            assert_eq!(db.changes(), expected, "{sql}");
            // Even with no clean-page cache, a probe and up to two row writes
            // need far fewer reads than walking this 1,000-row table.
            assert!(
                counter.reads.get() < 150,
                "{sql}: {} reads",
                counter.reads.get()
            );
            drop(statement);
            db.close().unwrap();
        }
    }
}
