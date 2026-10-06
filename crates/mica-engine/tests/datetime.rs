use mica_engine::{Connection, Error, ResultCode, Step, Value};
use mica_storage::vfs::MemoryVfs;
use mica_types::datetime::LocalTime;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

fn rows(db: &Connection, sql: &str) -> mica_engine::Result<Vec<Vec<Value>>> {
    let mut result = Vec::new();
    let mut tail = sql;
    while let Some((mut stmt, used)) = db.prepare(tail)? {
        while stmt.step()? == Step::Row {
            result.push(
                (0..stmt.column_count())
                    .map(|i| stmt.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        tail = &tail[used..];
    }
    Ok(result)
}

#[test]
fn now_is_lazy_stable_per_step_and_fresh_after_reset() {
    let reads = Rc::new(Cell::new(0));
    let counter = Rc::clone(&reads);
    let db = Connection::open_in_memory_with(MemoryVfs::new().with_clock(move || {
        let n = counter.get();
        counter.set(n + 1);
        Ok(211_813_444_800_000 + n * 86_400_000)
    }))
    .unwrap();
    let (mut stmt, _) = db
        .prepare("SELECT date('now'), date(), datetime('now'), strftime('%F')")
        .unwrap()
        .unwrap();
    assert_eq!(reads.get(), 0, "prepare does not read the clock");
    assert_eq!(stmt.step().unwrap(), Step::Row);
    assert_eq!(reads.get(), 1);
    assert_eq!(
        stmt.column(0).unwrap().to_owned(),
        Value::text("2000-01-01")
    );
    assert_eq!(stmt.column(1).unwrap(), stmt.column(0).unwrap());
    assert_eq!(stmt.column(3).unwrap(), stmt.column(0).unwrap());
    assert_eq!(
        stmt.column(2).unwrap().to_owned(),
        Value::text("2000-01-01 00:00:00")
    );
    stmt.reset();
    assert_eq!(stmt.step().unwrap(), Step::Row);
    assert_eq!(reads.get(), 2);
    assert_eq!(
        stmt.column(0).unwrap().to_owned(),
        Value::text("2000-01-02")
    );
    assert_eq!(stmt.step().unwrap(), Step::Done);
    assert_eq!(stmt.step().unwrap(), Step::Row);
    assert_eq!(
        reads.get(),
        3,
        "automatic reset also creates a fresh step cache"
    );
}

#[test]
fn failed_and_zero_clock_reads_retry_but_negative_is_cached() {
    for first in [
        Err(Error::new(ResultCode::Error, "clock failed")),
        Ok(0),
        Ok(-1),
    ] {
        let negative = first == Ok(-1);
        let values = Rc::new(RefCell::new(VecDeque::from([
            first,
            Ok(211_813_444_800_000),
        ])));
        let reads = Rc::new(Cell::new(0));
        let source = Rc::clone(&values);
        let counter = Rc::clone(&reads);
        let db = Connection::open_in_memory_with(MemoryVfs::new().with_clock(move || {
            counter.set(counter.get() + 1);
            source.borrow_mut().pop_front().unwrap()
        }))
        .unwrap();
        rows(
            &db,
            "CREATE TABLE t(x); INSERT INTO t VALUES('now'),('NOW'),('Now');",
        )
        .unwrap();
        let got = rows(&db, "SELECT date(x) FROM t;").unwrap();
        assert_eq!(got[0], vec![Value::Null]);
        let later = if negative {
            Value::Null
        } else {
            Value::text("2000-01-01")
        };
        assert_eq!(got[1], vec![later.clone()]);
        assert_eq!(got[2], vec![later]);
        assert_eq!(reads.get(), if negative { 1 } else { 2 });
    }
}

#[test]
fn defaults_triggers_and_temp_share_main_time_services() {
    let reads = Rc::new(Cell::new(0));
    let counter = Rc::clone(&reads);
    let vfs = MemoryVfs::new()
        .with_clock(move || {
            counter.set(counter.get() + 1);
            Ok(211_813_444_800_000 + counter.get() * 1000)
        })
        .with_local_time(|seconds| {
            assert_eq!(seconds, 946684800);
            Ok(LocalTime {
                year: 2000,
                month: 1,
                day: 1,
                hour: 9,
                minute: 0,
                second: 0,
            })
        });
    let db = Connection::open_in_memory_with(vfs).unwrap();
    rows(&db, "CREATE TABLE t(x, ts DEFAULT (datetime('now'))); CREATE TABLE audit(ts); CREATE TRIGGER log AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(datetime('now')); END; INSERT INTO t(x) VALUES(1),(2);").unwrap();
    assert_eq!(reads.get(), 1);
    assert_eq!(
        rows(&db, "SELECT ts FROM t UNION ALL SELECT ts FROM audit").unwrap(),
        vec![vec![Value::text("2000-01-01 00:00:01")]; 4]
    );
    rows(&db, "CREATE TEMP TABLE local(ts DEFAULT (datetime('2000-01-01','localtime'))); INSERT INTO local DEFAULT VALUES;").unwrap();
    assert_eq!(
        rows(&db, "SELECT ts FROM local").unwrap(),
        vec![vec![Value::text("2000-01-01 09:00:00")]]
    );
    rows(
        &db,
        "CREATE TEMP TABLE clock(ts DEFAULT (datetime('now'))); INSERT INTO clock DEFAULT VALUES;",
    )
    .unwrap();
    assert_eq!(
        rows(&db, "SELECT ts FROM clock").unwrap(),
        vec![vec![Value::text("2000-01-01 00:00:02")]]
    );
}

#[test]
fn absent_services_and_eager_arguments_keep_error_precedence() {
    let db = Connection::open_in_memory().unwrap();
    assert_eq!(
        rows(&db, "SELECT date('now'), datetime(NULL,'localtime')").unwrap(),
        vec![vec![Value::Null, Value::Null]]
    );
    assert_eq!(
        rows(&db, "SELECT datetime('2000-01-01','localtime',NULL)")
            .unwrap_err()
            .message,
        "local time unavailable"
    );
    assert_eq!(
        rows(&db, "SELECT strftime(NULL,abs(-9223372036854775808))")
            .unwrap_err()
            .message,
        "integer overflow"
    );
}

#[test]
fn purity_context_is_restored_before_after_triggers() {
    let db =
        Connection::open_in_memory_with(MemoryVfs::new().with_clock(|| Ok(211_813_444_800_000)))
            .unwrap();
    rows(&db, "CREATE TABLE t(x CHECK(date(x) IS NOT NULL)); CREATE TABLE audit(ts DEFAULT CURRENT_TIMESTAMP); CREATE TRIGGER log AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(date('now')); END; INSERT INTO t VALUES('2000-01-01');").unwrap();
    assert_eq!(
        rows(&db, "SELECT ts FROM audit").unwrap(),
        vec![vec![Value::text("2000-01-01")]]
    );
    assert_eq!(
        rows(&db, "INSERT INTO t VALUES('now')")
            .unwrap_err()
            .message,
        "non-deterministic use of date() in a CHECK constraint"
    );
    assert_eq!(
        rows(&db, "SELECT date('now')").unwrap(),
        vec![vec![Value::text("2000-01-01")]]
    );
}

#[test]
fn current_keywords_share_clock_and_arity_is_checked_before_folding() {
    let reads = Rc::new(Cell::new(0));
    let count = Rc::clone(&reads);
    let db = Connection::open_in_memory_with(MemoryVfs::new().with_clock(move || {
        count.set(count.get() + 1);
        Ok(211_813_444_800_000)
    }))
    .unwrap();
    assert_eq!(
        rows(
            &db,
            "SELECT CURRENT_DATE, CURRENT_TIME, CURRENT_TIMESTAMP, \"current_date\"()"
        )
        .unwrap(),
        vec![vec![
            Value::text("2000-01-01"),
            Value::text("00:00:00"),
            Value::text("2000-01-01 00:00:00"),
            Value::text("2000-01-01")
        ]]
    );
    assert_eq!(reads.get(), 1);
    let sql = format!("SELECT 0 AND date({})", vec!["NULL"; 128].join(","));
    assert_eq!(
        db.prepare(&sql).err().unwrap().message,
        "too many arguments on function date"
    );
    assert_eq!(
        rows(&db, "SELECT 0 AND timediff(*)").unwrap(),
        vec![vec![Value::Integer(0)]]
    );
}
