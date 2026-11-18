//! Every checkpoint reads a fresh page image and asks the pinned SQLite 3.45.1
//! shell about that same image. No engine/oracle dependencies enter storage.
use mica_storage::btree::{Btree, Diagnostics, KeyField, KeySpec, Meta, SeekOp, TreeKind};
use mica_storage::model::ModelBtree;
use mica_storage::paged_btree::PagedBtree;
use mica_storage::record;
use mica_storage::txn_pager::TxnPager;
use mica_storage::vfs::MemoryVfs;
use mica_types::{Collation, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

type Db = PagedBtree<TxnPager<MemoryVfs>>;
type Row = (Vec<u8>, String);
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = job().join("target/tmp/page-validation").join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.join("db"))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}
fn job() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn oracle(path: &Path, sql: &str) -> String {
    let mut child = Command::new(job().join(".oracles/build/sqlite3"))
        .env("TMPDIR", path.parent().unwrap())
        .arg("-batch")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(sql.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "O2: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
fn open(vfs: &MemoryVfs, ps: usize, reserved: usize) -> Db {
    PagedBtree::new(TxnPager::open(vfs.clone(), "db", true, ps, reserved, 2).unwrap())
}
fn spec() -> KeySpec {
    KeySpec {
        fields: vec![KeyField {
            collation: Collation::Binary,
            descending: false,
        }],
    }
}
fn encode(values: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    record::encode(values, 4, &mut bytes);
    bytes
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
fn scan<B: Btree>(b: &mut B, root: u32, kind: TreeKind) -> Vec<(i64, Vec<u8>)> {
    let mut c = match kind {
        TreeKind::Table => b.table_cursor(root),
        TreeKind::Index => b.index_cursor(root, &spec()),
    }
    .unwrap();
    let mut rows = Vec::new();
    let mut valid = b.first(&mut c).unwrap();
    while valid {
        let rowid = b.rowid(&mut c).unwrap();
        let mut bytes = Vec::new();
        if kind == TreeKind::Table {
            b.payload(&mut c, &mut bytes).unwrap();
        } else {
            let mut key = Vec::new();
            b.index_key(&mut c, &mut key).unwrap();
            bytes = encode(&key);
        }
        rows.push((rowid, bytes));
        valid = b.next(&mut c).unwrap();
    }
    rows
}

struct Entry {
    rowid: i64,
    name: String,
    table: String,
    root: u32,
    model_root: u32,
    kind: TreeKind,
}
struct History {
    temp: Temp,
    vfs: MemoryVfs,
    db: Db,
    model: ModelBtree,
    entries: Vec<Entry>,
    rows: BTreeMap<i64, Row>,
    ps: usize,
    reserved: usize,
}
impl History {
    fn new(ps: usize, reserved: usize) -> Self {
        let vfs = MemoryVfs::new();
        let mut db = open(&vfs, ps, reserved);
        db.begin_write().unwrap();
        db.set_meta(Meta::SchemaFormat, 4).unwrap();
        db.set_meta(Meta::TextEncoding, 1).unwrap();
        let mut model = ModelBtree::new();
        model.begin_write().unwrap();
        Self {
            temp: Temp::new(),
            vfs,
            db,
            model,
            entries: Vec::new(),
            rows: BTreeMap::new(),
            ps,
            reserved,
        }
    }

    // Storage reconstruction of engine ddl.rs: root allocation, record encoding,
    // max(schema rowid)+1 and dropping objects in schema rowid order.
    fn ddl(&mut self, sql: &str) {
        let sql = sql.trim().trim_end_matches(';');
        let words = sql.split_whitespace().collect::<Vec<_>>();
        if words[0] == "DROP" {
            let table = words[2];
            let mut keep = Vec::new();
            for entry in self.entries.drain(..) {
                if entry.table == table {
                    self.db.drop_tree(entry.root).unwrap();
                    self.model.drop_tree(entry.model_root).unwrap();
                    let mut c = self.db.table_cursor(1).unwrap();
                    assert!(self.db.seek_rowid(&mut c, entry.rowid, SeekOp::Eq).unwrap());
                    self.db.delete(&mut c).unwrap();
                    let mut c = self.model.table_cursor(1).unwrap();
                    assert!(
                        self.model
                            .seek_rowid(&mut c, entry.rowid, SeekOp::Eq)
                            .unwrap()
                    );
                    self.model.delete(&mut c).unwrap();
                } else {
                    keep.push(entry);
                }
            }
            self.entries = keep;
        } else {
            let table = words[1] == "TABLE";
            let kind = if table {
                TreeKind::Table
            } else {
                TreeKind::Index
            };
            let name_at = if words[1] == "UNIQUE" { 3 } else { 2 };
            let name = words[name_at].split('(').next().unwrap();
            let owner = if table { name } else { words[name_at + 2] };
            let root = self.db.create_tree(kind).unwrap();
            let model_root = self.model.create_tree(kind).unwrap();
            let rowid = self.db.max_rowid(1).unwrap().unwrap_or(0) + 1;
            let payload = encode(&[
                Value::text(if table { "table" } else { "index" }),
                Value::text(name),
                Value::text(owner),
                Value::Integer(i64::from(root)),
                Value::text(sql),
            ]);
            let mut c = self.db.table_cursor(1).unwrap();
            self.db.table_insert(&mut c, rowid, &payload).unwrap();
            let mut c = self.model.table_cursor(1).unwrap();
            self.model.table_insert(&mut c, rowid, &payload).unwrap();
            self.entries.push(Entry {
                rowid,
                name: name.into(),
                table: owner.into(),
                root,
                model_root,
                kind,
            });
        }
        let cookie = self.db.meta(Meta::SchemaCookie).unwrap();
        self.db
            .set_meta(Meta::SchemaCookie, cookie.wrapping_add(1))
            .unwrap();
    }

    fn roots(&self, model: bool) -> (u32, u32) {
        let root = |name| {
            let e = self.entries.iter().find(|e| e.name == name).unwrap();
            if model { e.model_root } else { e.root }
        };
        (root("t"), root("i"))
    }

    fn row(&mut self, id: i64, new: Option<Row>) {
        let roots = self.roots(false);
        let model_roots = self.roots(true);
        let old = self.rows.remove(&id);
        change_row(&mut self.db, roots, id, old.as_ref(), new.as_ref());
        change_row(&mut self.model, model_roots, id, old.as_ref(), new.as_ref());
        if let Some(new) = new {
            self.rows.insert(id, new);
        }
    }

    fn check(&mut self, label: &str) {
        self.db.commit().unwrap();
        let image = self.vfs.file_bytes("db").unwrap();
        std::fs::write(&self.temp.0, &image).unwrap();
        let mut sql = "PRAGMA cell_size_check=ON; PRAGMA integrity_check;".to_owned();
        let mut expected = "ok\n".to_owned();
        if self.entries.iter().any(|e| e.name == "i") {
            sql.push_str("SELECT rowid,hex(a),hex(b) FROM t ORDER BY rowid; SELECT rowid FROM t INDEXED BY i ORDER BY b,rowid;");
            for (id, (a, b)) in &self.rows {
                expected.push_str(&format!("{id}|{}|{}\n", hex(a), hex(b.as_bytes())));
            }
            let mut indexed = self.rows.iter().collect::<Vec<_>>();
            indexed.sort_by(|a, b| a.1.1.cmp(&b.1.1).then(a.0.cmp(b.0)));
            for (id, _) in indexed {
                expected.push_str(&format!("{id}\n"));
            }
        }
        assert_eq!(oracle(&self.temp.0, &sql), expected, "{label}");
        // Drop the entire validation memo; every B-tree/overflow page is walked
        // both through cursor Page::parse and the diagnostics reader.
        self.vfs = MemoryVfs::new();
        self.vfs.set_file_bytes("db", image);
        self.db = open(&self.vfs, self.ps, self.reserved);
        self.db.begin_write().unwrap();
        assert_eq!(
            scan(&mut self.db, 1, TreeKind::Table),
            scan(&mut self.model, 1, TreeKind::Table),
            "schema {label}"
        );
        let mut roots = vec![1];
        for e in &self.entries {
            assert_eq!(
                scan(&mut self.db, e.root, e.kind),
                scan(&mut self.model, e.model_root, e.kind),
                "{} {label}",
                e.name
            );
            roots.push(e.root);
        }
        let errors = self.db.integrity_check(&roots, 10).unwrap();
        assert!(errors.is_empty(), "{label}: {errors:?}");
        for root in roots {
            self.db.page_stats(root).unwrap();
        }
    }

    fn from_sqlite(path: &Path, ps: usize, rows: &BTreeMap<i64, Row>) -> Self {
        let vfs = MemoryVfs::new();
        vfs.set_file_bytes("db", std::fs::read(path).unwrap());
        let mut db = open(&vfs, ps, 0);
        db.begin_write().unwrap();
        let mut model = ModelBtree::new();
        model.begin_write().unwrap();
        let catalog = oracle(
            path,
            "SELECT rowid,type,name,tbl_name,rootpage,hex(sql) FROM sqlite_schema ORDER BY rowid;",
        );
        let mut entries = Vec::new();
        for line in catalog.lines() {
            let f = line.split('|').collect::<Vec<_>>();
            let rowid = f[0].parse().unwrap();
            let kind = if f[1] == "table" {
                TreeKind::Table
            } else {
                TreeKind::Index
            };
            let root: u32 = f[4].parse().unwrap();
            let model_root = model.create_tree(kind).unwrap();
            let sql = String::from_utf8(unhex(f[5])).unwrap();
            let payload = encode(&[
                Value::text(f[1]),
                Value::text(f[2]),
                Value::text(f[3]),
                Value::Integer(i64::from(root)),
                Value::text(&sql),
            ]);
            let mut c = model.table_cursor(1).unwrap();
            model.table_insert(&mut c, rowid, &payload).unwrap();
            entries.push(Entry {
                rowid,
                name: f[2].into(),
                table: f[3].into(),
                root,
                model_root,
                kind,
            });
        }
        let mut h = Self {
            temp: Temp::new(),
            vfs,
            db,
            model,
            entries,
            rows: rows.clone(),
            ps,
            reserved: 0,
        };
        let roots = h.roots(true);
        for (id, row) in rows {
            change_row(&mut h.model, roots, *id, None, Some(row));
        }
        h
    }

    fn has_freeblocks_and_fragments(&mut self) -> (bool, bool) {
        let image = self.vfs.file_bytes("db").unwrap();
        let mut blocks = false;
        let mut fragments = false;
        for root in std::iter::once(1).chain(self.entries.iter().map(|e| e.root)) {
            for p in self.db.page_stats(root).unwrap() {
                if p.kind == mica_storage::btree::PageKind::Overflow {
                    continue;
                }
                let h = (p.pgno as usize - 1) * self.ps + if p.pgno == 1 { 100 } else { 0 };
                blocks |= image[h + 1] != 0 || image[h + 2] != 0;
                fragments |= image[h + 7] != 0;
            }
        }
        (blocks, fragments)
    }
}

fn change_row<B: Btree>(
    b: &mut B,
    roots: (u32, u32),
    id: i64,
    old: Option<&Row>,
    new: Option<&Row>,
) {
    let mut t = b.table_cursor(roots.0).unwrap();
    let mut i = b.index_cursor(roots.1, &spec()).unwrap();
    if let Some((_, key)) = old {
        assert!(
            b.seek_index(&mut i, &[Value::text(key)], SeekOp::Eq)
                .unwrap()
        );
        b.delete(&mut i).unwrap();
        if new.is_none() {
            assert!(b.seek_rowid(&mut t, id, SeekOp::Eq).unwrap());
            b.delete(&mut t).unwrap();
        }
    }
    if let Some((a, key)) = new {
        b.table_insert(&mut t, id, &encode(&[Value::blob(a), Value::text(key)]))
            .unwrap();
        b.index_insert(&mut i, &[Value::text(key)], id).unwrap();
    }
}
fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}
fn random_row(rng: &mut u64, id: i64, usable: usize) -> Row {
    let ix = (usable - 12) * 64 / 255 - 23;
    let sizes = [
        0,
        1,
        2,
        3,
        4,
        7,
        23,
        47,
        79,
        127,
        ix - 1,
        ix,
        ix + 1,
        usable - 36,
        usable - 35,
        usable - 34,
        usable + 1,
    ];
    let a = vec![random(rng) as u8; sizes[random(rng) as usize % sizes.len()]];
    let key = format!(
        "{id:+05}:{}",
        "x".repeat(sizes[random(rng) as usize % sizes.len()])
    );
    (a, key)
}

const TABLE_COLUMNS: &str = "(pk INTEGER PRIMARY KEY, col0 INTEGER, col1 FLOAT, col2 TEXT, col3 INTEGER, col4 FLOAT, col5 TEXT)";

#[test]
fn ten_statement_schema_regression() {
    let mut h = History::new(4096, 0);
    let table = |name| format!("CREATE TABLE {name}{TABLE_COLUMNS}");
    for sql in [
        table("tab2"),
        table("tab0"),
        "CREATE UNIQUE INDEX idx_tab2_4 ON tab2 (col4 DESC)".into(),
        table("tab3"),
        "DROP TABLE tab2".into(),
        table("tab2"),
        "CREATE INDEX idx_tab2_0 ON tab2 (col3 DESC,col0)".into(),
        "DROP TABLE tab2".into(),
        table("tab2"),
        "CREATE UNIQUE INDEX idx_tab2_0 ON tab2 (col4)".into(),
    ] {
        h.ddl(&sql);
        h.check(&sql);
    }
}

#[test]
fn corpus_delete_schema_regression() {
    // Replay the DDL through the first failure in the reported 10-row corpus.
    // Its data/index rows fit their roots; the schema history alone reproduces
    // the five-byte trailing fragment, without an SQL engine test dependency.
    let corpus = std::fs::read_to_string(
        job().join(".oracles/sqllogictest/test/index/delete/10/slt_good_1.test"),
    )
    .unwrap();
    let mut h = History::new(4096, 0);
    for (line, sql) in corpus.lines().take(17054).enumerate() {
        if sql.starts_with("CREATE ") || sql.starts_with("DROP ") {
            h.ddl(sql);
            h.check(&format!("corpus line {}: {sql}", line + 1));
        }
    }
}

fn mica_history(seed: u64, ps: usize, reserved: usize, steps: usize) {
    let mut h = History::new(ps, reserved);
    h.ddl("CREATE TABLE t(a,b)");
    h.check("create t");
    h.ddl("CREATE INDEX i ON t (b)");
    h.check("create i");
    let mut rng = seed;
    for step in 0..steps {
        let label = format!("seed={seed} geometry={ps}/{reserved} step={step}");
        if step % 7 == 0 {
            let name = format!("tab{}", random(&mut rng) % 6);
            let sql = if h.entries.iter().any(|e| e.name == name) {
                format!("DROP TABLE {name}")
            } else {
                format!("CREATE TABLE {name}{TABLE_COLUMNS}")
            };
            h.ddl(&sql);
            h.check(&label);
            if sql.starts_with("CREATE") {
                h.ddl(&format!(
                    "CREATE INDEX idx_{name} ON {name} (col3 DESC,col0)"
                ));
                h.check(&label);
            }
        } else {
            let id = (random(&mut rng) % 64) as i64 - 32;
            let new = if random(&mut rng).is_multiple_of(4) {
                None
            } else {
                Some(random_row(&mut rng, id, ps - reserved))
            };
            h.row(id, new);
            h.check(&label);
        }
    }
}

#[test]
fn randomized_mica_pages_match_model_and_sqlite_after_every_operation() {
    for seed in [0, 0x51_7e] {
        for (ps, reserved) in [(512, 0), (512, 32), (4096, 0), (65536, 0)] {
            mica_history(seed, ps, reserved, 160);
        }
    }
}

fn sqlite_history(seed: u64, ps: usize, steps: usize) {
    let source = Temp::new();
    oracle(
        &source.0,
        &format!("PRAGMA page_size={ps}; CREATE TABLE t(a,b); CREATE INDEX i ON t(b);"),
    );
    let mut rows = BTreeMap::new();
    let mut tables = BTreeSet::new();
    let mut rng = seed;
    let mut h = History::from_sqlite(&source.0, ps, &rows);
    h.check("O2 empty roots (including 65536 sentinel)");
    let (mut saw_blocks, mut saw_fragments) = (false, false);
    for step in 0..steps {
        let label = format!("O2 seed={seed} page_size={ps} step={step}");
        let mut statements = Vec::new();
        if step % 7 == 0 {
            let name = format!("tab{}", random(&mut rng) % 6);
            if tables.remove(&name) {
                statements.push(format!("DROP TABLE {name};"));
            } else {
                tables.insert(name.clone());
                statements.push(format!("CREATE TABLE {name}{TABLE_COLUMNS};"));
                statements.push(format!(
                    "CREATE INDEX idx_{name} ON {name} (col3 DESC,col0);"
                ));
            }
        } else {
            let id = (random(&mut rng) % 64) as i64 - 32;
            if random(&mut rng).is_multiple_of(4) {
                rows.remove(&id);
                statements.push(format!("DELETE FROM t WHERE rowid={id};"));
            } else {
                let row = random_row(&mut rng, id, ps);
                let sql = if rows.contains_key(&id) {
                    format!(
                        "UPDATE t SET a=x'{}',b='{}' WHERE rowid={id};",
                        hex(&row.0),
                        row.1
                    )
                } else {
                    format!(
                        "INSERT INTO t(rowid,a,b) VALUES({id},x'{}','{}');",
                        hex(&row.0),
                        row.1
                    )
                };
                rows.insert(id, row);
                statements.push(sql);
            }
        }
        for sql in statements {
            oracle(&source.0, &sql);
            h = History::from_sqlite(&source.0, ps, &rows);
            h.check(&label);
            let (blocks, fragments) = h.has_freeblocks_and_fragments();
            saw_blocks |= blocks;
            saw_fragments |= fragments;
        }
    }
    assert!(
        saw_blocks && saw_fragments,
        "O2 history must exercise its own freeblocks and fragments: {seed}/{ps}"
    );
    // Continue editing the exact O2 page images, including its schema and index
    // interiors, then give every resulting image back to O2.
    for step in 0..steps / 2 {
        let id = (random(&mut rng) % 64) as i64 - 32;
        let new = if step % 3 == 0 {
            None
        } else {
            Some(random_row(&mut rng, id, ps))
        };
        h.row(id, new);
        h.check(&format!(
            "Mica after O2 seed={seed} page_size={ps} step={step}"
        ));
    }
    for name in tables {
        h.ddl(&format!("DROP TABLE {name}"));
        h.check("Mica drops O2 tree and schema rows");
        h.ddl(&format!("CREATE TABLE {name}{TABLE_COLUMNS}"));
        h.check("Mica reuses O2 freed pages");
    }
}

#[test]
fn randomized_sqlite_pages_are_read_and_modified_by_mica() {
    for seed in [7, 0xc0_a1] {
        for ps in [512, 4096, 65536] {
            sqlite_history(seed, ps, 160);
        }
    }
}

#[test]
#[ignore = "larger deterministic differential sweep; run in release mode"]
fn randomized_page_validation_release_sweep() {
    for seed in 0..8 {
        for (ps, reserved) in [(512, 32), (4096, 0), (65536, 0)] {
            mica_history(seed, ps, reserved, 800);
            sqlite_history(seed, ps, 400);
        }
    }
}
