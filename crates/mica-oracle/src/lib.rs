//! O2 -- SQLite 3.45.1 built from the pinned amalgamation (`scripts/build-oracle.sh`) -- for harnesses
//! only: the reference side of differential tests and the engine that validates the sqllogictest runner
//! (`o2-slt`). The engine crates never link it, so a Mica process carries no O2 symbols (plan §4 A4 ⑨).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;

use mica_types::ValueRef;

#[repr(C)]
struct Sqlite3 {
    _private: [u8; 0],
}

#[repr(C)]
struct Sqlite3Stmt {
    _private: [u8; 0],
}

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
const SQLITE_INTEGER: c_int = 1;
const SQLITE_FLOAT: c_int = 2;
const SQLITE_TEXT: c_int = 3;
const SQLITE_BLOB: c_int = 4;

#[cfg(not(o2_missing))]
unsafe extern "C" {
    fn sqlite3_open_v2(
        name: *const c_char,
        db: *mut *mut Sqlite3,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close_v2(db: *mut Sqlite3) -> c_int;
    fn sqlite3_errmsg(db: *mut Sqlite3) -> *const c_char;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite3,
        sql: *const c_char,
        n: c_int,
        stmt: *mut *mut Sqlite3Stmt,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_finalize(stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_column_count(stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_column_type(stmt: *mut Sqlite3Stmt, i: c_int) -> c_int;
    fn sqlite3_column_int64(stmt: *mut Sqlite3Stmt, i: c_int) -> i64;
    fn sqlite3_column_double(stmt: *mut Sqlite3Stmt, i: c_int) -> f64;
    fn sqlite3_column_text(stmt: *mut Sqlite3Stmt, i: c_int) -> *const u8;
    fn sqlite3_column_blob(stmt: *mut Sqlite3Stmt, i: c_int) -> *const c_void;
    fn sqlite3_column_bytes(stmt: *mut Sqlite3Stmt, i: c_int) -> c_int;
}

/// Stubs for a build without O2: opening fails, so nothing else is reached.
#[cfg(o2_missing)]
mod stub {
    #![allow(clippy::missing_safety_doc)]
    use super::*;
    pub(super) unsafe fn sqlite3_open_v2(
        _: *const c_char,
        _: *mut *mut Sqlite3,
        _: c_int,
        _: *const c_char,
    ) -> c_int {
        1
    }
    pub(super) unsafe fn sqlite3_close_v2(_: *mut Sqlite3) -> c_int {
        0
    }
    pub(super) unsafe fn sqlite3_errmsg(_: *mut Sqlite3) -> *const c_char {
        c"O2 is not built (run scripts/build-oracle.sh)".as_ptr()
    }
    pub(super) unsafe fn sqlite3_prepare_v2(
        _: *mut Sqlite3,
        _: *const c_char,
        _: c_int,
        _: *mut *mut Sqlite3Stmt,
        _: *mut *const c_char,
    ) -> c_int {
        1
    }
    pub(super) unsafe fn sqlite3_step(_: *mut Sqlite3Stmt) -> c_int {
        1
    }
    pub(super) unsafe fn sqlite3_finalize(_: *mut Sqlite3Stmt) -> c_int {
        0
    }
    pub(super) unsafe fn sqlite3_column_count(_: *mut Sqlite3Stmt) -> c_int {
        0
    }
    pub(super) unsafe fn sqlite3_column_type(_: *mut Sqlite3Stmt, _: c_int) -> c_int {
        5
    }
    pub(super) unsafe fn sqlite3_column_int64(_: *mut Sqlite3Stmt, _: c_int) -> i64 {
        0
    }
    pub(super) unsafe fn sqlite3_column_double(_: *mut Sqlite3Stmt, _: c_int) -> f64 {
        0.0
    }
    pub(super) unsafe fn sqlite3_column_text(_: *mut Sqlite3Stmt, _: c_int) -> *const u8 {
        std::ptr::null()
    }
    pub(super) unsafe fn sqlite3_column_blob(_: *mut Sqlite3Stmt, _: c_int) -> *const c_void {
        std::ptr::null()
    }
    pub(super) unsafe fn sqlite3_column_bytes(_: *mut Sqlite3Stmt, _: c_int) -> c_int {
        0
    }
}
#[cfg(o2_missing)]
use stub::*;

/// An O2 error: the primary result code and `sqlite3_errmsg`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct O2Error {
    /// The result code.
    pub code: i32,
    /// The message.
    pub message: String,
}

/// An open O2 database connection.
pub struct O2 {
    db: *mut Sqlite3,
}

/// What one `step` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// A row is available.
    Row,
    /// The statement finished.
    Done,
}

/// A prepared O2 statement, finalized on drop.
pub struct Statement<'c> {
    stmt: *mut Sqlite3Stmt,
    conn: &'c O2,
}

impl O2 {
    /// Opens (creating it if needed) the database `path`; `:memory:` is an in-memory database.
    pub fn open(path: &str) -> Result<O2, O2Error> {
        let name = CString::new(path).map_err(|_| O2Error {
            code: 1,
            message: "NUL in path".into(),
        })?;
        let mut db = ptr::null_mut();
        // SAFETY: `name` is a valid C string and `db` a valid out-pointer.
        let rc = unsafe {
            sqlite3_open_v2(
                name.as_ptr(),
                &mut db,
                SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
                ptr::null(),
            )
        };
        let conn = O2 { db };
        if rc != SQLITE_OK {
            return Err(conn.error(rc));
        }
        Ok(conn)
    }

    /// An in-memory database.
    pub fn open_in_memory() -> Result<O2, O2Error> {
        O2::open(":memory:")
    }

