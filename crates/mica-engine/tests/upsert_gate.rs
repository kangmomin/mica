//! U5a gates are preparation errors, preserving the caller's database and transaction.
use mica_engine::{Connection, Step, Value};

fn run(db: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut tail = sql;
    let mut rows = Vec::new();
    while let Some((mut statement, used)) = db.prepare(tail).unwrap() {
        while statement.step().unwrap() == Step::Row {
            rows.push(
                (0..statement.column_count())
                    .map(|i| statement.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        tail = &tail[used..];
    }
    rows
}

fn prepare_error(db: &Connection, sql: &str, expected: &str) {
    let error = db
        .prepare(sql)
        .err()
        .unwrap_or_else(|| panic!("accepted: {sql}"));
    assert_eq!(error.message, expected, "{sql}");
}

#[test]
fn target_and_body_error_order() {
    let db = Connection::open_in_memory().unwrap();
    run(&db, "CREATE TABLE t(id INTEGER PRIMARY KEY, v, k UNIQUE)");
    for (sql, error) in [
        (
            "INSERT INTO t VALUES(1,nosuch1,1) ON CONFLICT(id) DO UPDATE SET v=nosuch2",
            "no such column: nosuch1",
        ),
        (
            "INSERT INTO t VALUES(1,nosuch1,1) ON CONFLICT(nosuchtarget) DO NOTHING",
            "no such column: nosuch1",
        ),
        (
            "INSERT INTO t VALUES(1,1,1) ON CONFLICT(v) DO UPDATE SET v=nosuch2",
            "ON CONFLICT clause does not match any PRIMARY KEY or UNIQUE constraint",
        ),
        (
            "INSERT INTO t VALUES(1,1,1) ON CONFLICT(k) DO UPDATE SET v=nosuch2 WHERE nosuch3",
            "no such column: nosuch2",
        ),
        (
            "INSERT INTO t(v) VALUES(1) ON CONFLICT(k) DO UPDATE SET nosuchdest=1",
            "no such column: nosuchdest",
        ),
        (
            "INSERT INTO t VALUES(1,1,1) ON CONFLICT(k NULLS FIRST) DO NOTHING",
            "unsupported use of NULLS FIRST",
        ),
        (
            "INSERT INTO t SELECT 1,2,3 WHERE 0 ON CONFLICT(v) DO NOTHING",
            "ON CONFLICT clause does not match any PRIMARY KEY or UNIQUE constraint",
        ),
        (
            "INSERT INTO t VALUES(1,1,1) ON CONFLICT(k) DO NOTHING ON CONFLICT(v) DO NOTHING",
            "2nd ON CONFLICT clause does not match any PRIMARY KEY or UNIQUE constraint",
        ),
    ] {
        prepare_error(&db, sql, error);
    }
    assert!(run(&db, "SELECT * FROM t").is_empty());
}

#[test]
fn gated_u5c_reasons_preserve_transaction() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT, k UNIQUE, v NOT NULL); CREATE TABLE q(x); CREATE TABLE keep(x); INSERT INTO t VALUES(10,1,10); BEGIN; INSERT INTO keep VALUES(7)",
    );
    let before = run(
        &db,
        "SELECT * FROM t; SELECT * FROM sqlite_sequence; SELECT * FROM keep",
    );
    let counters = (db.changes(), db.total_changes(), db.last_insert_rowid());
    for (sql, reason) in [
        (
            "INSERT OR IGNORE INTO t VALUES(1,2,3) ON CONFLICT DO NOTHING",
            "INSERT OR …",
        ),
        (
            "INSERT INTO t SELECT 1,2,3 WHERE 0 ON CONFLICT DO NOTHING",
            "INSERT … SELECT",
        ),
        (
            "INSERT INTO t VALUES(1,2,3) ON CONFLICT(k) DO NOTHING ON CONFLICT DO NOTHING",
            "multiple ON CONFLICT clauses",
        ),
        (
            "INSERT INTO t(id,oid,k,v) VALUES(1,2,3,4) ON CONFLICT DO NOTHING",
            "repeated column",
        ),
        (
            "INSERT INTO t VALUES(1,2,3) ON CONFLICT DO UPDATE SET v=1,V=2",
            "repeated assignment",
        ),
        (
            "INSERT INTO t VALUES(1,2,3) ON CONFLICT DO UPDATE SET oid=2",
            "assignment to rowid",
        ),
        (
            "INSERT INTO t VALUES(1,2,3) ON CONFLICT DO UPDATE SET (k,v)=(2,3)",
            "row-value assignment",
        ),
        (
            "INSERT INTO t VALUES(1,2,3) ON CONFLICT DO UPDATE SET v=0 AND (SELECT 999)",
            "subquery in DO UPDATE",
        ),
        (
            "INSERT INTO t VALUES(1,2,3) ON CONFLICT(k) WHERE 0 AND ? DO NOTHING",
            "parameter or subquery in conflict target WHERE",
        ),
    ] {
        prepare_error(
            &db,
            sql,
            &format!("unsupported syntax: UPSERT ON CONFLICT ({reason})"),
        );
        assert_eq!(
            run(
                &db,
                "SELECT * FROM t; SELECT * FROM sqlite_sequence; SELECT * FROM keep"
            ),
            before
        );
        assert_eq!(
            (db.changes(), db.total_changes(), db.last_insert_rowid()),
            counters
        );
        assert!(!db.is_autocommit());
    }
    run(&db, "COMMIT");
}

