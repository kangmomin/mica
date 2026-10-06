use mica_engine::{Connection, ResultCode};

#[test]
fn wal_requests_fail_explicitly() {
    let db = Connection::open_in_memory().unwrap();
    for sql in ["PRAGMA journal_mode=WAL", "PRAGMA temp.journal_mode='wal'"] {
        let error = match db.prepare(sql) {
            Ok(_) => panic!("WAL must remain an explicit unsupported feature"),
            Err(error) => error,
        };
        assert_eq!(error.code, ResultCode::Error);
        assert!(error.message.contains("WAL"));
    }
}

#[test]
fn foreign_key_enforcement_is_never_silently_enabled() {
    let db = Connection::open_in_memory().unwrap();
    for sql in [
        "PRAGMA foreign_keys=ON",
        "PRAGMA foreign_keys=1",
        "PRAGMA foreign_keys='true'",
        "PRAGMA foreign_keys=yes",
    ] {
        let error = match db.prepare(sql) {
            Ok(_) => panic!("foreign-key enforcement is unavailable"),
            Err(error) => error,
        };
        assert_eq!(error.code, ResultCode::Error);
        assert!(error.message.contains("foreign key enforcement"));
    }
}

#[test]
fn opaque_temp_trigger_keeps_its_main_owner() {
    let db = Connection::open_in_memory().unwrap();
    for sql in [
        "CREATE TABLE t(a)",
        "CREATE TEMP TRIGGER bad AFTER INSERT ON main.t BEGIN SELECT json(new.a); END",
        "CREATE TEMP TABLE t(a)",
        "INSERT INTO temp.t VALUES(1)",
    ] {
        let mut statement = db.prepare(sql).unwrap().unwrap().0;
        statement.step().unwrap();
    }
    for sql in [
        "INSERT INTO main.t VALUES(1)",
        "UPDATE main.t SET a=2",
        "DELETE FROM main.t",
    ] {
        let error = db
            .prepare(sql)
            .err()
            .expect("opaque TEMP trigger must prevent writes");
        assert_eq!(error.code, ResultCode::Error);
        assert!(error.message.contains("bad") && error.message.contains("json"));
    }
    db.prepare("DROP TABLE main.t")
        .unwrap()
        .unwrap()
        .0
        .step()
        .unwrap();
    let mut query = db
        .prepare("SELECT count(*) FROM temp.sqlite_schema WHERE type='trigger'")
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(query.step().unwrap(), mica_engine::Step::Row);
    assert_eq!(
        query.column(0).unwrap().to_owned(),
        mica_engine::Value::Integer(0)
    );
}
