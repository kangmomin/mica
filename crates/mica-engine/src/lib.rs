//! SQL engine of Mica and its public API.
//!
//! The API mirrors the parts of the SQLite C API that the harnesses, the CLI and the WASM
//! playground need: [`Connection::prepare`] compiles one statement at a time (returning the
//! unconsumed tail like `sqlite3_prepare_v2`), [`Statement::step`] produces rows, and
//! [`Connection::is_autocommit`] reports the transaction state (`sqlite3_get_autocommit`).
//!
//! Statements bind before execution and keep their own result and parameter state.
#![forbid(unsafe_code)]

use mica_sql::ast::{Conflict, QualifiedName, Stmt};
use mica_storage::paged_btree::PagedBtree;
use std::cell::{Cell, RefCell};
use std::{collections::VecDeque, rc::Rc};

mod access;
mod bind;
mod catalog;
mod ddl;
mod dml;
mod eval;
mod expr;
mod pager;
mod pragma;
mod query;
mod statement;
mod trigger;
mod upsert;

use bind::Parameters;
use catalog::Catalog;
use pager::{EnginePager, SharedPager};

use mica_storage::vfs::{MemoryVfs, Vfs};
pub use mica_types::{Error, Result, ResultCode, Value, ValueRef};

/// Result of [`Statement::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// A result row is available through [`Statement::column`].
    Row,
    /// The statement ran to completion.
    Done,
}

/// How to open a database file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenOptions {
    /// Create the database if the file does not exist.
    pub create: bool,
    /// Page size used when a new database is created (power of two, 512..=65536).
    pub page_size: u32,
    /// Clean-page cache capacity in pages (dirty pages are always kept; see the plan §7).
    pub cache_pages: usize,
}

impl Default for OpenOptions {
    fn default() -> Self {
        OpenOptions {
            create: true,
            page_size: 4096,
            cache_pages: 2000,
        }
    }
}

/// A connection to one database (`main` plus the connection-private `temp` schema).
///
/// Connections are single-threaded. Several [`Statement`]s may be alive at once; they borrow the
/// connection immutably and share its state through interior mutability.
pub struct Connection<V: Vfs = MemoryVfs> {
    state: RefCell<ConnectionState<V>>,
}

struct ConnectionState<V: Vfs> {
    db: PagedBtree<SharedPager<V>>,
    pager: Rc<RefCell<EnginePager<V>>>,
    catalog: Catalog,
    schema_loaded: bool,
    temp_db: PagedBtree<SharedPager<MemoryVfs>>,
    temp_pager: Rc<RefCell<EnginePager<MemoryVfs>>>,
    temp_catalog: Catalog,
    temp_cache_pages: usize,
    temp_opened: bool,
    next_page_size: u32,
    statement_savepoints: [Option<mica_storage::pager::SavepointId>; 2],
    explicit_transaction: bool,
    memory: bool,
    changes: i64,
    total_changes: i64,
    last_insert_rowid: i64,
    recursive_triggers: bool,
    // U5a gates only; these markers do not change ordinary DML or PRAGMA output.
    upsert_ignore_checks: bool,
    upsert_count_changes: bool,
    upsert_journal_off: bool,
    active_readers: usize,
    failure_conflict: Conflict,
    autoincrement: Vec<dml::AutoIncrement>,
    statement_multi_write: bool,
    statement_may_abort: bool,
}

fn error(message: impl Into<String>) -> Error {
    Error::new(ResultCode::Error, message)
}
fn corrupt() -> Error {
    Error::new(ResultCode::Corrupt, "database disk image is malformed")
}
fn check_schema(name: &QualifiedName) -> Result<()> {
    if let Some(schema) = &name.schema
        && !schema.value.eq_ignore_ascii_case("main")
        && !schema.value.eq_ignore_ascii_case("temp")
    {
        return Err(error(format!("unknown database {}", schema.value)));
    }
    Ok(())
}

