use mica_storage::btree::{Btree, Diagnostics, KeyField, KeySpec, Meta, SeekOp, TreeKind};
use mica_storage::paged_btree::PagedBtree;
use mica_storage::record;
use mica_storage::txn_pager::TxnPager;
use mica_storage::vfs::{OpenOptions, Vfs, VfsFile};
use mica_types::{Collation, ResultCode, Value};
use mica_vfs_os::OsVfs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        // JOB-local temporary files: the task explicitly forbids outside-JOB writes.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp/storage-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn db(&self) -> String {
        self.0.join("db").to_str().unwrap().to_owned()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn oracle(db: &str, sql: &str, stats: bool) -> String {
    let binary = if stats { "sqlite3-dbstat" } else { "sqlite3" };
    let exe = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.oracles/build")
        .join(binary);
    let output = Command::new(exe).arg(db).arg(sql).output().unwrap();
    assert!(
        output.status.success(),
        "O2: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
type Db = PagedBtree<TxnPager<OsVfs>>;
fn open(path: &str, ps: usize, reserved: usize) -> Db {
    PagedBtree::new(TxnPager::open(OsVfs, path, true, ps, reserved, 4).unwrap())
}
fn spec() -> KeySpec {
    KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    }
}
fn schema(b: &mut Db, ps: usize) -> (u32, u32) {
    b.begin_write().unwrap();
    b.set_meta(Meta::SchemaFormat, 4).unwrap();
    b.set_meta(Meta::TextEncoding, 1).unwrap();
    b.set_meta(Meta::SchemaCookie, 1).unwrap();
    let t = b.create_tree(TreeKind::Table).unwrap();
    let i = b.create_tree(TreeKind::Index).unwrap();
    let mut c = b.table_cursor(1).unwrap();
    for (rowid, kind, name, root, sql) in [
        (1, "table", "t", t, "CREATE TABLE t(a,b)"),
        (2, "index", "i", i, "CREATE INDEX i ON t(b)"),
    ] {
        let mut payload = Vec::new();
        record::encode(
            &[
                Value::text(kind),
                Value::text(name),
                Value::text("t"),
                Value::Integer(i64::from(root)),
                Value::text(sql),
            ],
            4,
            &mut payload,
        );
        b.table_insert(&mut c, rowid, &payload).unwrap();
    }
    assert!(ps >= 512);
    (t, i)
}
fn rows(ps: usize, res: usize) -> Vec<(i64, Value, Value)> {
    let u = ps - res;
    let x = u - 35;
    let ix = (u - 12) * 64 / 255 - 23;
    let m = (u - 12) * 32 / 255 - 23;
    let sizes = [
        0,
        1,
        m - 1,
        m,
        m + 1,
        ix - 1,
        ix,
        ix + 1,
        x - 1,
        x,
        x + 1,
        u * 2 + 7,
    ];
    (1..=2100)
        .map(|r| {
            let a = if r % 2 == 0 {
                Value::Integer(-r * 1000)
            } else {
                Value::Real(r as f64 + 0.125)
            };
            let len = if r <= 48 {
                sizes[(r as usize / 2) % sizes.len()]
            } else {
                20 + (r as usize % 41)
            };
            let mut bytes = vec![b'a' + (r % 26) as u8; len];
            if len > 12 {
                let suffix = format!("{r:012}");
                bytes[len - 12..].copy_from_slice(suffix.as_bytes());
            }
            let v = if r % 2 == 0 {
                Value::blob(&bytes)
            } else {
                Value::Text(bytes.into())
            };
            (r, a, v)
        })
        .collect()
}
fn expected(rows: &[(i64, Value, Value)]) -> String {
    let mut out = String::new();
    for (r, a, b) in rows {
        let (kind, num) = match a {
            Value::Integer(n) => ("integer", n.to_string()),
            Value::Real(n) => ("real", n.to_string()),
            Value::Blob(bytes) => (
                "blob",
                format!(
                    "X'{}'",
                    bytes
                        .as_bytes()
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<String>()
                ),
            ),
            _ => unreachable!(),
        };
        let (bk, bytes) = match b {
            Value::Text(t) => ("text", t.as_bytes()),
            Value::Blob(t) => ("blob", t.as_bytes()),
            _ => unreachable!(),
        };
        use std::fmt::Write;
        writeln!(
            out,
            "{r}|{kind}|{num}|{bk}|{}|{}",
            bytes.len(),
            bytes.iter().map(|b| format!("{b:02X}")).collect::<String>()
        )
        .unwrap();
    }
    out
}
fn assert_oracle(path: &str, rows: &[(i64, Value, Value)]) {
    assert_eq!(oracle(path, "PRAGMA integrity_check", false), "ok\n");
    assert_eq!(
        oracle(
            path,
            "SELECT rowid,typeof(a),quote(a),typeof(b),length(CAST(b AS BLOB)),hex(b) FROM t ORDER BY rowid",
            false
        ),
        expected(rows)
    );
    let mut sorted = rows.to_vec();
    sorted.sort_by(|a, b| {
        spec().compare_entries(
            std::slice::from_ref(&a.2),
            a.0,
            std::slice::from_ref(&b.2),
            b.0,
        )
    });
    let want = sorted
        .iter()
        .map(|(r, _, _)| format!("{r}\n"))
        .collect::<String>();
    assert_eq!(
        oracle(
            path,
            "SELECT rowid FROM t INDEXED BY i ORDER BY b,rowid",
            false
        ),
        want
    );
}

#[test]
fn sqlite_reads_mica_geometry_overflow_and_deletions() {
    for ps in [512, 1024, 4096, 65536] {
        for res in [0, 32] {
            let temp = Temp::new();
            let path = temp.db();
            let mut b = open(&path, ps, res);
            let (t, i) = schema(&mut b, ps);
            let all = rows(ps, res);
            let mut tc = b.table_cursor(t).unwrap();
            let mut ic = b.index_cursor(i, &spec()).unwrap();
            for (r, a, key) in &all {
                let mut payload = Vec::new();
                record::encode(&[a.clone(), key.clone()], 4, &mut payload);
                b.table_insert(&mut tc, *r, &payload).unwrap();
                b.index_insert(&mut ic, std::slice::from_ref(key), *r)
                    .unwrap();
            }
            assert!(b.integrity_check(&[1, t, i], 20).unwrap().is_empty());
            b.commit().unwrap();
            drop(b);
            assert_oracle(&path, &all);
            let mut b = open(&path, ps, res);
            b.begin_write().unwrap();
            let mut tc = b.table_cursor(t).unwrap();
            let mut ic = b.index_cursor(i, &spec()).unwrap();
            let mut valid = b.first(&mut tc).unwrap();
            while valid {
                if b.rowid(&mut tc).unwrap() % 11 != 0 {
                    b.delete(&mut tc).unwrap();
                }
                valid = b.next(&mut tc).unwrap();
            }
            let mut valid = b.first(&mut ic).unwrap();
            while valid {
                if b.rowid(&mut ic).unwrap() % 11 != 0 {
                    b.delete(&mut ic).unwrap();
                }
                valid = b.next(&mut ic).unwrap();
            }
            assert!(b.integrity_check(&[1, t, i], 20).unwrap().is_empty());
            b.commit().unwrap();
            drop(b);
            let left = all
                .into_iter()
                .filter(|(r, _, _)| r % 11 == 0)
                .collect::<Vec<_>>();
            assert_oracle(&path, &left);
            let mut b = open(&path, ps, res);
            b.begin_read().unwrap();
            let mut stats = Vec::new();
            for root in [1, t, i] {
                stats.extend(b.page_stats(root).unwrap());
            }
            let actual = stats
                .iter()
                .map(|s| {
                    format!(
                        "{}|{}|{}|{}|{}|{}\n",
                        s.pgno, s.path, s.ncell, s.payload, s.unused, s.mx_payload
                    )
                })
                .collect::<String>();
            let mut actual = actual.lines().collect::<Vec<_>>();
            actual.sort();
            // The open pager holds the database's lock for its lifetime; SQLite needs it free.
            drop(b);
            let reference = oracle(
                &path,
                "SELECT pageno,path,ncell,payload,unused,mx_payload FROM dbstat",
                true,
            );
            let mut reference = reference.lines().collect::<Vec<_>>();
            reference.sort();
            assert_eq!(actual, reference, "geometry {ps}/{res}");
        }
    }
}

#[test]
fn mica_reads_and_modifies_sqlite_files() {
    let temp = Temp::new();
    let path = temp.db();
    assert!(oracle(&path,"PRAGMA page_size=512; PRAGMA journal_mode=DELETE; CREATE TABLE t(a,b); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1700) INSERT INTO t SELECT x,printf('%0600d',x) FROM n; CREATE INDEX i ON t(b); DELETE FROM t WHERE a%7=0;",false).contains("delete"));
    let roots = oracle(
        &path,
        "SELECT rootpage FROM sqlite_schema ORDER BY type DESC",
        false,
    );
    let roots = roots
        .lines()
        .map(|s| s.parse::<u32>().unwrap())
        .collect::<Vec<_>>();
    let (t, i) = (roots[0], roots[1]);
    let mut b = open(&path, 4096, 32);
    b.begin_read().unwrap();
    let mut c = b.table_cursor(t).unwrap();
    let mut out = Vec::new();
    let mut valid = b.first(&mut c).unwrap();
    let mut seen = Vec::new();
    while valid {
        let r = b.rowid(&mut c).unwrap();
        b.payload(&mut c, &mut out).unwrap();
        assert_eq!(
            record::decode(&out).unwrap(),
            vec![Value::Integer(r), Value::text(&format!("{r:0600}"))]
        );
        seen.push(r);
        valid = b.next(&mut c).unwrap();
    }
    assert_eq!(seen, (1..=1700).filter(|r| r % 7 != 0).collect::<Vec<_>>());
    let mut c = b.index_cursor(i, &spec()).unwrap();
    let mut valid = b.first(&mut c).unwrap();
    let mut keys = Vec::new();
    let mut indexed = Vec::new();
    while valid {
        let r = b.rowid(&mut c).unwrap();
        b.index_key(&mut c, &mut keys).unwrap();
        assert_eq!(keys, vec![Value::text(&format!("{r:0600}"))]);
        indexed.push(r);
        valid = b.next(&mut c).unwrap();
    }
    assert_eq!(seen, indexed);
    assert!(b.integrity_check(&[1, t, i], 20).unwrap().is_empty());
    b.begin_write().unwrap();
    let mut c = b.table_cursor(t).unwrap();
    b.seek_rowid(&mut c, 1, SeekOp::Eq).unwrap();
    b.delete(&mut c).unwrap();
    let mut c = b.index_cursor(i, &spec()).unwrap();
    b.seek_index(&mut c, &[Value::text(&format!("{:0600}", 1))], SeekOp::Eq)
        .unwrap();
    b.delete(&mut c).unwrap();
    b.commit().unwrap();
    drop(b);
    assert_eq!(oracle(&path, "PRAGMA integrity_check", false), "ok\n");
}

#[test]
fn os_vfs_io_and_locks() {
    let temp = Temp::new();
    let path = temp.db();
    let opts = OpenOptions {
        create: true,
        exclusive: true,
    };
    let mut f = OsVfs.open(&path, opts).unwrap();
    assert_eq!(
        OsVfs.open(&path, opts).err().unwrap().code,
        ResultCode::Busy
    );
    let alias = temp.0.join(".").join("db");
    assert_eq!(
        OsVfs
            .open(alias.to_str().unwrap(), opts)
            .err()
            .unwrap()
            .code,
        ResultCode::Busy
    );
    f.write_at(5, b"xy").unwrap();
    f.sync().unwrap();
    let mut buf = [9; 9];
    assert_eq!(f.read_at(0, &mut buf).unwrap(), 7);
    assert_eq!(&buf[..7], b"\0\0\0\0\0xy");
    f.truncate(6).unwrap();
    assert_eq!(f.size().unwrap(), 6);
    drop(f);
    let mut f = OsVfs.open(&path, opts).unwrap();
    OsVfs.delete(&path).unwrap();
    assert!(!OsVfs.exists(&path).unwrap());
    f.write_at(0, b"z").unwrap();
    OsVfs.delete(&path).unwrap();
    OsVfs.sync_dir(&path).unwrap();
}

#[derive(Clone)]
struct CrashVfs {
    remaining: std::rc::Rc<std::cell::Cell<Option<usize>>>,
}
struct CrashFile {
    file: <OsVfs as Vfs>::File,
    remaining: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    database: bool,
}
impl Vfs for CrashVfs {
    type File = CrashFile;
    fn open(&self, path: &str, options: OpenOptions) -> mica_types::Result<CrashFile> {
        Ok(CrashFile {
            file: OsVfs.open(path, options)?,
            remaining: self.remaining.clone(),
            database: !path.ends_with("-journal"),
        })
    }
    fn delete(&self, path: &str) -> mica_types::Result<()> {
        OsVfs.delete(path)
    }
    fn exists(&self, path: &str) -> mica_types::Result<bool> {
        OsVfs.exists(path)
    }
    fn sync_dir(&self, path: &str) -> mica_types::Result<()> {
        OsVfs.sync_dir(path)
    }
    fn full_path(&self, path: &str) -> mica_types::Result<String> {
        OsVfs.full_path(path)
    }
}
impl VfsFile for CrashFile {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> mica_types::Result<usize> {
        self.file.read_at(offset, out)
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> mica_types::Result<()> {
        if self.database
            && let Some(left) = self.remaining.get()
        {
            if left == 0 {
                // A torn database page after the durable journal is published.
                self.file.write_at(offset, &data[..data.len() / 2])?;
                // The same torn 4 KiB sector may damage an unchanged 512-byte
                // neighbour. Recovery must restore that page too.
                let sector = offset / 4096 * 4096;
                let neighbour = if offset == sector {
                    sector + 512
                } else {
                    sector
                };
                if neighbour + 512 <= self.file.size()? {
                    self.file.write_at(neighbour, &[0xee; 512])?;
                }
                return Err(mica_types::Error::new(
                    ResultCode::IoErr,
                    "injected power loss",
                ));
            }
            self.remaining.set(Some(left - 1));
        }
        self.file.write_at(offset, data)
    }
    fn sync(&mut self) -> mica_types::Result<()> {
        self.file.sync()
    }
    fn truncate(&mut self, len: u64) -> mica_types::Result<()> {
        self.file.truncate(len)
    }
    fn size(&mut self) -> mica_types::Result<u64> {
        self.file.size()
    }
}

#[test]
fn hot_mica_journal_recovers_in_both_engines() {
    let baseline = Temp::new();
    let path = baseline.db();
    let mut b = open(&path, 512, 0);
    let (t, i) = schema(&mut b, 512);
    let all = rows(512, 0).into_iter().take(150).collect::<Vec<_>>();
    let mut tc = b.table_cursor(t).unwrap();
    let mut ic = b.index_cursor(i, &spec()).unwrap();
    for (r, a, key) in &all {
        let mut p = Vec::new();
        record::encode(&[a.clone(), key.clone()], 4, &mut p);
        b.table_insert(&mut tc, *r, &p).unwrap();
        b.index_insert(&mut ic, std::slice::from_ref(key), *r)
            .unwrap();
    }
    b.commit().unwrap();
    drop(b);
    let original = std::fs::read(&path).unwrap();
    assert_eq!(&original[18..20], &[2, 2]);
    for successful_writes in [0, 1, 3, 8] {
        let crash = Temp::new();
        let path = crash.db();
        std::fs::write(&path, &original).unwrap();
        let budget = std::rc::Rc::new(std::cell::Cell::new(None));
        let pager = TxnPager::open(
            CrashVfs {
                remaining: budget.clone(),
            },
            &path,
            false,
            4096,
            0,
            2,
        )
        .unwrap();
        let mut b = PagedBtree::new(pager);
        b.begin_write().unwrap();
        b.clear_tree(t).unwrap();
        b.clear_tree(i).unwrap();
        b.set_meta(Meta::UserVersion, 999).unwrap();
        let mut c = b.table_cursor(t).unwrap();
        let mut changed = Vec::new();
        record::encode(
            &[Value::Integer(-1), Value::blob(&vec![0xab; 8000])],
            4,
            &mut changed,
        );
        b.table_insert(&mut c, -1, &changed).unwrap();
        budget.set(Some(successful_writes));
        assert_eq!(b.commit().unwrap_err().code, ResultCode::IoErr);
        drop(b);
        assert!(Path::new(&format!("{path}-journal")).exists());
        let sqlite = Temp::new();
        let sqlite_path = sqlite.db();
        std::fs::copy(&path, &sqlite_path).unwrap();
        std::fs::copy(format!("{path}-journal"), format!("{sqlite_path}-journal")).unwrap();
        let mut b = open(&path, 4096, 0);
        b.begin_read().unwrap();
        let mut c = b.table_cursor(t).unwrap();
        let mut seen = Vec::new();
        let mut p = Vec::new();
        let mut valid = b.first(&mut c).unwrap();
        while valid {
            b.payload(&mut c, &mut p).unwrap();
            let fields = record::decode(&p).unwrap();
            seen.push((
                b.rowid(&mut c).unwrap(),
                fields[0].clone(),
                fields[1].clone(),
            ));
            valid = b.next(&mut c).unwrap();
        }
        assert_eq!(seen, all);
        assert_eq!(b.meta(Meta::UserVersion).unwrap(), 0);
        b.commit().unwrap();
        drop(b);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_oracle(&path, &all);
        assert_oracle(&sqlite_path, &all);
        assert!(!Path::new(&format!("{path}-journal")).exists());
        assert!(!Path::new(&format!("{sqlite_path}-journal")).exists());
    }
}

#[test]
fn mica_recovers_sqlite_spilled_hot_journal() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let temp = Temp::new();
    let path = temp.db();
    oracle(
        &path,
        "PRAGMA page_size=512; PRAGMA journal_mode=DELETE; CREATE TABLE t(a); WITH RECURSIVE r(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM r WHERE x<400) INSERT INTO t SELECT printf('%0600d',x) FROM r;",
        false,
    );
    let before = std::fs::read(&path).unwrap();
    let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.oracles/build/sqlite3");
    let mut child = Command::new(binary)
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"PRAGMA cache_size=5; BEGIN IMMEDIATE; UPDATE t SET a=printf('%0700d',rowid+1000);\n.print ready\n").unwrap();
    input.flush().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    child.kill().unwrap();
    child.wait().unwrap();
    drop(input);
    assert!(Path::new(&format!("{path}-journal")).exists());
    let reference = Temp::new();
    std::fs::copy(&path, reference.db()).unwrap();
    std::fs::copy(
        format!("{path}-journal"),
        format!("{}-journal", reference.db()),
    )
    .unwrap();
    let mut b = open(&path, 4096, 0);
    b.begin_read().unwrap();
    let mut c = b.table_cursor(2).unwrap();
    let mut p = Vec::new();
    let mut n = 0;
    let mut valid = b.first(&mut c).unwrap();
    while valid {
        let r = b.rowid(&mut c).unwrap();
        b.payload(&mut c, &mut p).unwrap();
        assert_eq!(
            record::decode(&p).unwrap(),
            vec![Value::text(&format!("{r:0600}"))]
        );
        n += 1;
        valid = b.next(&mut c).unwrap();
    }
    assert_eq!(n, 400);
    b.commit().unwrap();
    drop(b);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(oracle(&path, "PRAGMA integrity_check", false), "ok\n");
    assert_eq!(
        oracle(&reference.db(), "PRAGMA integrity_check", false),
        "ok\n"
    );
    assert_eq!(std::fs::read(reference.db()).unwrap(), before);
}