fn gate_case(name: &str, setup: &str, sql: &str, reason: &str) {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE sequence_anchor(id INTEGER PRIMARY KEY AUTOINCREMENT); INSERT INTO sequence_anchor DEFAULT VALUES; CREATE TABLE keep(x)",
    );
    run(&db, setup);
    run(&db, "BEGIN; INSERT INTO keep VALUES(42)");
    let snapshot = "SELECT rowid,* FROM t NOT INDEXED ORDER BY rowid; SELECT name,seq FROM sqlite_sequence ORDER BY name; SELECT * FROM keep; PRAGMA integrity_check";
    let before = run(&db, snapshot);
    let counters = (db.changes(), db.total_changes(), db.last_insert_rowid());
    prepare_error(
        &db,
        sql,
        &format!("unsupported syntax: UPSERT ON CONFLICT ({reason})"),
    );
    assert_eq!(run(&db, snapshot), before, "{name}");
    assert_eq!(
        (db.changes(), db.total_changes(), db.last_insert_rowid()),
        counters,
        "{name}"
    );
    assert!(!db.is_autocommit(), "{name}");
    run(&db, "COMMIT");
    assert_eq!(
        run(&db, "SELECT * FROM keep"),
        vec![vec![Value::Integer(42)]],
        "{name}"
    );
}

#[test]
fn gated_u5c_g1_sources_policies_and_repeated_columns() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL); INSERT INTO t VALUES(10,1,10)";
    for policy in ["ABORT", "FAIL", "IGNORE", "REPLACE", "ROLLBACK"] {
        gate_case(
            policy,
            setup,
            &format!("INSERT OR {policy} INTO t VALUES(1,2,3) ON CONFLICT(k) DO NOTHING"),
            "INSERT OR …",
        );
    }
    gate_case(
        "replace",
        setup,
        "REPLACE INTO t VALUES(1,2,3) ON CONFLICT(k) DO NOTHING",
        "INSERT OR …",
    );
    for sql in [
        "INSERT INTO t SELECT 1,2,3 ON CONFLICT(k) DO NOTHING",
        "INSERT INTO t SELECT 1,2,3 WHERE 0 ON CONFLICT(k) DO NOTHING",
    ] {
        gate_case("select-source", setup, sql, "INSERT … SELECT");
    }
    for columns in ["id,oid,k,v", "ROWID,_rowid_,k,v", "id,k,K,v"] {
        gate_case(
            columns,
            setup,
            &format!("INSERT INTO t({columns}) VALUES(1,2,3,4) ON CONFLICT DO NOTHING"),
            "repeated column",
        );
    }
}

