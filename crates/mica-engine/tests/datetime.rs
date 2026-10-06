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

#[test]
fn extreme_clock_character_extraction_matches_o2() {
    // O2 command: target/cr1-validation/clock-fixed-o2 <tick> <sql below>.
    // The harness uses the pinned libsqlite3.a with xCurrentTimeInt64 returning
    // tick; sqlite3.c:25129-25131,25206-25332. Every case reads the clock once.
    for (tick, time, date, datetime, explicit_now) in [
        (
            464_269_060_799_999,
            "23:59:59",
            "9999-12-31",
            "9999-12-31 23:59:59",
            true,
        ),
        (
            464_269_060_800_000,
            "00:00:00",
            "0000-00-00",
            "0000-00-00 00:00:00",
            false,
        ),
        (
            i64::MAX - 43_200_001,
            "07:12:55",
            "0000-00-00",
            "0000-00-00 00:00:00",
            false,
        ),
        (
            i64::MAX - 43_200_000,
            "07:12:55",
            "0000-00-00",
            "0000-00-00 00:00:00",
            false,
        ),
        (
            i64::MAX - 43_199_999,
            "0):/.:++",
            "0000-00-00",
            "0000-00-00 00:00:00",
            false,
        ),
        (
            i64::MAX,
            "/':/.:++",
            "0000-00-00",
            "0000-00-00 00:00:00",
            false,
        ),
    ] {
        let reads = Rc::new(Cell::new(0));
        let counter = Rc::clone(&reads);
        let db = Connection::open_in_memory_with(MemoryVfs::new().with_clock(move || {
            counter.set(counter.get() + 1);
            Ok(tick)
        }))
        .unwrap();
        let result = rows(&db, "SELECT time(),CURRENT_TIME,time('now'),date(),CURRENT_DATE,date('now'),datetime(),CURRENT_TIMESTAMP,datetime('now');").unwrap();
        let expected = [time, date, datetime]
            .into_iter()
            .flat_map(|s| {
                [
                    Value::text(s),
                    Value::text(s),
                    if explicit_now {
                        Value::text(s)
                    } else {
                        Value::Null
                    },
                ]
            })
            .collect::<Vec<_>>();
        assert_eq!(result, vec![expected], "clock {tick}");
        assert_eq!(reads.get(), 1, "clock {tick}");
    }
}

#[test]
fn nested_subqueries_defaults_and_triggers_share_statement_time() {
    // O2 command: TZ=UTC target/cr1-validation/clock-replay-o2, using
    // scratch/cr1/clock-o2.c linked to the pinned libsqlite3.a. "clock 0"
    // followed by exec/prep/step for this SQL gives four 2000-01-01 dates
    // and two 2000-01-01 00:00:00 timestamps with reads=1.
    let reads = Rc::new(Cell::new(0));
    let counter = Rc::clone(&reads);
    let db = Connection::open_in_memory_with(MemoryVfs::new().with_clock(move || {
        let n = counter.get();
        counter.set(n + 1);
        Ok(211_813_444_800_000 + n * 86_400_000)
    }))
    .unwrap();
    rows(&db, "CREATE TABLE t(x,ts DEFAULT CURRENT_TIMESTAMP); CREATE TABLE audit(x); CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO audit VALUES((SELECT date('now'))); END;").unwrap();
    let (mut insert, _) = db
        .prepare(
            "INSERT INTO t(x) SELECT date('now') UNION ALL SELECT (SELECT (SELECT date('now')));",
        )
        .unwrap()
        .unwrap();
    assert_eq!(reads.get(), 0);
    assert_eq!(insert.step().unwrap(), Step::Done);
    assert_eq!(reads.get(), 1);
    assert_eq!(
        rows(&db, "SELECT x,ts FROM t").unwrap(),
        vec![
            vec![
                Value::text("2000-01-01"),
                Value::text("2000-01-01 00:00:00")
            ];
            2
        ]
    );
    assert_eq!(
        rows(&db, "SELECT x FROM audit").unwrap(),
        vec![vec![Value::text("2000-01-01")]; 2]
    );
    assert_eq!(reads.get(), 1);
}

#[test]
fn interleaved_prepared_statements_keep_independent_time() {
    // O2 command: clock-replay-o2, "clock 0", prep slots 0/1 with this SQL,
    // then step 0, step 1, step 0, reset 0, step 0. The rows are Jan 1,
    // Jan 2, Jan 1, Jan 3; reads are 0 at prepare, then 1,2,2,3.
    let reads = Rc::new(Cell::new(0));
    let counter = Rc::clone(&reads);
    let db = Connection::open_in_memory_with(MemoryVfs::new().with_clock(move || {
        let n = counter.get();
        counter.set(n + 1);
        Ok(211_813_444_800_000 + n * 86_400_000)
    }))
    .unwrap();
    let (mut a, _) = db
        .prepare("SELECT date('now') FROM (SELECT 1 UNION ALL SELECT 2)")
        .unwrap()
        .unwrap();
    let (mut b, _) = db.prepare("SELECT date('now')").unwrap().unwrap();
    assert_eq!(reads.get(), 0);
    assert_eq!(a.step().unwrap(), Step::Row);
    assert_eq!(reads.get(), 1);
    assert_eq!(a.column(0).unwrap().to_owned(), Value::text("2000-01-01"));
    assert_eq!(b.step().unwrap(), Step::Row);
    assert_eq!(reads.get(), 2);
    assert_eq!(b.column(0).unwrap().to_owned(), Value::text("2000-01-02"));
    assert_eq!(a.step().unwrap(), Step::Row);
    assert_eq!(reads.get(), 2);
    assert_eq!(a.column(0).unwrap().to_owned(), Value::text("2000-01-01"));
    a.reset();
    assert_eq!(a.step().unwrap(), Step::Row);
    assert_eq!(reads.get(), 3);
    assert_eq!(a.column(0).unwrap().to_owned(), Value::text("2000-01-03"));
    assert_eq!(b.column(0).unwrap().to_owned(), Value::text("2000-01-02"));
}