fn check_model<B: Btree>(
    b: &mut B,
    model: &mut mica_storage::model::ModelBtree,
    roots: (u32, u32),
    mr: (u32, u32),
) {
    let mut tc = b.table_cursor(roots.0).unwrap();
    let mut mt = model.table_cursor(mr.0).unwrap();
    let mut actual = b.first(&mut tc).unwrap();
    let mut expected = model.first(&mut mt).unwrap();
    let (mut p, mut q) = (Vec::new(), Vec::new());
    while actual || expected {
        assert_eq!(actual, expected);
        assert_eq!(b.rowid(&mut tc).unwrap(), model.rowid(&mut mt).unwrap());
        b.payload(&mut tc, &mut p).unwrap();
        model.payload(&mut mt, &mut q).unwrap();
        assert_eq!(p, q);
        actual = b.next(&mut tc).unwrap();
        expected = model.next(&mut mt).unwrap();
    }
    let mut ic = b.index_cursor(roots.1, &spec()).unwrap();
    let mut mi = model.index_cursor(mr.1, &spec()).unwrap();
    let (mut p, mut q) = (Vec::new(), Vec::new());
    actual = b.first(&mut ic).unwrap();
    expected = model.first(&mut mi).unwrap();
    while actual || expected {
        assert_eq!(actual, expected);
        assert_eq!(b.rowid(&mut ic).unwrap(), model.rowid(&mut mi).unwrap());
        b.index_key(&mut ic, &mut p).unwrap();
        model.index_key(&mut mi, &mut q).unwrap();
        assert_eq!(p, q);
        actual = b.next(&mut ic).unwrap();
        expected = model.next(&mut mi).unwrap();
    }
}

fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

#[test]
fn randomized_incremental_trees_match_model_and_sqlite() {
    use mica_storage::model::ModelBtree;
    for ps in [512, 4096] {
        let temp = Temp::new();
        let path = temp.db();
        let mut b = open(&path, ps, 0);
        let roots = schema(&mut b, ps);
        let mut model = ModelBtree::new();
        model.begin_write().unwrap();
        let mr = (
            model.create_tree(TreeKind::Table).unwrap(),
            model.create_tree(TreeKind::Index).unwrap(),
        );
        let (mut tc, mut ic) = (
            b.table_cursor(roots.0).unwrap(),
            b.index_cursor(roots.1, &spec()).unwrap(),
        );
        let (mut mt, mut mi) = (
            model.table_cursor(mr.0).unwrap(),
            model.index_cursor(mr.1, &spec()).unwrap(),
        );
        let mut rows = std::collections::BTreeMap::new();
        let mut rng = ps as u64;
        let ix = (ps - 12) * 64 / 255 - 23;
        let sizes = [
            0,
            1,
            ix - 1,
            ix,
            ix + 1,
            ps - 36,
            ps - 35,
            ps - 34,
            ps + 1,
            ps * 3,
        ];
        for step in 0..5000 {
            let rowid = (random(&mut rng) % 900) as i64 - 450;
            if let Some((_, old)) = rows.remove(&rowid) {
                assert!(b.seek_rowid(&mut tc, rowid, SeekOp::Eq).unwrap());
                assert!(model.seek_rowid(&mut mt, rowid, SeekOp::Eq).unwrap());
                // Unique text prefixes make a prefix seek identify the exact index entry.
                assert!(
                    b.seek_index(&mut ic, std::slice::from_ref(&old), SeekOp::Eq)
                        .unwrap()
                );
                assert!(
                    model
                        .seek_index(&mut mi, std::slice::from_ref(&old), SeekOp::Eq)
                        .unwrap()
                );
                b.delete(&mut ic).unwrap();
                model.delete(&mut mi).unwrap();
                if random(&mut rng).is_multiple_of(3) {
                    b.delete(&mut tc).unwrap();
                    model.delete(&mut mt).unwrap();
                    continue;
                }
            }
            let len = sizes[(random(&mut rng) as usize) % sizes.len()];
            let key = Value::text(&format!("{rowid:+05}:{}", "x".repeat(len)));
            let a = Value::blob(&vec![
                (step % 251) as u8;
                sizes[(random(&mut rng) as usize) % sizes.len()]
            ]);
            let mut payload = Vec::new();
            record::encode(&[a.clone(), key.clone()], 4, &mut payload);
            b.table_insert(&mut tc, rowid, &payload).unwrap();
            model.table_insert(&mut mt, rowid, &payload).unwrap();
            b.index_insert(&mut ic, std::slice::from_ref(&key), rowid)
                .unwrap();
            model
                .index_insert(&mut mi, std::slice::from_ref(&key), rowid)
                .unwrap();
            rows.insert(rowid, (a, key));
            if step % 100 == 0 {
                check_model(&mut b, &mut model, roots, mr);
                let errors = b.integrity_check(&[1, roots.0, roots.1], 10).unwrap();
                assert!(errors.is_empty(), "page size {ps}, step {step}: {errors:?}");
            }
        }
        check_model(&mut b, &mut model, roots, mr);
        assert!(
            b.integrity_check(&[1, roots.0, roots.1], 10)
                .unwrap()
                .is_empty()
        );
        b.commit().unwrap();
        drop(b);
        let rows = rows
            .into_iter()
            .map(|(r, (a, key))| (r, a, key))
            .collect::<Vec<_>>();
        assert_oracle(&path, &rows);
    }
}