#[test]
fn gated_u5c_g3_triggers_names_and_constraint_policies() {
    for trigger in [
        "CREATE TRIGGER tr BEFORE INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER tr BEFORE UPDATE ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER tr AFTER UPDATE OF v ON t BEGIN SELECT 1; END",
        "CREATE TEMP TRIGGER tr AFTER UPDATE OF unrelated ON main.t BEGIN SELECT 1; END",
        "CREATE TEMP TRIGGER tr BEFORE INSERT ON main.t BEGIN SELECT 1; END",
    ] {
        gate_case(
            trigger,
            &format!("CREATE TABLE t(k UNIQUE,v); INSERT INTO t VALUES(1,10); {trigger}"),
            "INSERT INTO t VALUES(1,20) ON CONFLICT(k) DO NOTHING",
            "triggers on t",
        );
    }
    gate_case(
        "excluded-alias",
        "CREATE TABLE t(k UNIQUE,v)",
        "INSERT INTO t AS ExClUdEd VALUES(1,20) ON CONFLICT(k) DO NOTHING",
        "table or alias named excluded",
    );
    gate_case(
        "excluded-table",
        "CREATE TABLE t(k,v); CREATE TABLE excluded(k UNIQUE,v)",
        "INSERT INTO excluded VALUES(1,20) ON CONFLICT(k) DO NOTHING",
        "table or alias named excluded",
    );
    for (name, setup, sql) in [
        (
            "excluded-alias-update",
            "CREATE TABLE t(k UNIQUE,v)",
            "INSERT INTO t AS ExClUdEd VALUES(1,20) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
        ),
        (
            "excluded-table-update",
            "CREATE TABLE t(k,v); CREATE TABLE excluded(k UNIQUE,v)",
            "INSERT INTO excluded VALUES(1,20) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
        ),
    ] {
        gate_case(name, setup, sql, "table or alias named excluded");
    }
    for definition in [
        "k INTEGER PRIMARY KEY ON CONFLICT REPLACE,v",
        "k UNIQUE ON CONFLICT IGNORE,v",
        "k UNIQUE,v NOT NULL ON CONFLICT FAIL",
        "k INT PRIMARY KEY ON CONFLICT ROLLBACK,v",
    ] {
        gate_case(
            definition,
            &format!("CREATE TABLE t({definition})"),
            "INSERT INTO t VALUES(1,2) ON CONFLICT(k) DO NOTHING",
            "conflict policy other than ABORT",
        );
    }
}

#[test]
fn gated_u5c_g4_assignment_destinations_and_before_fold_subqueries() {
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY,k UNIQUE,v); CREATE TABLE q(x); INSERT INTO q VALUES(1)";
    for (set, reason) in [
        ("v=1,V=2", "repeated assignment"),
        ("id=1,oid=2", "repeated assignment"),
        ("id=1", "assignment to rowid"),
        ("_rowid_=1", "assignment to rowid"),
        ("(k,v)=(2,3)", "row-value assignment"),
        ("(v)=3", "row-value assignment"),
    ] {
        gate_case(
            set,
            setup,
            &format!("INSERT INTO t VALUES(1,2,3) ON CONFLICT(k) DO UPDATE SET {set}"),
            reason,
        );
    }
    for expression in [
        "0 AND (SELECT 999)",
        "(SELECT 999) IN ()",
        "(SELECT 999) NOT IN ()",
        "EXISTS(SELECT 1)",
        "excluded.v IN (SELECT x FROM q)",
        "excluded.v IN q",
        "0 AND excluded.v IN q",
    ] {
        for body in [
            format!("SET v={expression}"),
            format!("SET v=20 WHERE {expression}"),
        ] {
            gate_case(
                &body,
                setup,
                &format!("INSERT INTO t VALUES(1,2,3) ON CONFLICT(k) DO UPDATE {body}"),
                "subquery in DO UPDATE",
            );
            // G4 inspects source syntax even when the handler is not emitted.
            gate_case(
                &body,
                "CREATE TABLE t(v); CREATE TABLE q(x)",
                &format!("INSERT INTO t VALUES(20) ON CONFLICT(rowid) DO UPDATE {body}"),
                "subquery in DO UPDATE",
            );
        }
    }
}

#[test]
fn gated_u5c_g5_trigger_body_preserves_base_error() {
    let db = Connection::open_in_memory().unwrap();
    run(&db, "CREATE TABLE t(k UNIQUE,v)");
    prepare_error(
        &db,
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO t VALUES(1,2) ON CONFLICT(k) DO NOTHING; END",
        "unsupported syntax: UPSERT ON CONFLICT",
    );
    assert!(run(&db, "SELECT name FROM sqlite_schema WHERE type='trigger'").is_empty());
}

