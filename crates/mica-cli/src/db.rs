//! Connection ownership and the public engine boundary (approved plan §6.1).
use crate::{
    render,
    state::{Output, Settings, ShellState, diagnostic},
    vfs::HostVfs,
};
use mica_engine::{Connection, Error, OpenOptions, ResultCode, Step, Value};
use mica_storage::vfs::Vfs;
use mica_vfs_os::{OsMemoryVfs, OsVfs};
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::PathBuf,
};

pub(crate) fn path(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        PathBuf::from(OsString::from_vec(bytes.to_vec()))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(OsString::from(String::from_utf8_lossy(bytes).into_owned()))
    }
}
pub(crate) struct OpenSpec {
    pub(crate) name: Vec<u8>,
}
pub(crate) enum Db {
    Memory(Connection<HostVfs>),
    File(Connection<HostVfs>),
}
/// Keep generic engine calls in one implementation, matching only at the VFS boundary.
macro_rules! with_db {
    ($db:expr, $connection:ident, $body:expr) => {
        match $db {
            $crate::db::Db::Memory($connection) => $body,
            $crate::db::Db::File($connection) => $body,
        }
    };
}

pub(crate) use with_db;

#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) error: Error,
    pub(crate) prepare: bool,
    pub(crate) tail: String,
}
impl Failure {
    fn new(error: Error, prepare: bool, sql: &str) -> Self {
        Self {
            error,
            prepare,
            tail: sql.into(),
        }
    }
}
impl Db {
    pub(crate) fn execute(
        &self,
        sql: &str,
        settings: &mut Settings,
        out: &mut Output,
    ) -> io::Result<Option<Failure>> {
        with_db!(self, c, execute(c, sql, settings, out))
    }
    pub(crate) fn query(&self, sql: &str, bindings: &[Value]) -> Result<Vec<Vec<Value>>, Failure> {
        with_db!(self, c, query(c, sql, bindings))
    }
    pub(crate) fn is_autocommit(&self) -> bool {
        with_db!(self, c, c.is_autocommit())
    }
    pub(crate) fn changes(&self) -> (i64, i64) {
        with_db!(self, c, (c.changes(), c.total_changes()))
    }
    pub(crate) fn close(self) -> mica_engine::Result<()> {
        with_db!(self, c, c.close())
    }
}
// Every case variant of the three named-parameter prefixes; no SQL rewriting.
const SPECIAL_PARAMETERS: &[(&str, bool)] = &[
    (":inf", true),
    (":Inf", true),
    (":iNf", true),
    (":INf", true),
    (":inF", true),
    (":InF", true),
    (":iNF", true),
    (":INF", true),
    (":nan", false),
    (":Nan", false),
    (":nAn", false),
    (":NAn", false),
    (":naN", false),
    (":NaN", false),
    (":nAN", false),
    (":NAN", false),
    ("@inf", true),
    ("@Inf", true),
    ("@iNf", true),
    ("@INf", true),
    ("@inF", true),
    ("@InF", true),
    ("@iNF", true),
    ("@INF", true),
    ("@nan", false),
    ("@Nan", false),
    ("@nAn", false),
    ("@NAn", false),
    ("@naN", false),
    ("@NaN", false),
    ("@nAN", false),
    ("@NAN", false),
    ("$inf", true),
    ("$Inf", true),
    ("$iNf", true),
    ("$INf", true),
    ("$inF", true),
    ("$InF", true),
    ("$iNF", true),
    ("$INF", true),
    ("$nan", false),
    ("$Nan", false),
    ("$nAn", false),
    ("$NAn", false),
    ("$naN", false),
    ("$NaN", false),
    ("$nAN", false),
    ("$NAN", false),
];
fn execute<V: Vfs>(
    db: &Connection<V>,
    mut sql: &str,
    settings: &mut Settings,
    out: &mut Output,
) -> io::Result<Option<Failure>> {
    loop {
        let prepared = match db.prepare(sql) {
            Ok(p) => p,
            Err(e) => return Ok(Some(Failure::new(e, true, sql))),
        };
        let Some((mut statement, used)) = prepared else {
            return Ok(None);
        };
        // bind_prepared_stmt, shell.c:20349-20390. Without sqlite_parameters,
        // LIKE _INF/_NAN supplies special values; other parameters stay NULL.
        if statement.parameter_count() > 0 {
            for &(name, infinity) in SPECIAL_PARAMETERS {
                if let Some(index) = statement.parameter_index(name)
                    && let Err(e) = statement.bind(
                        index,
                        if infinity {
                            Value::Real(f64::INFINITY)
                        } else {
                            Value::Null
                        },
                    )
                {
                    return Ok(Some(Failure::new(e, false, sql)));
                }
            }
        }
        if let Some(e) = render::statement(&mut statement, settings, out)? {
            return Ok(Some(Failure::new(e, false, sql)));
        }
        let Some(rest) = sql.get(used..).filter(|r| r.len() < sql.len()) else {
            return Ok(None);
        };
        sql = rest;
    }
}
/// Typed metadata; no conversion of Text/Blob bytes through a Rust String.
fn query<V: Vfs>(
    db: &Connection<V>,
    sql: &str,
    bindings: &[Value],
) -> Result<Vec<Vec<Value>>, Failure> {
    let prepared = db.prepare(sql).map_err(|e| Failure::new(e, true, sql))?;
    let Some((mut stmt, _)) = prepared else {
        return Ok(Vec::new());
    };
    for (i, v) in bindings.iter().enumerate() {
        stmt.bind(i + 1, v.clone())
            .map_err(|e| Failure::new(e, false, sql))?;
    }
    let mut rows = Vec::new();
    while stmt.step().map_err(|e| Failure::new(e, false, sql))? == Step::Row {
        let mut row = Vec::new();
        for i in 0..stmt.column_count() {
            row.push(
                stmt.column(i)
                    .map_err(|e| Failure::new(e, false, sql))?
                    .to_owned(),
            );
        }
        rows.push(row);
    }
    Ok(rows)
}
/// deduceDatabaseType (shell.c:21985-22018), with defaultZip always false.
fn special_file(name: &[u8]) -> Option<&'static str> {
    let mut f = File::open(path(name)).ok()?;
    let mut header = [0; 16];
    if f.read_exact(&mut header).is_ok() && &header == b"SQLite format 3\0" {
        return None;
    }
    let _ = f.seek(SeekFrom::End(-25));
    let mut tail = [0; 25];
    if f.read_exact(&mut tail).is_ok() && tail.starts_with(b"Start-Of-SQLite3-") {
        return Some("appended databases are not supported by mica");
    }
    let _ = f.seek(SeekFrom::End(-22));
    let mut zip = [0; 22];
    if f.read_exact(&mut zip).is_ok() && zip.starts_with(b"PK\x05\x06") {
        return Some("ZIP archives are not supported by mica");
    }
    None
}
impl OpenSpec {
    fn connect(&self) -> mica_engine::Result<Db> {
        let name = &self.name;
        if !name.is_empty()
            && let Some(message) = special_file(name)
        {
            return Err(Error::new(ResultCode::CantOpen, message));
        }
        if name.starts_with(b"file:") {
            return Err(Error::new(
                ResultCode::CantOpen,
                "URI filenames are not supported by mica",
            ));
        }
        let name = std::str::from_utf8(name)
            .map_err(|_| Error::new(ResultCode::CantOpen, "unable to open database file"))?;
        if name == ":memory:" {
            Connection::open_in_memory_with(HostVfs::Memory(OsMemoryVfs::new())).map(Db::Memory)
        } else if name.is_empty() {
            Connection::open(
                HostVfs::Memory(OsMemoryVfs::new()),
                "main.db",
                OpenOptions::default(),
            )
            .map(Db::Memory)
        } else {
            Connection::open(HostVfs::File(OsVfs), name, OpenOptions::default())
                .map(Db::File)
                .map_err(|e| {
                    if e.code == ResultCode::CantOpen {
                        Error::new(e.code, "unable to open database file")
                    } else {
                        e
                    }
                })
        }
    }
}
impl ShellState {
    /// open_db, shell.c:22140-22192. Keep the original display name on fallback.
    pub(crate) fn open_db(&mut self, keepalive: bool) -> io::Result<bool> {
        if self.db.is_some() {
            return Ok(true);
        }
        match self.open.connect() {
            Ok(db) => {
                self.db = Some(db);
                Ok(true)
            }
            Err(e) => {
                // X11 preserves the original CLI's lossy filename diagnostic only.
                let name = String::from_utf8_lossy(&self.open.name);
                diagnostic(&[
                    b"Error: unable to open database \"",
                    name.as_bytes(),
                    b"\": ",
                    e.message.as_bytes(),
                    b"\n",
                ])?;
                if !keepalive {
                    self.exit = Some(1);
                    return Ok(false);
                }
                match Connection::open_in_memory_with(HostVfs::Memory(OsMemoryVfs::new())) {
                    Ok(db) => {
                        self.db = Some(Db::Memory(db));
                        diagnostic(&[
                            b"Notice: using substitute in-memory database instead of \"",
                            name.as_bytes(),
                            b"\"\n",
                        ])?;
                        Ok(true)
                    }
                    Err(_) => {
                        diagnostic(&[b"Also: unable to open substitute in-memory database.\n"])?;
                        self.exit = Some(1);
                        Ok(false)
                    }
                }
            }
        }
    }
    pub(crate) fn close_db(&mut self) -> io::Result<()> {
        if let Some(db) = self.db.take() {
            db.close().map_err(io::Error::other)?;
        }
        Ok(())
    }
}