    fn error(&self, code: c_int) -> O2Error {
        // SAFETY: `sqlite3_errmsg` accepts the handle (or NULL) and returns a valid C string.
        let message = unsafe { CStr::from_ptr(sqlite3_errmsg(self.db)) }
            .to_string_lossy()
            .into_owned();
        O2Error {
            code: code & 0xff,
            message,
        }
    }

    /// Prepares the first statement of `sql`: `None` when only whitespace, comments and `;` remain;
    /// otherwise the statement and the bytes of `sql` it used (with its `;`).
    pub fn prepare(&self, sql: &str) -> Result<Option<(Statement<'_>, usize)>, O2Error> {
        let mut offset = 0;
        while offset < sql.len() {
            let rest = &sql[offset..];
            let len = c_int::try_from(rest.len()).map_err(|_| O2Error {
                code: 18,
                message: "string or blob too big".into(),
            })?;
            let (mut stmt, mut tail) = (ptr::null_mut(), ptr::null());
            // SAFETY: `rest` is valid for `len` bytes; the out-pointers are valid.
            let rc = unsafe {
                sqlite3_prepare_v2(self.db, rest.as_ptr().cast(), len, &mut stmt, &mut tail)
            };
            let used = if tail.is_null() {
                rest.len()
            } else {
                (tail as usize) - (rest.as_ptr() as usize)
            };
            if rc != SQLITE_OK {
                // SAFETY: finalizing NULL or a statement that prepare returned is allowed.
                unsafe { sqlite3_finalize(stmt) };
                return Err(self.error(rc));
            }
            if !stmt.is_null() {
                return Ok(Some((Statement { stmt, conn: self }, offset + used)));
            }
            if used == 0 {
                break;
            }
            offset += used;
        }
        Ok(None)
    }
}

impl Drop for O2 {
    fn drop(&mut self) {
        // SAFETY: the handle came from `sqlite3_open_v2`; every statement borrows `self`, so none is alive.
        unsafe { sqlite3_close_v2(self.db) };
    }
}

impl Statement<'_> {
    /// Runs the statement to its next row.
    pub fn step(&mut self) -> Result<Step, O2Error> {
        // SAFETY: `stmt` is a live prepared statement.
        match unsafe { sqlite3_step(self.stmt) } {
            SQLITE_ROW => Ok(Step::Row),
            SQLITE_DONE => Ok(Step::Done),
            rc => Err(self.conn.error(rc)),
        }
    }

    /// Number of result columns.
    pub fn column_count(&self) -> usize {
        // SAFETY: `stmt` is a live prepared statement.
        usize::try_from(unsafe { sqlite3_column_count(self.stmt) }).unwrap_or(0)
    }

    /// The value of column `i` of the current row, as stored (no conversion).
    pub fn column(&self, i: usize) -> ValueRef<'_> {
        let Ok(i) = c_int::try_from(i) else {
            return ValueRef::Null;
        };
        // SAFETY: `stmt` is a live statement on a row; the text/blob pointers stay valid until the next
        // step or finalize, which need `&mut self` or drop -- the returned borrow of `self` prevents both.
        unsafe {
            match sqlite3_column_type(self.stmt, i) {
                SQLITE_INTEGER => ValueRef::Integer(sqlite3_column_int64(self.stmt, i)),
                SQLITE_FLOAT => ValueRef::Real(sqlite3_column_double(self.stmt, i)),
                SQLITE_TEXT => {
                    let p = sqlite3_column_text(self.stmt, i);
                    let n = usize::try_from(sqlite3_column_bytes(self.stmt, i)).unwrap_or(0);
                    ValueRef::Text(if p.is_null() {
                        &[]
                    } else {
                        std::slice::from_raw_parts(p, n)
                    })
                }
                SQLITE_BLOB => {
                    let p = sqlite3_column_blob(self.stmt, i).cast::<u8>();
                    let n = usize::try_from(sqlite3_column_bytes(self.stmt, i)).unwrap_or(0);
                    ValueRef::Blob(if p.is_null() {
                        &[]
                    } else {
                        std::slice::from_raw_parts(p, n)
                    })
                }
                _ => ValueRef::Null,
            }
        }
    }
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        // SAFETY: `stmt` came from `sqlite3_prepare_v2` and is finalized once.
        unsafe { sqlite3_finalize(self.stmt) };
    }
}

#[cfg(all(test, not(o2_missing)))]
mod tests {
    use super::*;

    #[test]
    fn typed_values_and_errors() {
        let db = O2::open_in_memory().unwrap();
        let (mut st, used) = db
            .prepare("  ; SELECT 1, 2.5, 'x', x'00ff', NULL; SELECT 2")
            .unwrap()
            .unwrap();
        assert_eq!(used, "  ; SELECT 1, 2.5, 'x', x'00ff', NULL;".len());
        assert_eq!(st.step().unwrap(), Step::Row);
        assert_eq!(st.column_count(), 5);
        assert_eq!(st.column(0), ValueRef::Integer(1));
        assert_eq!(st.column(1), ValueRef::Real(2.5));
        assert_eq!(st.column(2), ValueRef::Text(b"x"));
        assert_eq!(st.column(3), ValueRef::Blob(&[0, 255]));
        assert_eq!(st.column(4), ValueRef::Null);
        assert_eq!(st.step().unwrap(), Step::Done);
        drop(st);
        assert!(db.prepare(" -- only a comment\n ;; ").unwrap().is_none());
        let e = db.prepare("SELEC 1").err().unwrap();
        assert_eq!(
            (e.code, e.message.as_str()),
            (1, "near \"SELEC\": syntax error")
        );
        let (mut st, _) = db
            .prepare("SELECT abs(-9223372036854775808)")
            .unwrap()
            .unwrap();
        let e = st.step().unwrap_err();
        assert_eq!((e.code, e.message.as_str()), (1, "integer overflow"));
    }
}