#[test]
fn statement_paths_share_clock_without_describe_reads() {
    // O2 counting-VFS commands: compile scratch/cr1/clock-o2.c against the
    // pinned oracle/o2build/libsqlite3.a, then for each SQL case below run
    // TZ=UTC target/cr1-edge-validation/clock-replay-o2 <
    // target/cr1-edge-validation/clock-<case>.txt (ctas, insert-select, update,
    // delete, insert-values, values, view, limit). Commands: clock 0; exec setup;
    // reads; prep 0 SQL; reads; step 0 until done; reads; query stored rows.
    // O2 reads 0 during setup/prepare, 1 during execution, and none to read back.
    // Its injected clock advances by a day per read, starting at 2000-01-01.
    let timestamp = Value::text("2000-01-01 00:00:00");
    for (sql, check, expected) in [
        (
            "CREATE TABLE copied AS SELECT datetime('now') AS d FROM source",
            "SELECT d FROM copied",
            vec![vec![timestamp.clone()]; 2],
        ),
        (
            "INSERT INTO target SELECT datetime('now') FROM source",
            "SELECT x FROM target",
            vec![vec![timestamp.clone()]; 2],
        ),
        (
            "UPDATE source SET x=datetime('now') WHERE date('now')='2000-01-01'",
            "SELECT x FROM source",
            vec![vec![timestamp.clone()]; 2],
        ),
        (
            "DELETE FROM source WHERE datetime('now')='2000-01-01 00:00:00' AND date('now') IS NOT NULL",
            "SELECT count(*) FROM source",
            vec![vec![Value::Integer(0)]],
        ),
        (
            "INSERT INTO target VALUES(datetime('now')),(datetime('now'))",
            "SELECT x FROM target",
            vec![vec![timestamp.clone()]; 2],
        ),
        // Multiple VALUES rows in INSERT share one O2 step. A top-level
        // multi-row VALUES can span steps (plan Rejected Decision 1).
        (
            "VALUES(datetime('now'),datetime('now'))",
            "",
            vec![vec![timestamp.clone(), timestamp.clone()]],
        ),
        (
            "SELECT d,(SELECT d FROM clock_view) FROM clock_view",
            "",
            vec![vec![timestamp.clone(), timestamp.clone()]],
        ),
        (
            "SELECT x FROM source LIMIT (SELECT unixepoch('now') % 2 + 1)",
            "",
            vec![vec![Value::Integer(1)]],
        ),
    ] {
        let reads = Rc::new(Cell::new(0));
        let counter = Rc::clone(&reads);
        let db = Connection::open_in_memory_with(MemoryVfs::new().with_clock(move || {
            let n = counter.get();
            counter.set(n + 1);
            Ok(211_813_444_800_000 + n * 86_400_000)
        }))
        .unwrap();
        rows(&db, "CREATE TABLE source(x); INSERT INTO source VALUES(1),(2); CREATE TABLE target(x); CREATE TABLE empty(x); CREATE VIEW clock_view AS SELECT datetime('now') AS d;").unwrap();
        assert_eq!(reads.get(), 0, "setup: {sql}");
        let (mut statement, _) = db.prepare(sql).unwrap().unwrap();
        assert_eq!(reads.get(), 0, "prepare/describe: {sql}");
        let mut got = Vec::new();
        while statement.step().unwrap() == Step::Row {
            got.push(
                (0..statement.column_count())
                    .map(|i| statement.column(i).unwrap().to_owned())
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(reads.get(), 1, "execution/describe: {sql}");
        if !check.is_empty() {
            assert!(got.is_empty(), "{sql}");
            got = rows(&db, check).unwrap();
        }
        assert_eq!(got, expected, "{sql}");
        assert_eq!(reads.get(), 1, "read back: {sql}");
    }
}

#[test]
fn unused_datetime_paths_do_not_read_clock() {
    // O2 counting-VFS command as above, with clock-{coalesce,case-then,case-else,
    // where,empty}.txt: reads stay 0 after prepare and every step. The values
    // below were also checked with the pinned sqlite3 :memory: "<SQL>".
    for (sql, expected) in [
        (
            "SELECT coalesce(1,datetime('now'))",
            vec![vec![Value::Integer(1)]],
        ),
        (
            "SELECT CASE WHEN 1 THEN 'fixed' ELSE datetime('now') END",
            vec![vec![Value::text("fixed")]],
        ),
        (
            "SELECT CASE WHEN 0 THEN datetime('now') ELSE 'fixed' END",
            vec![vec![Value::text("fixed")]],
        ),
        ("SELECT 1 WHERE 0 AND datetime('now')", vec![]),
        ("SELECT datetime('now') FROM empty", vec![]),
    ] {
        let reads = Rc::new(Cell::new(0));
        let counter = Rc::clone(&reads);
        let db = Connection::open_in_memory_with(MemoryVfs::new().with_clock(move || {
            counter.set(counter.get() + 1);
            Ok(211_813_444_800_000)
        }))
        .unwrap();
        rows(&db, "CREATE TABLE empty(x)").unwrap();
        let (statement, _) = db.prepare(sql).unwrap().unwrap();
        assert_eq!(reads.get(), 0, "prepare/describe: {sql}");
        drop(statement);
        assert_eq!(rows(&db, sql).unwrap(), expected, "{sql}");
        assert_eq!(reads.get(), 0, "execution/describe: {sql}");
    }
}