#[test]
fn gated_u5c_g6_settings_at_prepare_first_step_and_reset() {
    // Every spelling, both source sizes, and all three API time points.
    for (pragma, reason, reversible) in [
        (
            "PRAGMA ignore_check_constraints=ON",
            "PRAGMA ignore_check_constraints",
            true,
        ),
        ("PRAGMA count_changes=ON", "PRAGMA count_changes", true),
        ("PRAGMA journal_mode=OFF", "PRAGMA journal_mode=OFF", false),
        (
            "PRAGMA main.journal_mode='off'",
            "PRAGMA journal_mode=OFF",
            false,
        ),
        (
            "PRAGMA temp.journal_mode=Off",
            "PRAGMA journal_mode=OFF",
            false,
        ),
        ("PRAGMA journal_mode=o", "PRAGMA journal_mode=OFF", false),
        (
            "PRAGMA journal_mode=\"of\"",
            "PRAGMA journal_mode=OFF",
            false,
        ),
        (
            "PRAGMA main.journal_mode('O')",
            "PRAGMA journal_mode=OFF",
            false,
        ),
        ("PRAGMA journal_mode=[oF]", "PRAGMA journal_mode=OFF", false),
    ] {
        for source in ["(1,'007')", "(1,'007'),(2,'008')"] {
            for point in 0..3 {
                let db = Connection::open_in_memory().unwrap();
                run(
                    &db,
                    "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v INTEGER NOT NULL CHECK(v>0)); INSERT INTO t VALUES(1,1); CREATE TABLE keep(x); BEGIN; INSERT INTO keep VALUES(42)",
                );
                let sql = format!(
                    "INSERT INTO t VALUES{source} ON CONFLICT(id) DO UPDATE SET v=excluded.v"
                );
                if point == 0 {
                    run(&db, pragma);
                    let before = run(
                        &db,
                        "SELECT * FROM t; SELECT * FROM sqlite_sequence; SELECT * FROM keep",
                    );
                    let counters = (db.changes(), db.total_changes(), db.last_insert_rowid());
                    prepare_error(
                        &db,
                        &sql,
                        &format!("unsupported syntax: UPSERT ON CONFLICT ({reason})"),
                    );
                    assert_eq!(
                        run(
                            &db,
                            "SELECT * FROM t; SELECT * FROM sqlite_sequence; SELECT * FROM keep"
                        ),
                        before
                    );
                    assert_eq!(
                        (db.changes(), db.total_changes(), db.last_insert_rowid()),
                        counters
                    );
                } else {
                    let (mut statement, _) = db.prepare(&sql).unwrap().unwrap();
                    if point == 2 {
                        assert_eq!(statement.step().unwrap(), Step::Done);
                        statement.reset();
                    }
                    run(&db, pragma);
                    let before = run(
                        &db,
                        "SELECT * FROM t; SELECT * FROM sqlite_sequence; SELECT * FROM keep",
                    );
                    let counters = (db.changes(), db.total_changes(), db.last_insert_rowid());
                    assert_eq!(
                        statement.step().unwrap_err().message,
                        format!("unsupported syntax: UPSERT ON CONFLICT ({reason})"),
                        "{pragma}, point {point}"
                    );
                    assert_eq!(
                        run(
                            &db,
                            "SELECT * FROM t; SELECT * FROM sqlite_sequence; SELECT * FROM keep"
                        ),
                        before
                    );
                    assert_eq!(
                        (db.changes(), db.total_changes(), db.last_insert_rowid()),
                        counters
                    );
                    run(
                        &db,
                        "PRAGMA ignore_check_constraints=OFF; PRAGMA count_changes=OFF; PRAGMA journal_mode=DELETE",
                    );
                    statement.reset();
                    if reversible {
                        assert_eq!(statement.step().unwrap(), Step::Done);
                    } else {
                        assert_eq!(
                            statement.step().unwrap_err().message,
                            format!("unsupported syntax: UPSERT ON CONFLICT ({reason})")
                        );
                    }
                }
                assert!(!db.is_autocommit());
                run(&db, "COMMIT");
                assert_eq!(
                    run(&db, "SELECT * FROM keep"),
                    vec![vec![Value::Integer(42)]]
                );
            }
        }
    }
}

