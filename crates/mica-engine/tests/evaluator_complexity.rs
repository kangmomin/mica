//! Wide expression nodes must visit each dependency once, including lazy paths.
use mica_engine::{Connection, Step, Value};
use std::time::{Duration, Instant};

fn check(sql: &str, expected: i64, label: &str) {
    let db = Connection::open_in_memory().unwrap();
    let start = Instant::now();
    let (mut stmt, _) = db.prepare(sql).unwrap().unwrap();
    assert_eq!(stmt.step().unwrap(), Step::Row);
    assert_eq!(stmt.column(0).unwrap().to_owned(), Value::Integer(expected));
    assert_eq!(stmt.step().unwrap(), Step::Done);
    let elapsed = start.elapsed();
    eprintln!("{label}: {elapsed:?}");
    let limit = if cfg!(debug_assertions) {
        Duration::from_secs(3)
    } else {
        Duration::from_millis(750)
    };
    assert!(elapsed < limit, "{label}: {elapsed:?}");
}
#[test]
fn hundred_thousand_value_in_list_is_linear() {
    let list = (0..100_000)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    // O2 returns 0; the match deliberately requires examining the whole RHS.
    check(
        &format!("SELECT 99999999 IN ({list})"),
        0,
        "100000-value IN",
    );
}
#[test]
fn ten_thousand_case_branches_are_linear() {
    let branches = (0..10_000)
        .map(|i| format!("WHEN {i} THEN {i}"))
        .collect::<Vec<_>>()
        .join(" ");
    check(
        &format!("SELECT CASE 9999 {branches} ELSE -1 END"),
        9999,
        "10000-branch simple CASE",
    );
    let branches = "WHEN 0 THEN 1 ".repeat(10_000);
    check(
        &format!("SELECT CASE {branches} ELSE -1 END"),
        -1,
        "10000-branch searched CASE",
    );
}
