//! Regressions confirmed with SQLite 3.45.1 during the U5a independent review.
use mica_engine::{Connection, Step, Value};

fn run(db: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut tail = sql;
    let mut rows = Vec::new();
    while let Some((mut stmt, used)) = db.prepare(tail).unwrap() {
        while stmt.step().unwrap() == Step::Row {
            rows.push(
                (0..stmt.column_count())
                    .map(|i| stmt.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        tail = &tail[used..];
    }
    rows
}

#[test]
fn partial_target_reduces_nested_null_tests_after_children() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(k,a NOT NULL,v); CREATE UNIQUE INDEX ux ON t(k) WHERE (a IS NULL) IS NOT NULL; INSERT INTO t VALUES(1,2,3)",
    );
    run(
        &db,
        "INSERT INTO t VALUES(1,2,4) ON CONFLICT(k) WHERE 1 DO UPDATE SET v=excluded.v",
    );
    assert_eq!(run(&db, "SELECT v FROM t"), vec![vec![Value::Integer(4)]]);
}

#[test]
fn unused_target_terms_are_resolved_without_scalar_codegen_checks() {
    for spare in [
        "(SELECT 1,2)",
        "(1,2)",
        "v COLLATE missing",
        "(SELECT (1,2))",
        "(SELECT v COLLATE missing)",
        "(SELECT 1 WHERE 1 COLLATE missing)",
        "(SELECT (SELECT 1,2))",
        "(SELECT 1 ORDER BY 1 COLLATE missing)",
        "(SELECT 1 UNION SELECT 2 ORDER BY 1 COLLATE missing)",
    ] {
        let db = Connection::open_in_memory().unwrap();
        run(
            &db,
            "CREATE TABLE t(k,v); CREATE UNIQUE INDEX ux ON t(k,k); INSERT INTO t VALUES(1,10)",
        );
        run(
            &db,
            &format!(
                "INSERT INTO t VALUES(1,20) ON CONFLICT(k,{spare}) DO UPDATE SET v=excluded.v"
            ),
        );
        assert_eq!(run(&db, "SELECT v FROM t"), vec![vec![Value::Integer(20)]]);
    }
    for predicate in ["(1,2)", "v COLLATE missing"] {
        let db = Connection::open_in_memory().unwrap();
        run(
            &db,
            "CREATE TABLE t(k UNIQUE,v); INSERT INTO t VALUES(1,10)",
        );
        run(
            &db,
            &format!(
                "INSERT INTO t VALUES(1,20) ON CONFLICT(k) WHERE {predicate} DO UPDATE SET v=excluded.v"
            ),
        );
        assert_eq!(run(&db, "SELECT v FROM t"), vec![vec![Value::Integer(20)]]);
    }
}

#[test]
fn unused_target_terms_still_validate_names_and_functions() {
    let db = Connection::open_in_memory().unwrap();
    run(&db, "CREATE TABLE t(k,v); CREATE UNIQUE INDEX ux ON t(k,k)");
    for (term, message) in [
        ("missing", "no such column: missing"),
        ("abs()", "wrong number of arguments to function abs()"),
        ("sum(v)", "misuse of aggregate function sum()"),
        ("(SELECT missing)", "no such column: missing"),
    ] {
        let error = db
            .prepare(&format!(
                "INSERT INTO t VALUES(1,20) ON CONFLICT(k,{term}) DO NOTHING"
            ))
            .err()
            .unwrap();
        assert_eq!(error.message, message);
    }
}

#[test]
fn gate_flags_take_effect_only_at_real_prepare_boundary() {
    // SQLite changes these flags in sqlite3Pragma (sqlite3.c:138823–138845),
    // even when the prepared setter is finalized without ever being stepped.
    for flag in ["ignore_check_constraints", "count_changes"] {
        let db = Connection::open_in_memory().unwrap();
        run(
            &db,
            "CREATE TABLE t(k UNIQUE,v NOT NULL CHECK(v>0)); INSERT INTO t VALUES(1,10)",
        );
        let (mut old_on, _) = db.prepare(&format!("PRAGMA {flag}=ON")).unwrap().unwrap();
        let sql = "INSERT INTO t VALUES(1,20) ON CONFLICT(k) DO UPDATE SET v=excluded.v";
        assert_eq!(
            db.prepare(sql).err().unwrap().message,
            format!("unsupported syntax: UPSERT ON CONFLICT (PRAGMA {flag})")
        );
        drop(db.prepare(&format!("PRAGMA {flag}=OFF")).unwrap());
        assert_eq!(old_on.step().unwrap(), Step::Done);
        old_on.reset();
        assert_eq!(old_on.step().unwrap(), Step::Done);
        run(&db, sql);
        assert_eq!(run(&db, "SELECT v FROM t"), vec![vec![Value::Integer(20)]]);

        let (mut prepared, _) = db.prepare(sql).unwrap().unwrap();
        drop(db.prepare(&format!("PRAGMA {flag}=ON")).unwrap());
        assert_eq!(
            prepared.step().unwrap_err().message,
            format!("unsupported syntax: UPSERT ON CONFLICT (PRAGMA {flag})")
        );
        assert_eq!(run(&db, "SELECT v FROM t"), vec![vec![Value::Integer(20)]]);
    }
}
