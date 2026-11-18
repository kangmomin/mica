//! Large single-table scans retain output/aggregate state, not all input rows.
//! Each measurement runs in a fresh process so allocator reuse and other tests
//! cannot conceal materialization. Linux reports the process's peak resident set.
#![cfg(target_os = "linux")]
use mica_engine::{Connection, OpenOptions, Step, Value};
use mica_storage::vfs::MemoryVfs;
use std::{fs, path::PathBuf, process::Command};

fn run(db: &Connection, mut sql: &str) {
    while let Some((mut s, used)) = db.prepare(sql).unwrap() {
        while s.step().unwrap() == Step::Row {}
        sql = &sql[used..];
    }
}
fn memory_kib(field: &str) -> usize {
    fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn large_scan_memory_is_bounded() {
    if let Ok(path) = std::env::var("MICA_SCAN_FIXTURE") {
        let vfs = MemoryVfs::new();
        vfs.set_file_bytes("scan.db", fs::read(path).unwrap());
        let db = Connection::open(vfs, "scan.db", OpenOptions::default()).unwrap();
        let shape = std::env::var("MICA_SCAN_SHAPE").unwrap();
        let (sql, expected_rows, expected_first) = match shape.as_str() {
            "count" => ("SELECT count(*) FROM t", 1, 32768),
            "aggregate" => ("SELECT sum(a),max(b) FROM t WHERE a%1000=7", 1, 528231),
            "filter" => ("SELECT * FROM t WHERE a%1000=7", 33, 7),
            "projection" => ("SELECT a FROM t", 32768, 1),
            _ => panic!("unknown scan shape"),
        };
        let (mut s, _) = db.prepare(sql).unwrap().unwrap();
        let before = memory_kib("VmHWM:");
        let mut count = 0;
        while s.step().unwrap() == Step::Row {
            if count == 0 {
                assert_eq!(
                    s.column(0).unwrap().to_owned(),
                    Value::Integer(expected_first)
                );
            }
            count += 1;
        }
        assert_eq!(count, expected_rows);
        let growth = memory_kib("VmHWM:").saturating_sub(before);
        assert!(
            growth < 24 * 1024,
            "{shape}: scan grew peak RSS by {growth} KiB"
        );
        return;
    }
    let temporary = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp")
        .join(format!("scan-memory-{}", std::process::id()));
    fs::create_dir_all(&temporary).unwrap();
    let fixture = temporary.join("scan.db");
    {
        let vfs = MemoryVfs::new();
        let db = Connection::open(vfs.clone(), "scan.db", OpenOptions::default()).unwrap();
        run(
            &db,
            "CREATE TABLE t(a INTEGER PRIMARY KEY,b BLOB); INSERT INTO t VALUES(1,zeroblob(1024));",
        );
        for _ in 0..15 {
            run(&db, "INSERT INTO t(b) SELECT b FROM t");
        }
        db.close().unwrap();
        fs::write(&fixture, vfs.file_bytes("scan.db").unwrap()).unwrap();
    }
    let mut failures = Vec::new();
    for shape in ["count", "aggregate", "filter", "projection"] {
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "large_scan_memory_is_bounded", "--nocapture"])
            .env("MICA_SCAN_FIXTURE", &fixture)
            .env("MICA_SCAN_SHAPE", shape)
            .output()
            .unwrap();
        if !result.status.success() {
            failures.push(format!(
                "{shape}: {}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            ));
        }
    }
    fs::remove_dir_all(temporary).unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