impl Connection<MemoryVfs> {
    /// Opens a private in-memory database (`:memory:` semantics).
    pub fn open_in_memory() -> Result<Self> {
        Self::open_in_memory_with(MemoryVfs::new())
    }
}

impl<V: Vfs> Connection<V> {
    /// Opens a private database with `:memory:` semantics using the supplied VFS.
    /// The VFS owns both storage and clock services; use an in-memory namespace.
    pub fn open_in_memory_with(vfs: V) -> Result<Self> {
        let db = Self::open(vfs, "main.db", OpenOptions::default())?;
        db.state.borrow_mut().memory = true;
        Ok(db)
    }
    /// Opens (or creates) the database at `path` on `vfs`.
    pub fn open(vfs: V, path: &str, options: OpenOptions) -> Result<Self> {
        let pager = Rc::new(RefCell::new(EnginePager::new(vfs, path, options)?));
        let db = PagedBtree::new(SharedPager(Rc::clone(&pager)));
        let temp_pager = Rc::new(RefCell::new(EnginePager::new(
            MemoryVfs::new(),
            "temp.db",
            OpenOptions {
                create: true,
                ..options
            },
        )?));
        let temp_db = PagedBtree::new(SharedPager(Rc::clone(&temp_pager)));
        Ok(Self {
            state: RefCell::new(ConnectionState {
                db,
                pager,
                catalog: Catalog::default(),
                schema_loaded: false,
                temp_db,
                temp_pager,
                temp_catalog: Catalog::default(),
                temp_cache_pages: options.cache_pages,
                temp_opened: false,
                next_page_size: 0,
                statement_savepoints: [None; 2],
                explicit_transaction: false,
                memory: false,
                changes: 0,
                total_changes: 0,
                last_insert_rowid: 0,
                recursive_triggers: false,
                upsert_ignore_checks: false,
                upsert_count_changes: false,
                upsert_journal_off: false,
                active_readers: 0,
                failure_conflict: Conflict::Abort,
                autoincrement: Vec::new(),
                statement_multi_write: false,
                statement_may_abort: false,
            }),
        })
    }

    /// Compiles the first SQL statement in `sql`. Returns `None` when `sql` holds only whitespace
    /// and comments; otherwise the statement and the number of bytes of `sql` it consumed.
    pub fn prepare(&self, sql: &str) -> Result<Option<(Statement<'_, V>, usize)>> {
        let Some((ast, used)) = mica_sql::parse_one(sql)? else {
            return Ok(None);
        };
        let sql = sql
            .get(..used)
            .ok_or_else(|| error("invalid statement span"))?
            .to_owned();
        let params = Parameters::parse(&sql)?;
        let bindings = vec![Value::Null; params.count];
        let (fields, reads) = self
            .state
            .borrow_mut()
            .describe(&ast, &sql, &params, &bindings)?;
        if let mica_sql::ast::StmtKind::Pragma(pragma) = &ast.kind {
            self.state.borrow_mut().prepare_upsert_flags(pragma);
        }
        Ok(Some((
            Statement {
                connection: self,
                ast,
                sql,
                params,
                bindings,
                names: fields.into_iter().map(|f| f.name).collect(),
                rows: VecDeque::new(),
                current: None,
                pending_error: None,
                started: false,
                finished: false,
                active_reader: false,
                reads,
            },
            used,
        )))
    }

    /// Whether no explicit transaction is open (`sqlite3_get_autocommit`).
    pub fn is_autocommit(&self) -> bool {
        !self.state.borrow().explicit_transaction
    }

    /// Rows changed by the most recent INSERT/UPDATE/DELETE (`sqlite3_changes64`).
    pub fn changes(&self) -> i64 {
        self.state.borrow().changes
    }

    /// Rows changed since the connection was opened (`sqlite3_total_changes64`).
    pub fn total_changes(&self) -> i64 {
        self.state.borrow().total_changes
    }

