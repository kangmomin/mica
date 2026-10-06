use mica_sql::{ast::*, parse_all, parse_one, schema_sql};

#[test]
fn preparation_and_spans() {
    assert!(parse_one(" -- hi\n /*comment*/ ;").unwrap().is_none());
    let sql = " -- hi\n SELECT \"X\" + 1; !bad";
    let (stmt, tail) = parse_one(sql).unwrap().unwrap();
    assert_eq!(&sql[tail..], " !bad");
    assert_eq!(stmt.span.start, 8);
    assert!(matches!(stmt.kind, StmtKind::Select(_)));
    assert_eq!(parse_all("SELECT 1; SELECT 2").unwrap().len(), 2);
}

#[test]
fn frozen_surface() {
    for sql in [
        "CREATE TEMP TABLE IF NOT EXISTS main.t (a INTEGER PRIMARY KEY DESC ON CONFLICT REPLACE, b DOUBLE PRECISION NOT NULL DEFAULT (-2), c VARCHAR(10) COLLATE nocase REFERENCES p(id) ON DELETE CASCADE, CONSTRAINT ck CHECK(a>0), UNIQUE(b,c), FOREIGN KEY(b) REFERENCES q DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE t AS SELECT 1 AS a",
        "DROP TABLE IF EXISTS main.t",
        "CREATE UNIQUE INDEX IF NOT EXISTS main.i ON t(a COLLATE nocase DESC,b) WHERE a>0",
        "DROP INDEX IF EXISTS i",
        "REINDEX main.i",
        "CREATE TEMP VIEW IF NOT EXISTS v(a) AS SELECT 1",
        "DROP VIEW IF EXISTS v",
        "CREATE TEMP TRIGGER IF NOT EXISTS tr INSTEAD OF UPDATE OF a,b ON v FOR EACH ROW WHEN new.a>0 BEGIN INSERT INTO t VALUES(new.a); UPDATE t SET a=old.a WHERE a=1; SELECT RAISE(IGNORE); END",
        "DROP TRIGGER tr",
        "INSERT OR IGNORE INTO t(a,b) VALUES(1,2),(3,4)",
        "REPLACE INTO t SELECT 1",
        "INSERT INTO t DEFAULT VALUES",
        "UPDATE OR FAIL t SET a=1, (b,c)=(2,3) WHERE a IS NOT NULL",
        "DELETE FROM t WHERE a IN ()",
        "SELECT DISTINCT t.*, a AS x FROM t LEFT OUTER JOIN (SELECT 1 b) s USING(b), q WHERE a BETWEEN 1 AND 3 GROUP BY a HAVING count(*)>0 ORDER BY x COLLATE nocase DESC NULLS LAST LIMIT 2,3",
        "SELECT 1 UNION ALL SELECT 2 INTERSECT SELECT 3 EXCEPT SELECT 4 ORDER BY 1 LIMIT 3 OFFSET 1",
        "VALUES(1,2),(3,4)",
        "SELECT CASE a WHEN 1 THEN 2 ELSE 3 END, CAST(a AS DOUBLE PRECISION), EXISTS(SELECT 1), a IN main.t, a IS DISTINCT FROM b, a NOT LIKE 'a%' ESCAPE '!', :x, $a::b(c), ?123, @v, 0xffff, X'01FF', TRUE, FALSE FROM t",
        "BEGIN IMMEDIATE TRANSACTION",
        "COMMIT TRANSACTION",
        "END",
        "ROLLBACK TRANSACTION",
        "PRAGMA main.cache_size=-100",
        "PRAGMA table_info('t')",
        "EXPLAIN QUERY PLAN SELECT 1",
    ] {
        assert!(parse_one(sql).is_ok(), "{sql}: {:?}", parse_one(sql));
    }
}

#[test]
fn errors_and_exclusions() {
    for (sql, message) in [
        ("SELECT", "incomplete input"),
        ("SELECT FROM", "near \"FROM\": syntax error"),
        ("SELECT !", "unrecognized token: \"!\""),
        ("SELECT 1e", "unrecognized token: \"1e\""),
    ] {
        assert_eq!(parse_one(sql).unwrap_err().message, message);
    }
    for sql in [
        "WITH x AS (SELECT 1) SELECT * FROM x",
        "SAVEPOINT x",
        "ALTER TABLE t ADD a",
        "SELECT sum(x) OVER () FROM t",
        "CREATE TABLE t(a) STRICT",
        "INSERT INTO t VALUES(1) RETURNING *",
    ] {
        assert!(parse_one(sql).is_err(), "{sql}");
    }
}

#[test]
fn schema_normalization_contract() {
    let sql = "create temporary table if not exists main.\"T\" (a integer DEFAULT 1);";
    let (stmt, _) = parse_one(sql).unwrap().unwrap();
    assert_eq!(
        schema_sql(sql, &stmt).unwrap(),
        "CREATE TABLE \"T\" (a integer DEFAULT 1)"
    );
}

#[test]
fn arbitrary_input_does_not_panic() {
    let mut state = 123_u64;
    let words = [
        "SELECT", "(", ")", "'", "CASE", "WHEN", "a", "+", ";", "JOIN", "END", "CREATE", "\0", "é",
        "?", "--\n",
    ];
    for n in 0..3000 {
        let mut bytes = Vec::new();
        let mut tokens = String::new();
        for _ in 0..n % 100 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            bytes.push((state >> 32) as u8);
            tokens.push_str(words[(state as usize) % words.len()]);
            tokens.push(' ');
        }
        let _ = parse_all(&String::from_utf8_lossy(&bytes));
        let _ = parse_all(&tokens);
    }
    assert!(
        parse_one(&format!(
            "SELECT {}1{}",
            "(".repeat(10000),
            ")".repeat(10000)
        ))
        .is_err()
    );
}

#[test]
fn deep_but_sqlite_valid_expressions() {
    let nested = format!("SELECT {}1{}", "(".repeat(80), ")".repeat(80));
    assert!(parse_one(&nested).is_ok());
    let chain = format!("SELECT {}1", "1+".repeat(999));
    assert!(parse_one(&chain).is_ok());
    let huge = format!("SELECT {}1", "1+".repeat(10000));
    assert!(parse_one(&huge).is_err());
    for (open, close) in [
        ("abs(", ")"),
        ("CASE WHEN 1 THEN ", " END"),
        ("EXISTS(SELECT ", ")"),
        ("1 BETWEEN ", " AND 1"),
        ("NOT ", ""),
    ] {
        let hostile = format!("SELECT {}1{}", open.repeat(200), close.repeat(200));
        assert!(parse_one(&hostile).is_err());
    }
}
