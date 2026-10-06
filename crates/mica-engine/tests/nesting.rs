//! Nested binding and execution must not repeatedly describe the same child SELECT.
use mica_engine::{Connection, Step, Value};
use std::time::{Duration, Instant};

fn run(db: &Connection, sql: &str) -> Value {
    let (mut statement, _) = db.prepare(sql).unwrap().unwrap();
    if statement.step().unwrap() == Step::Row {
        statement.column(0).unwrap().to_owned()
    } else {
        Value::Null
    }
}

#[test]
fn nested_queries_finish_promptly_on_the_default_test_stack() {
    let db = Connection::open_in_memory().unwrap();
    for (prefix, suffix, deepest) in [
        ("(SELECT ", ")", 18),
        ("EXISTS(SELECT ", ")", 15),
        ("1 IN (SELECT ", ")", 12),
        ("* FROM (SELECT ", ")", 15),
    ] {
        for depth in [12, deepest, 40] {
            let sql = format!("SELECT {}1{}", prefix.repeat(depth), suffix.repeat(depth));
            let start = Instant::now();
            assert_eq!(run(&db, &sql), Value::Integer(1), "{prefix} {depth}");
            assert!(
                start.elapsed() < Duration::from_millis(500),
                "{prefix} {depth}: {:?}",
                start.elapsed()
            );
        }
    }
}

#[test]
fn nested_views_finish_promptly_and_keep_metadata() {
    let db = Connection::open_in_memory().unwrap();
    run(&db, "CREATE VIEW v0 AS SELECT CAST(1 AS INTEGER) AS x");
    for depth in 1..=40 {
        run(
            &db,
            &format!("CREATE VIEW v{depth} AS SELECT * FROM v{}", depth - 1),
        );
    }
    let start = Instant::now();
    assert_eq!(run(&db, "SELECT * FROM v40"), Value::Integer(1));
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn permissive_parser_boundaries_are_safe_on_the_default_test_stack() {
    let db = Connection::open_in_memory().unwrap();
    for (prefix, suffix, deepest) in [
        ("(", ")", 98),
        ("(SELECT ", ")", 49),
        ("EXISTS(SELECT ", ")", 49),
        ("1 IN (SELECT ", ")", 49),
        ("* FROM (SELECT ", ")", 49),
        ("CASE WHEN 1 THEN ", " END", 98),
        ("abs(", ")", 98),
    ] {
        let sql = format!(
            "SELECT {}1{}",
            prefix.repeat(deepest),
            suffix.repeat(deepest)
        );
        assert_eq!(run(&db, &sql), Value::Integer(1), "{prefix} {deepest}");
        for depth in [deepest + 1, 1200] {
            let sql = format!("SELECT {}1{}", prefix.repeat(depth), suffix.repeat(depth));
            let error = db.prepare(&sql).err().unwrap();
            assert_eq!(error.message, "parser stack overflow", "{prefix} {depth}");
        }
    }
    // A SELECT-only weight would incorrectly reject this O2-accepted boundary.
    let sql = format!("VALUES({}1{})", "(".repeat(95), ")".repeat(95));
    assert_eq!(run(&db, &sql), Value::Integer(1));
}