#[test]
#[ignore = "release benchmark: 100k inserts and 50k deletes per workload"]
fn benchmark_memory_mutations() {
    use mica_storage::vfs::MemoryVfs;
    use std::time::Instant;
    for random_order in [false, true] {
        let mut b =
            PagedBtree::new(TxnPager::open(MemoryVfs::new(), "bench", true, 4096, 0, 128).unwrap());
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Table).unwrap();
        let mut c = b.table_cursor(root).unwrap();
        let mut ids = (0..100_000i64).collect::<Vec<_>>();
        if random_order {
            let mut state = 123;
            for i in (1..ids.len()).rev() {
                ids.swap(i, (random(&mut state) % (i as u64 + 1)) as usize);
            }
        }
        let start = Instant::now();
        for &rowid in &ids {
            b.table_insert(&mut c, rowid, &[42; 50]).unwrap();
        }
        b.commit().unwrap();
        eprintln!(
            "100k {} table inserts + commit: {:.3}s",
            if random_order { "random" } else { "sequential" },
            start.elapsed().as_secs_f64()
        );
        b.begin_write().unwrap();
        let mut c = b.table_cursor(root).unwrap();
        let start = Instant::now();
        for rowid in (0..100_000).step_by(2) {
            assert!(b.seek_rowid(&mut c, rowid, SeekOp::Eq).unwrap());
            b.delete(&mut c).unwrap();
        }
        b.commit().unwrap();
        eprintln!(
            "50k deletes after {} inserts + commit: {:.3}s",
            if random_order { "random" } else { "sequential" },
            start.elapsed().as_secs_f64()
        );
    }
    let mut b =
        PagedBtree::new(TxnPager::open(MemoryVfs::new(), "index", true, 4096, 0, 128).unwrap());
    b.begin_write().unwrap();
    b.set_meta(Meta::SchemaFormat, 4).unwrap();
    let root = b.create_tree(TreeKind::Index).unwrap();
    let mut c = b.index_cursor(root, &spec()).unwrap();
    let start = Instant::now();
    for rowid in 0..100_000 {
        b.index_insert(&mut c, &[Value::text(&format!("key-{rowid:045}"))], rowid)
            .unwrap();
    }
    b.commit().unwrap();
    eprintln!(
        "100k text index inserts + commit: {:.3}s",
        start.elapsed().as_secs_f64()
    );
}

#[test]
#[ignore = "release benchmark: 10k durable OsVfs transactions"]
fn benchmark_os_autocommit() {
    let temp = Temp::new();
    let mut b = open(&temp.db(), 4096, 0);
    let (root, index) = schema(&mut b, 4096);
    b.drop_tree(index).unwrap();
    let mut catalog = b.table_cursor(1).unwrap();
    assert!(b.seek_rowid(&mut catalog, 2, SeekOp::Eq).unwrap());
    b.delete(&mut catalog).unwrap();
    b.commit().unwrap();
    let mut payload = Vec::new();
    record::encode(&[Value::blob(&[42; 45]), Value::Null], 4, &mut payload);
    let start = std::time::Instant::now();
    for rowid in 0..10_000 {
        b.begin_write().unwrap();
        let mut c = b.table_cursor(root).unwrap();
        b.table_insert(&mut c, rowid, &payload).unwrap();
        b.commit().unwrap();
    }
    eprintln!(
        "10k OsVfs autocommits: {:.3}s",
        start.elapsed().as_secs_f64()
    );
    drop(b);
    assert_eq!(oracle(&temp.db(), "PRAGMA integrity_check", false), "ok\n");
}