    /// Rowid of the most recent successful INSERT (`sqlite3_last_insert_rowid`).
    pub fn last_insert_rowid(&self) -> i64 {
        self.state.borrow().last_insert_rowid
    }

    /// Closes the connection; an open transaction is rolled back and the WAL is checkpointed.
    pub fn close(mut self) -> Result<()> {
        self.state.get_mut().rollback_databases()
    }
}

/// A compiled statement.
pub struct Statement<'c, V: Vfs = MemoryVfs> {
    connection: &'c Connection<V>,
    ast: Stmt,
    sql: String,
    params: Parameters,
    bindings: Vec<Value>,
    names: Vec<String>,
    rows: VecDeque<Vec<Value>>,
    current: Option<Vec<Value>>,
    pending_error: Option<Error>,
    started: bool,
    finished: bool,
    active_reader: bool,
    reads: bool,
}

impl<V: Vfs> Statement<'_, V> {
    /// Number of result columns (0 for statements that return no rows).
    pub fn column_count(&self) -> usize {
        self.names.len()
    }

    /// Name of result column `i` (0-based), as SQLite would report it.
    pub fn column_name(&self, i: usize) -> Option<&str> {
        self.names.get(i).map(String::as_str)
    }

    /// Largest parameter index used by the statement (`sqlite3_bind_parameter_count`).
    pub fn parameter_count(&self) -> usize {
        self.params.count
    }

    /// Index of a named parameter such as `:name`, `@name` or `$name` (1-based).
    pub fn parameter_index(&self, name: &str) -> Option<usize> {
        self.params.names.get(name).copied()
    }

    /// Binds `value` to parameter `index` (1-based). Allowed only while the statement is
    /// unstarted (after `prepare` or [`reset`](Self::reset)); `Range` for an index outside
    /// `1..=parameter_count()`. After any step until a reset -- while the statement is active,
    /// after `Done`, and after a step that returned an error -- `Misuse` and no effect (`Misuse`
    /// takes precedence over `Range`). SQLite documents binding after `sqlite3_step()` without
    /// `sqlite3_reset()` as a misuse (sqlite3.h:4661); after an error its actual result depends
    /// on internal expiry state and is not compared.
    pub fn bind(&mut self, index: usize, value: Value) -> Result<()> {
        if self.started {
            return Err(Error::new(
                ResultCode::Misuse,
                "bind on a started statement",
            ));
        }
        let slot = index
            .checked_sub(1)
            .and_then(|i| self.bindings.get_mut(i))
            .ok_or_else(|| Error::new(ResultCode::Range, "column index out of range"))?;
        *slot = match value {
            Value::Real(r) => Value::real(r),
            other => other,
        };
        Ok(())
    }

    /// Sets every parameter back to NULL, in any state (unlike `bind`). Whether the rest of an
    /// active execution sees the NULLs is unspecified (SQLite may have evaluated the parameters
    /// already, or abort the execution); the next execution does.
    pub fn clear_bindings(&mut self) {
        self.bindings.fill(Value::Null);
    }

    /// Runs the statement until the next row or completion. A step after `Done` or after an error
    /// restarts the statement (implicit reset, as SQLite built without `SQLITE_OMIT_AUTORESET`).
    /// The statement is *active* from its first step until it returns `Done` or an error, is
    /// reset, or is dropped. `DROP TABLE`/`DROP INDEX` fail with `Locked` while another active
    /// statement reads the database (a table, view, schema table or database-reading PRAGMA of
    /// main or temp); statements over constants only (`SELECT 1`, `VALUES`) do not block them
    /// (see the API-action contract in `docs/contracts/comparison.md`).
    ///
    /// Before an execution starts, the statement is re-prepared if the main or temp schema changed
    /// since it was (re)prepared, and a PRAGMA statement before every execution after its first; it
    /// then runs against the current schema (temp objects shadow main ones, `*` re-expands, bindings
    /// are kept). A PRAGMA's first execution is evaluated against the current state too; SQLite may
    /// report the state at `prepare` there (it computes some PRAGMA values when it compiles them), so
    /// that result is not compared after a state change. Statements prepared before a
    /// `PRAGMA schema_version` write are unspecified afterwards (SQLite: they may run "using an
    /// obsolete schema"). If the re-preparation fails, the step returns that error and the next
    /// step tries again. An active execution is never re-prepared; what it returns after another
    /// statement changed one of its inputs -- a table or view it reads, the schema it reads through
    /// the schema tables or a metadata PRAGMA, a connection counter it reads (`changes()`,
    /// `total_changes()`, `last_insert_rowid()`), anything for another PRAGMA (the input rule of
    /// `docs/contracts/scenarios/api.sql`) --, after a change of the temp schema or of a temp header
    /// field, after the rollback of a transaction that ran DDL, or after its bindings were cleared
    /// is unspecified (SQLite may abort it, depending on its plan; see
    /// `docs/contracts/scenarios/api-safety.sql`).
    pub fn step(&mut self) -> Result<Step> {
        // sqlite3VdbeExec entry, sqlite3.c:93414. Nested execution borrows this
        // cache; a subsequent step (including automatic reset) starts at zero.
        let current_time = Cell::new(0);
        self.current = None;
        if !self.started || self.finished {
            self.end_activity();
            self.rows.clear();
            self.pending_error = None;
            self.started = true;
            self.finished = false;
            let result = self.connection.state.borrow_mut().execute(
                &self.ast,
                &self.sql,
                &self.params,
                &self.bindings,
                &current_time,
            );
            match result {
                Ok((relation, reads)) => {
                    self.names = relation.fields.into_iter().map(|f| f.name).collect();
                    self.pending_error = relation.failure;
                    self.rows = relation.rows.into();
                    self.reads = reads;
                    if self.reads && !self.rows.is_empty() {
                        self.connection.state.borrow_mut().active_readers += 1;
                        self.active_reader = true;
                    }
                }
                Err(e) => {
                    self.finished = true;
                    return Err(e);
                }
            }
        }
        if let Some(row) = self.rows.pop_front() {
            self.current = Some(row);
            Ok(Step::Row)
        } else {
            self.finished = true;
            self.end_activity();
            if let Some(e) = self.pending_error.take() {
                Err(e)
            } else {
                Ok(Step::Done)
            }
        }
    }

    /// Value of column `i` (0-based) of the current row; `Misuse` when no row is available and
    /// `Range` for a column outside `0..column_count()` (SQLite leaves both undefined).
    pub fn column(&self, i: usize) -> Result<ValueRef<'_>> {
        let row = self
            .current
            .as_ref()
            .ok_or_else(|| Error::new(ResultCode::Misuse, "no row available"))?;
        row.get(i)
            .map(Value::as_ref)
            .ok_or_else(|| Error::new(ResultCode::Range, "column index out of range"))
    }

    /// Rewinds the statement so it can be stepped again and ends its activity; bindings are kept.
    /// Infallible (unlike `sqlite3_reset`, it does not report the previous step's error).
    pub fn reset(&mut self) {
        self.end_activity();
        self.rows.clear();
        self.current = None;
        self.pending_error = None;
        self.started = false;
        self.finished = false;
    }
    fn end_activity(&mut self) {
        if self.active_reader {
            self.connection.state.borrow_mut().active_readers -= 1;
            self.active_reader = false;
        }
    }
}

impl<V: Vfs> Drop for Statement<'_, V> {
    fn drop(&mut self) {
        self.end_activity();
    }
}
impl<V: Vfs> Drop for Connection<V> {
    fn drop(&mut self) {
        let _ = self.state.get_mut().rollback_databases();
    }
}
