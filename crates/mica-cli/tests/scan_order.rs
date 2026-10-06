//! Below the top level SQLite may answer `ORDER BY rowid` or min()/max() of the rowid with an
//! automatic index instead of a rowid-order scan (sqlite3.c:165974, 166003-166007). Filling that
//! index evaluates the WHERE on every row (161700-161709, 161835-161849), so with the statistics
//! of SQLite's ANALYZE the statement fails where a scan stopping at the first row would not. An
//! equality can also come from `x=y OR x=y` (whereCombineDisjuncts, 159388-159444). Mica keeps
//! correlated subqueries and subqueries with an equality on the full evaluation; NOT INDEXED,
//! range terms and IS NULL still stop early.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn shell(binary: &Path, db: &Path, sql: &str) -> (String, String) {
    let mut child = Command::new(binary)
        .arg(db)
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
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

#[test]
fn analyzed_subqueries_match_sqlite() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let o2 = root.join(".oracles/build/sqlite3");
    let dir = root
        .join("target/tmp/scan-order-tests")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let overflow = |lines: &[u32]| {
        lines
            .iter()
            .map(|l| format!("Runtime error near line {l}: integer overflow\n"))
            .collect::<String>()
    };
    for (name, setup, queries, stdout, errors) in [
        (
            "in.db",
            "CREATE TABLE o(k INT); CREATE TABLE x(k INT, c INT);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<32)
             INSERT INTO o SELECT 7 FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<400)
             INSERT INTO x SELECT 7, CASE WHEN i=2 THEN -9223372036854775808 ELSE 12 END FROM n;
             ANALYZE;",
            "SELECT 12 IN (SELECT i.c FROM x AS i WHERE i.k=o.k AND abs(i.c)>0 ORDER BY i.rowid LIMIT 1) FROM o LIMIT 1;
SELECT 12 IN (SELECT i.c FROM x AS i WHERE (i.k = 7+0 OR i.k = 7+0) AND abs(i.c)>0 ORDER BY i.rowid LIMIT 1) FROM o LIMIT 1;
SELECT 12 IN (SELECT i.c FROM x AS i NOT INDEXED WHERE (i.k = 7+0 OR i.k = 7+0) AND abs(i.c)>0 ORDER BY i.rowid LIMIT 1) FROM o LIMIT 1;
SELECT (SELECT i.c FROM x AS i NOT INDEXED WHERE i.k = 7 AND abs(i.c)>0 ORDER BY i.rowid LIMIT 1) FROM o LIMIT 1;
SELECT (SELECT i.c FROM x AS i WHERE i.k >= 7 AND abs(i.c)>0 ORDER BY i.rowid LIMIT 1) FROM o LIMIT 1;
SELECT (SELECT i.c FROM x AS i WHERE i.c IS NULL OR abs(i.c)>0 ORDER BY i.rowid LIMIT 1) FROM o LIMIT 1;
",
            "1\n12\n12\n12\n",
            &[1, 2][..],
        ),
        (
            "scalar.db",
            "CREATE TABLE o(k INT); CREATE TABLE t(k INT, c INT);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<32)
             INSERT INTO o SELECT 1 FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<512)
             INSERT INTO t SELECT 1, CASE WHEN i=512 THEN -9223372036854775808 ELSE 12 END FROM n;
             ANALYZE;",
            "SELECT (SELECT s.c FROM t AS s WHERE s.k=o.k AND abs(s.c)>0 ORDER BY s.rowid) FROM o LIMIT 1;
SELECT (SELECT s.c FROM t AS s WHERE s.k = 1 AND abs(s.c)>0 ORDER BY s.rowid) FROM o LIMIT 1;
SELECT (SELECT s.c FROM t AS s WHERE (s.k = 1+0 OR s.k = 1+0) AND abs(s.c)>0 ORDER BY s.rowid) FROM o LIMIT 1;
SELECT (SELECT s.c FROM t AS s NOT INDEXED WHERE (s.k = 1+0 OR s.k = 1+0) AND abs(s.c)>0 ORDER BY s.rowid) FROM o LIMIT 1;
SELECT (SELECT s.c FROM t AS s WHERE s.c IS NULL OR abs(s.c)>0 ORDER BY s.rowid) FROM o LIMIT 1;
",
            "12\n12\n",
            &[1, 2, 3][..],
        ),
        (
            "self.db",
            "CREATE TABLE t(c INT, a INT);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<384)
             INSERT INTO t SELECT 1, CASE WHEN i=384 THEN -9223372036854775808 ELSE i END FROM n;
             ANALYZE;",
            "SELECT (SELECT s.rowid FROM t AS s WHERE s.c=o.c AND abs(s.a)>0 ORDER BY s.rowid) FROM t AS o LIMIT 1;
SELECT (SELECT s.rowid FROM t AS s WHERE (s.c = 1+0 OR s.c = 1+0) AND abs(s.a)>0 ORDER BY s.rowid) FROM t AS o LIMIT 1;
SELECT (SELECT s.rowid FROM t AS s NOT INDEXED WHERE (s.c = 1+0 OR s.c = 1+0) AND abs(s.a)>0 ORDER BY s.rowid) FROM t AS o LIMIT 1;
",
            "1\n",
            &[1, 2][..],
        ),
    ] {
        let db = dir.join(name);
        let out = Command::new(&o2).arg(&db).arg(setup).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let expected = (stdout.to_owned(), overflow(errors));
        assert_eq!(shell(&o2, &db, queries), expected, "O2 {name}");
        let mica = Path::new(env!("CARGO_BIN_EXE_mica"));
        assert_eq!(shell(mica, &db, queries), expected, "Mica {name}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