#[test]
fn g6_non_off_spellings_and_flag_controls_are_supported() {
    for pragma in [
        "PRAGMA journal_mode=''",
        "PRAGMA journal_mode=offx",
        "PRAGMA journal_mode=on",
        "PRAGMA journal_mode=0",
        "PRAGMA journal_mode=memory",
        "PRAGMA ignore_check_constraints=ON; PRAGMA ignore_check_constraints=OFF",
        "PRAGMA count_changes=ON; PRAGMA count_changes=OFF",
    ] {
        let db = Connection::open_in_memory().unwrap();
        run(
            &db,
            "CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER NOT NULL CHECK(v>0)); INSERT INTO t VALUES(1,1)",
        );
        run(&db, pragma);
        run(
            &db,
            "INSERT INTO t VALUES(1,'007') ON CONFLICT(id) DO UPDATE SET v=excluded.v",
        );
        assert_eq!(
            run(&db, "SELECT id,v,typeof(v) FROM t"),
            vec![vec![
                Value::Integer(1),
                Value::Integer(7),
                Value::text("integer")
            ]],
            "{pragma}"
        );
    }
}

#[test]
fn gated_u5c_g7_excluded_boundaries() {
    const REASON: &str =
        "multi-row VALUES without NOT NULL, CHECK or an uncovered UNIQUE constraint";
    for (name, setup, sql) in [
        (
            "ipk-not-null-only",
            "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,v)",
            "INSERT INTO t(v) VALUES(1),(2) ON CONFLICT DO NOTHING",
        ),
        (
            "declared-rowid-is-not-hidden-rowid",
            "CREATE TABLE t(rowid,k UNIQUE,v)",
            "INSERT INTO t(rowid,k,v) VALUES(NULL,1,2),(NULL,2,3) ON CONFLICT(k) DO NOTHING",
        ),
        (
            "targetless-null-rowid-covered-unique",
            "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v)",
            "INSERT INTO t VALUES(NULL,1,2),(NULL,2,3) ON CONFLICT DO NOTHING",
        ),
        (
            "b3-no-abort-source",
            "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v); INSERT INTO t VALUES(9223372036854775806,1,0)",
            "INSERT INTO t(k,v) VALUES(2,1),(3,2) ON CONFLICT(k) DO NOTHING",
        ),
    ] {
        gate_case(name, setup, sql, REASON);
    }
}

#[test]
fn gated_u5c_g8_parameters_subqueries_and_folding() {
    for predicate in [
        "?",
        "?12",
        ":a",
        "@a",
        "$a",
        "0 AND ?",
        "? IN ()",
        "(SELECT 1)",
        "(SELECT 1) IN ()",
        "0 AND (SELECT 1)",
        "k IN q",
        "0 AND k IN q",
    ] {
        gate_case(
            predicate,
            "CREATE TABLE t(k UNIQUE,v); CREATE TABLE q(x); INSERT INTO t VALUES(1,10)",
            &format!(
                "INSERT INTO t VALUES(1,20) ON CONFLICT(k) WHERE {predicate} DO UPDATE SET v=excluded.v"
            ),
            "parameter or subquery in conflict target WHERE",
        );
    }
    // Preparation rejects @f before a caller can bind it. Supplying a value in
    // another API statement has no effect on this preparation-time gate.
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(k,v,flag); CREATE UNIQUE INDEX ix ON t(k) WHERE flag=1",
    );
    let (mut bound, _) = db.prepare("SELECT @f").unwrap().unwrap();
    bound.bind(1, Value::Integer(1)).unwrap();
    assert_eq!(bound.step().unwrap(), Step::Row);
    prepare_error(
        &db,
        "INSERT INTO t VALUES(1,2,1) ON CONFLICT(k) WHERE flag=@f DO NOTHING",
        "unsupported syntax: UPSERT ON CONFLICT (parameter or subquery in conflict target WHERE)",
    );
}

