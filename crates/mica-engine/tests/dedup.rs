//! DISTINCT, GROUP BY, aggregate DISTINCT and compound SELECT find equal rows through ordered
//! lookups: they keep SQLite's representative row and scale with the number of rows.
//! `tests/sql/98_dedup_representatives.sql` checks the same choices byte for byte against O2.
use mica_engine::{Connection, Step, Value};
use mica_storage::vfs::Vfs;
use std::time::{Duration, Instant};

fn run<V: Vfs>(db: &Connection<V>, sql: &str) -> Vec<Vec<Value>> {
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

fn query(sql: &str) -> Vec<Vec<Value>> {
    run(&Connection::open_in_memory().unwrap(), sql)
}

fn real_bits(sql: &str) -> Vec<u64> {
    query(sql)
        .iter()
        .map(|row| match row[0] {
            Value::Real(r) => r.to_bits(),
            ref v => panic!("{sql}: {v:?} is not REAL"),
        })
        .collect()
}

#[test]
fn equal_reals_keep_the_representative_bits() {
    let (neg, pos) = ((-0.0f64).to_bits(), 0.0f64.to_bits());
    let (neg_value, pos_value) = ("CAST('-0.0' AS REAL)", "CAST('0.0' AS REAL)");
    // SELECT DISTINCT keeps the first of equal rows (sqlite3.c:142676-142683).
    assert_eq!(
        real_bits(&format!(
            "SELECT DISTINCT x FROM (SELECT {neg_value} AS x UNION ALL SELECT {pos_value})"
        )),
        [neg]
    );
    assert_eq!(
        real_bits(&format!(
            "SELECT DISTINCT x FROM (SELECT {pos_value} AS x UNION ALL SELECT {neg_value})"
        )),
        [pos]
    );
    // UNION keeps the right row of an equal pair, INTERSECT the left one (sqlite3.c:79500-79507).
    assert_eq!(
        real_bits(&format!("SELECT {neg_value} UNION SELECT {pos_value}")),
        [pos]
    );
    assert_eq!(
        real_bits(&format!("SELECT {pos_value} UNION SELECT {neg_value}")),
        [neg]
    );
    assert_eq!(
        real_bits(&format!("SELECT {neg_value} INTERSECT SELECT {pos_value}")),
        [neg]
    );
    // A group's bare columns come from its first row.
    assert_eq!(
        real_bits(&format!(
            "SELECT x FROM (SELECT {neg_value} AS x UNION ALL SELECT {pos_value}) GROUP BY x"
        )),
        [neg]
    );
}

#[test]
fn equal_values_keep_the_representative_type() {
    // count/sum(DISTINCT) step the first of equal values: 1.0 makes the sum REAL.
    assert_eq!(
        query(
            "SELECT sum(DISTINCT x), typeof(sum(DISTINCT x)) FROM (SELECT column1 AS x FROM (VALUES(1.0),(1),(2)))"
        ),
        [vec![Value::Real(3.0), Value::text("real")]]
    );
    assert_eq!(
        query(
            "SELECT sum(DISTINCT x), typeof(sum(DISTINCT x)) FROM (SELECT column1 AS x FROM (VALUES(1),(1.0),(2)))"
        ),
        [vec![Value::Integer(3), Value::text("integer")]]
    );
    // DISTINCT keeps 1 and 2.0; UNION keeps the right row; INTERSECT keeps the left row.
    assert_eq!(
        query("SELECT DISTINCT column1 FROM (VALUES(1),(1.0),(2.0),(2))"),
        [vec![Value::Integer(1)], vec![Value::Real(2.0)]]
    );
    assert_eq!(
        query(
            "SELECT column1 FROM (VALUES(2),(4)) UNION SELECT column1 FROM (VALUES(1),(3),(4.0))"
        ),
        [
            vec![Value::Integer(1)],
            vec![Value::Integer(2)],
            vec![Value::Integer(3)],
            vec![Value::Real(4.0)]
        ]
    );
    assert_eq!(
        query(
            "SELECT column1 FROM (VALUES(1.0),(2),(3)) INTERSECT SELECT column1 FROM (VALUES(1),(2.0),(5))"
        ),
        [vec![Value::Real(1.0)], vec![Value::Integer(2)]]
    );
    assert_eq!(
        query("SELECT 'c' COLLATE NOCASE UNION SELECT column1 FROM (VALUES('a'),('C'))"),
        [vec![Value::text("a")], vec![Value::text("C")]]
    );
}

/// Every lookup path over 16,384 distinct keys. A linear search per row needs about
/// 10^8 comparisons for each statement; ordered lookups need about 2 * 10^5.
#[test]
fn deduplication_scales_with_rows() {
    let n = 16_384;
    let db = Connection::open_in_memory().unwrap();
    run(&db, "CREATE TABLE t(x INTEGER); INSERT INTO t VALUES(1);");
    while run(&db, "SELECT count(*) FROM t") != [vec![Value::Integer(n)]] {
        run(
            &db,
            "INSERT INTO t SELECT x + (SELECT count(*) FROM t) FROM t",
        );
    }
    let cases = [
        (
            "SELECT DISTINCT",
            "SELECT count(*) FROM (SELECT DISTINCT x FROM t)".to_owned(),
            n,
        ),
        (
            "grouped SELECT DISTINCT",
            "SELECT count(*) FROM (SELECT DISTINCT x, count(*) FROM t GROUP BY x)".to_owned(),
            n,
        ),
        (
            "GROUP BY",
            "SELECT count(*) FROM (SELECT x FROM t GROUP BY x)".to_owned(),
            n,
        ),
        (
            "count(DISTINCT)",
            "SELECT count(DISTINCT x) FROM t".to_owned(),
            n,
        ),
        (
            "UNION",
            format!("SELECT count(*) FROM (SELECT x FROM t UNION SELECT x + {n} FROM t)"),
            2 * n,
        ),
        (
            "INTERSECT",
            "SELECT count(*) FROM (SELECT x FROM t INTERSECT SELECT x FROM t)".to_owned(),
            n,
        ),
        (
            "EXCEPT",
            format!("SELECT count(*) FROM (SELECT x FROM t EXCEPT SELECT x + {n} FROM t)"),
            n,
        ),
    ];
    let limit = if cfg!(debug_assertions) {
        Duration::from_secs(10)
    } else {
        Duration::from_secs(2)
    };
    for (label, sql, expected) in cases {
        let start = Instant::now();
        assert_eq!(run(&db, &sql), [vec![Value::Integer(expected)]], "{label}");
        let elapsed = start.elapsed();
        eprintln!("{label}: {elapsed:?}");
        assert!(elapsed < limit, "{label}: {elapsed:?}");
    }
}
