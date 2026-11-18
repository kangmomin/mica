//! Header rules measured against SQLite 3.45.1 (sqlite3InitOne/lockBtree/unixFileSize).
use mica_engine::{Connection, Error, OpenOptions, ResultCode, Step, Value};
use mica_storage::vfs::MemoryVfs;

fn run(db: &Connection, mut sql: &str) -> Result<Vec<Vec<Value>>, Error> {
    let mut rows = Vec::new();
    while let Some((mut s, used)) = db.prepare(sql)? {
        while s.step()? == Step::Row {
            rows.push(
                (0..s.column_count())
                    .map(|i| s.column(i).unwrap().to_owned())
                    .collect(),
            );
        }
        sql = &sql[used..];
    }
    Ok(rows)
}
fn seed() -> Vec<u8> {
    let vfs = MemoryVfs::new();
    let db = Connection::open(vfs.clone(), "header.db", OpenOptions::default()).unwrap();
    run(&db, "CREATE TABLE t(a); INSERT INTO t VALUES(1),(2)").unwrap();
    db.close().unwrap();
    vfs.file_bytes("header.db").unwrap()
}
fn open(bytes: Vec<u8>) -> (MemoryVfs, Connection) {
    let vfs = MemoryVfs::new();
    vfs.set_file_bytes("header.db", bytes);
    let db = Connection::open(vfs.clone(), "header.db", OpenOptions::default()).unwrap();
    (vfs, db)
}
#[test]
fn schema_format_uses_low_byte_and_rejects_unsupported_values() {
    let base = seed();
    // sqlite3InitOne stores the value in u8 and maps 0 to 1: 256/257/260 load.
    for format in [0u32, 1, 2, 3, 4, 5, 255, 256, 257, 260, 261, u32::MAX] {
        let mut bytes = base.clone();
        bytes[44..48].copy_from_slice(&format.to_be_bytes());
        let (vfs, db) = open(bytes.clone());
        assert_eq!(run(&db, "SELECT 1").unwrap(), vec![vec![Value::Integer(1)]]);
        assert_eq!(
            run(&db, "PRAGMA user_version").unwrap(),
            vec![vec![Value::Integer(0)]]
        );
        if format as u8 > 4 {
            for sql in [
                "SELECT * FROM t",
                "PRAGMA page_count",
                "PRAGMA integrity_check",
                "INSERT INTO t VALUES(3)",
            ] {
                let err = run(&db, sql).unwrap_err();
                assert_eq!(err.code, ResultCode::Error);
                assert_eq!(err.message, "unsupported file format");
            }
            assert_eq!(vfs.file_bytes("header.db").unwrap(), bytes);
            // O2 API (CLI with defensive off): header cookies remain writable,
            // but neither write makes the unsupported schema format loadable.
            assert_eq!(
                run(
                    &db,
                    "PRAGMA user_version=42; PRAGMA user_version; \
                     PRAGMA schema_version=33; PRAGMA schema_version"
                )
                .unwrap(),
                vec![vec![Value::Integer(42)], vec![Value::Integer(33)]]
            );
            assert_eq!(
                run(&db, "SELECT * FROM t").unwrap_err().message,
                "unsupported file format"
            );
        } else {
            assert_eq!(
                run(&db, "SELECT count(*) FROM t").unwrap(),
                vec![vec![Value::Integer(2)]]
            );
            run(&db, "INSERT INTO t VALUES(3)").unwrap();
        }
    }
}
#[test]
fn text_encoding_masks_high_bits_and_zero_is_utf8() {
    let base = seed();
    for encoding in [0u32, 1, 2, 3, 4, 5, 6, 7, 8, 9, 255, 256, 257, u32::MAX] {
        let mut bytes = base.clone();
        bytes[56..60].copy_from_slice(&encoding.to_be_bytes());
        let (vfs, db) = open(bytes.clone());
        if encoding & 3 < 2 {
            assert_eq!(
                run(&db, "SELECT count(*) FROM t").unwrap(),
                vec![vec![Value::Integer(2)]]
            );
        } else {
            let err = run(&db, "SELECT * FROM t").unwrap_err();
            assert_eq!(err.code, ResultCode::Corrupt);
            // One-byte UTF-8 name 't' becomes empty when interpreted as UTF-16.
            assert_eq!(err.message, "malformed database schema ()");
        }
        assert_eq!(vfs.file_bytes("header.db").unwrap(), bytes);
    }
}
#[test]
fn version_bytes_allow_zero_reject_new_read_formats_and_guard_writes() {
    let base = seed();
    for write in [0, 1, 2, 3, 255] {
        for read in [0, 1, 2, 3, 255] {
            let mut bytes = base.clone();
            bytes[18] = write;
            bytes[19] = read;
            let (vfs, db) = open(bytes.clone());
            if read > 2 {
                let err = run(&db, "SELECT * FROM t").unwrap_err();
                assert_eq!(err.code, ResultCode::NotADb);
                assert_eq!(err.message, "file is not a database");
            } else {
                assert_eq!(
                    run(&db, "SELECT count(*) FROM t").unwrap(),
                    vec![vec![Value::Integer(2)]]
                );
                if write > 2 {
                    for sql in [
                        "INSERT INTO t VALUES(3)",
                        "UPDATE t SET a=0",
                        "DELETE FROM t",
                        "CREATE TABLE x(a)",
                        "PRAGMA user_version=10",
                        "BEGIN IMMEDIATE",
                        "BEGIN EXCLUSIVE",
                    ] {
                        let err = run(&db, sql).unwrap_err();
                        assert_eq!(err.code, ResultCode::ReadOnly, "{sql}: {err:?}");
                        assert_eq!(err.message, "attempt to write a readonly database");
                    }
                } else {
                    run(&db, "INSERT INTO t VALUES(3)").unwrap();
                    continue;
                }
            }
            assert_eq!(vfs.file_bytes("header.db").unwrap(), bytes);
            assert!(vfs.file_bytes("header.db-journal").is_none());
        }
    }
}
#[test]
fn a_single_byte_is_an_empty_database_and_can_be_initialized() {
    for length in [0, 1, 2, 99] {
        let bytes = vec![b'S'; length];
        let (vfs, db) = open(bytes.clone());
        if length <= 1 {
            assert_eq!(
                run(
                    &db,
                    "PRAGMA integrity_check; SELECT count(*) FROM sqlite_schema"
                )
                .unwrap(),
                vec![vec![Value::text("ok")], vec![Value::Integer(0)]]
            );
            assert_eq!(vfs.file_bytes("header.db").unwrap(), bytes);
            run(
                &db,
                "PRAGMA page_size=8192; CREATE TABLE t(a); INSERT INTO t VALUES(3)",
            )
            .unwrap();
            db.close().unwrap();
            let data = vfs.file_bytes("header.db").unwrap();
            assert_eq!(&data[..16], b"SQLite format 3\0");
            assert_eq!(&data[16..18], &8192u16.to_be_bytes());
            let db = Connection::open(vfs, "header.db", OpenOptions::default()).unwrap();
            assert_eq!(
                run(&db, "SELECT * FROM t").unwrap(),
                vec![vec![Value::Integer(3)]]
            );
        } else {
            assert_eq!(
                run(&db, "SELECT * FROM sqlite_schema").unwrap_err().code,
                ResultCode::NotADb
            );
            assert_eq!(vfs.file_bytes("header.db").unwrap(), bytes);
        }
    }
}