#[test]
fn orm_django_sqlalchemy_rails_and_delete_trigger_are_supported() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT, a UNIQUE, b NOT NULL, updated_at TEXT); CREATE TRIGGER only_delete AFTER DELETE ON t BEGIN SELECT 1; END; INSERT INTO t VALUES(1,'x',1,'old')",
    );
    run(
        &db,
        "INSERT INTO t(a,b) VALUES('x',2),('y',3) ON CONFLICT(\"a\") DO UPDATE SET \"b\"=EXCLUDED.\"b\"",
    );
    run(
        &db,
        "INSERT INTO t(a,b) VALUES('x',4) ON CONFLICT(a) DO UPDATE SET b=excluded.b WHERE t.b<excluded.b",
    );
    run(
        &db,
        "INSERT INTO t(a,b,updated_at) VALUES('x',4,'new'),('y',3,'new') ON CONFLICT(a) DO UPDATE SET updated_at=CASE WHEN t.b=excluded.b THEN excluded.updated_at ELSE CURRENT_TIMESTAMP END,b=excluded.b",
    );
    assert_eq!(
        run(&db, "SELECT a,b,updated_at FROM t ORDER BY a"),
        vec![
            vec![Value::text("x"), Value::Integer(4), Value::text("new")],
            vec![Value::text("y"), Value::Integer(3), Value::text("new")]
        ]
    );
    assert_eq!(
        run(&db, "PRAGMA integrity_check"),
        vec![vec![Value::text("ok")]]
    );
}

#[test]
fn gated_u5c_g7_original_review_reproductions() {
    use mica_sql::ast::StmtKind;
    let fixtures = include_str!("../../../tests/fixtures/upsert_gated_u5c.sql");
    let mut count = 0;
    for case in fixtures.split("-- case: ").skip(1) {
        let (name, sql) = case.split_once('\n').unwrap();
        let db = Connection::open_in_memory().unwrap();
        // Some original probes use ordinary rowid tables; retain sequence
        // state as an additional observable there too.
        run(
            &db,
            "CREATE TABLE sequence_anchor(id INTEGER PRIMARY KEY AUTOINCREMENT); INSERT INTO sequence_anchor DEFAULT VALUES",
        );
        let mut tail = sql;
        let mut gated = 0;
        while let Some((ast, used)) = mica_sql::parse_one(tail).unwrap() {
            let statement = &tail[..used];
            if matches!(&ast.kind, StmtKind::Insert(i) if !i.upsert.is_empty()) {
                assert!(!db.is_autocommit(), "{name}");
                let snapshot = "SELECT rowid,* FROM t NOT INDEXED ORDER BY rowid; SELECT name,seq FROM sqlite_sequence ORDER BY name; SELECT * FROM keep; PRAGMA integrity_check";
                let before = run(&db, snapshot);
                let counters = (db.changes(), db.total_changes(), db.last_insert_rowid());
                prepare_error(
                    &db,
                    statement,
                    "unsupported syntax: UPSERT ON CONFLICT (multi-row VALUES without NOT NULL, CHECK or an uncovered UNIQUE constraint)",
                );
                assert_eq!(run(&db, snapshot), before, "{name}");
                assert_eq!(
                    (db.changes(), db.total_changes(), db.last_insert_rowid()),
                    counters,
                    "{name}"
                );
                assert!(!db.is_autocommit(), "{name}");
                gated += 1;
            } else {
                run(&db, statement);
            }
            tail = &tail[used..];
        }
        assert!(gated > 0, "{name}");
        assert!(db.is_autocommit(), "{name}");
        count += 1;
    }
    assert_eq!(count, 16);
}

#[test]
fn target_term_parameters_bind_but_are_never_evaluated() {
    let db = Connection::open_in_memory().unwrap();
    run(
        &db,
        "CREATE TABLE t(k,v); CREATE UNIQUE INDEX ix ON t(k,k); INSERT INTO t VALUES(1,10)",
    );
    let (mut statement, _) = db
        .prepare("INSERT INTO t VALUES(1,?1) ON CONFLICT(k,?2) DO UPDATE SET v=excluded.v")
        .unwrap()
        .unwrap();
    statement.bind(1, Value::Integer(20)).unwrap();
    statement.bind(2, Value::Integer(i64::MIN)).unwrap();
    assert_eq!(statement.step().unwrap(), Step::Done);
    assert_eq!(
        run(&db, "SELECT * FROM t"),
        vec![vec![Value::Integer(1), Value::Integer(20)]]
    );
}
