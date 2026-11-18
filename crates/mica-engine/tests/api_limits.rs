//! SQLite's declaration/list limits fail at prepare, before changing any bytes.
use mica_engine::{Connection, OpenOptions, ResultCode, Step};
use mica_storage::vfs::MemoryVfs;

fn execute(db: &Connection, sql: &str) {
    let (mut stmt, _) = db
        .prepare(sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .unwrap();
    while stmt.step().unwrap() == Step::Row {}
}

fn rejects_without_writing(db: &Connection, vfs: &MemoryVfs, sql: &str, message: &str) {
    let before = vfs.file_bytes("limits.db");
    let error = db.prepare(sql).err().expect("must fail at prepare");
    assert_eq!(error.code, ResultCode::Error);
    assert_eq!(error.message, message);
    assert_eq!(
        vfs.file_bytes("limits.db"),
        before,
        "prepare changed the file"
    );
}

#[test]
fn column_limits_and_neighbours_do_not_write_rejected_schemas() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "limits.db", OpenOptions::default()).unwrap();
    execute(&db, "CREATE TABLE t(a)");
    for n in [2000, 2001] {
        let cols = (0..n)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let ones = vec!["1"; n].join(",");
        let named = (0..n)
            .map(|i| format!("1 AS c{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let keys = vec!["a"; n].join(",");
        for (sql, message) in [
            (
                format!("CREATE TABLE w{n}({cols})"),
                format!("too many columns on w{n}"),
            ),
            (
                format!("CREATE TABLE c{n} AS SELECT {named}"),
                "too many columns in result set".into(),
            ),
            (
                format!("CREATE INDEX i{n} ON t({keys})"),
                "too many columns in index".into(),
            ),
            (
                format!("CREATE TABLE p{n}(a,PRIMARY KEY({keys}))"),
                "too many columns in index".into(),
            ),
            (
                format!("CREATE TABLE u{n}(a,UNIQUE({keys}))"),
                "too many columns in index".into(),
            ),
            (
                format!("SELECT {ones}"),
                "too many columns in result set".into(),
            ),
            (
                format!("VALUES({ones})"),
                "too many columns in result set".into(),
            ),
            (
                format!("SELECT a FROM t ORDER BY {keys}"),
                "too many terms in ORDER BY clause".into(),
            ),
            (
                format!("SELECT a FROM t GROUP BY {keys}"),
                "too many terms in GROUP BY clause".into(),
            ),
            (
                format!("UPDATE t SET {}", vec!["a=1"; n].join(",")),
                "too many columns in set list".into(),
            ),
        ] {
            if n == 2000 {
                execute(&db, &sql);
            } else {
                rejects_without_writing(&db, &vfs, &sql, &message);
            }
        }
        // INSERT's name list has no separate limit; source width/arity decides.
        rejects_without_writing(
            &db,
            &vfs,
            &format!("INSERT INTO t({keys}) SELECT 1"),
            &format!("1 values for {n} columns"),
        );
        rejects_without_writing(
            &db,
            &vfs,
            &format!("INSERT INTO t({keys}) DEFAULT VALUES"),
            &format!("0 values for {n} columns"),
        );
        execute(&db, &format!("INSERT INTO t({keys}) VALUES({ones})"));
        execute(&db, &format!("CREATE VIEW v{n}({cols}) AS SELECT 1"));
        let message = if n == 2000 {
            "expected 2000 columns for 'v2000' but got 1"
        } else {
            "too many columns in result set"
        };
        rejects_without_writing(&db, &vfs, &format!("SELECT * FROM v{n}"), message);
    }
    rejects_without_writing(
        &db,
        &vfs,
        "SELECT * FROM w2000, t",
        "too many columns in result set",
    );
    db.close().unwrap();
    let db = Connection::open(vfs, "limits.db", OpenOptions::default()).unwrap();
    execute(&db, "SELECT * FROM w2000");
}

#[test]
fn foreign_key_declarations_are_validated_before_any_write() {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "limits.db", OpenOptions::default()).unwrap();
    for (sql, message) in [
        (
            "CREATE TABLE c(a REFERENCES p(x,y))",
            "foreign key on a should reference only one column of table p",
        ),
        (
            "CREATE TABLE c(a REFERENCES [p p](x,y))",
            "foreign key on a should reference only one column of table [p p]",
        ),
        (
            "CREATE TABLE c(a,b,FOREIGN KEY(a,b) REFERENCES p(x))",
            "number of columns in foreign key does not match the number of columns in the referenced table",
        ),
        (
            "CREATE TABLE c(a,FOREIGN KEY(a) REFERENCES p(x,y))",
            "number of columns in foreign key does not match the number of columns in the referenced table",
        ),
        (
            "CREATE TABLE c(a,FOREIGN KEY(zz) REFERENCES p(x))",
            "unknown column \"zz\" in foreign key definition",
        ),
        (
            "CREATE TABLE c(a,FOREIGN KEY(a,zz) REFERENCES p)",
            "unknown column \"zz\" in foreign key definition",
        ),
    ] {
        rejects_without_writing(&db, &vfs, sql, message);
    }
    // No parent lookup/enforcement: missing parents, repeated children, case and
    // implicit parent keys remain legal with SQLite's default foreign_keys=OFF.
    for sql in [
        "CREATE TABLE c(a REFERENCES missing)",
        "CREATE TABLE d(a,b,FOREIGN KEY(A,b) REFERENCES missing)",
        "CREATE TABLE e(a,FOREIGN KEY(a,a) REFERENCES missing(x,y))",
    ] {
        execute(&db, sql);
    }
}
