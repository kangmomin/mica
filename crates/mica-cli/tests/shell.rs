use std::{
    io::Write,
    process::{Command, Stdio},
};
fn run(args: &[&str], sql: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mica"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The shell may exit without reading its input (SQL arguments, -bail): a closed pipe is fine.
    if let Err(e) = child.stdin.take().unwrap().write_all(sql.as_bytes()) {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    child.wait_with_output().unwrap()
}
#[test]
fn list_and_quote_rendering() {
    let out = run(
        &["-batch"],
        "SELECT 1, 1.0, NULL, 'a', x'41';\n.mode quote\nSELECT 1, 1.0, NULL, 'it''s', x'00ff';\n",
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "1|1.0||a|A\n1,1.0,NULL,'it''s',X'00ff'\n"
    );
}
#[test]
fn error_phase_and_line_numbers() {
    let out = run(
        &["-batch", "-cmd", ".mode quote"],
        "-- comment\nCREATE TABLE t(a UNIQUE);\nINSERT INTO t VALUES(1);\nINSERT INTO t VALUES(1);\nSELECT nope FROM t;\nSELECT 2;\n",
    );
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("Runtime error near line 4: UNIQUE constraint failed: t.a (19)"),
        "{err}"
    );
    assert!(
        err.contains("Parse error near line 5: no such column: nope"),
        "{err}"
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "2\n");
}
#[test]
fn statement_splitting_respects_literals_and_comments() {
    let out = run(
        &[],
        "SELECT ';', 'x'';y'; -- ;\n/* ; */ SELECT 3; SELECT 4\n",
    );
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), ";|x';y\n3\n4\n");
}

#[test]
fn deep_expression_does_not_overflow_the_host_stack() {
    let expression = std::iter::repeat_n("1", 900).collect::<Vec<_>>().join("+");
    let out = run(&[], &format!("SELECT {expression};\n"));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "900\n");
}

// Expected outputs below match SQLite 3.45.1's shell, apart from the banner and the prompts.
#[test]
fn interactive_prompts_and_error_prefixes() {
    let out = run(
        &["-interactive"],
        "SELECT 1;\nSELECT\n2;\nSELECT nope;\n.quit\nSELECT 3;\n",
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!(
            "Mica {} (SQLite 3.45.1 compatible)\nEnter \".help\" for usage hints.\n\
             mica> 1\nmica>  ...> 2\nmica> mica> ",
            env!("CARGO_PKG_VERSION")
        )
    );
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.starts_with("Parse error: no such column: nope\n"),
        "{err}"
    );
    // End of input prints a newline after the prompt.
    let out = run(&["-interactive"], "");
    assert!(String::from_utf8(out.stdout).unwrap().ends_with("mica> \n"));
}
#[test]
fn sql_arguments_and_cmd_options() {
    // SQL arguments replace standard input and stop at the first error with its result code.
    let out = run(
        &[
            ":memory:",
            "CREATE TABLE t(a UNIQUE)",
            "INSERT INTO t VALUES(1),(1)",
            "SELECT 2",
        ],
        "SELECT 9;\n",
    );
    assert_eq!(out.status.code(), Some(19));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "Error: stepping, UNIQUE constraint failed: t.a (19)\n"
    );
    let out = run(&[":memory:", "SELECT 1", ".quit", "SELECT 2"], "");
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "1\n");
    // Without -bail, an error or .quit in -cmd does not end the shell.
    let out = run(&["-cmd", "SELECT nope", "-cmd", ".quit"], "SELECT 1;\n");
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "1\n");
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .starts_with("Error: in prepare, no such column: nope\n")
    );
    let out = run(&["-bail", "-cmd", ".bogus"], "SELECT 1;\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "Error: unknown command or invalid arguments:  \"bogus\". Enter \".help\" for help\n"
    );
}
#[test]
fn bail_header_and_nullvalue_options() {
    let out = run(
        &["-bail", "-header", "-nullvalue", "NIL"],
        "SELECT NULL AS n, 1 AS one;\nSELECT nope;\nSELECT 2;\n",
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "n|one\nNIL|1\n");
    let out = run(
        &["--quote", "-noheader"],
        ".bail on\nSELECT NULL;\n.mode bad\nSELECT 2;\n",
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "NULL\n");
    let out = run(&["-nullvalue"], "");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "mica: Error: missing argument to -nullvalue\n"
    );
}
#[cfg(unix)]
#[test]
fn bytes_that_are_not_utf8_and_unopenable_files() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let mica = env!("CARGO_BIN_EXE_mica");
    // O2 passes argv bytes through and stores raw text bytes. Mica's &str API
    // must reject non-UTF-8 SQL instead of silently storing U+FFFD.
    let out = Command::new(mica)
        .arg(":memory:")
        .arg("SELECT 1;")
        .arg(OsString::from_vec(b"SELECT length('a\xffb'), 2;".to_vec()))
        .arg("SELECT 3;")
        .output()
        .unwrap();
    assert_eq!(
        (out.status.code(), out.stdout.as_slice()),
        (Some(1), b"1\n3\n".as_slice()),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stderr, b"Error: in prepare, non-UTF-8 input\n");
    // A database name that is not UTF-8 cannot go through the Vfs: an open error, not a panic.
    let out = Command::new(mica)
        .arg(OsString::from_vec(
            b"/nonexistent-dir/db\xff.sqlite".to_vec(),
        ))
        .arg("SELECT 1;")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "Error: unable to open database \"/nonexistent-dir/db\u{fffd}.sqlite\": unable to open database file\n"
    );
    // The message of shell.c's open_db for a file that cannot be opened.
    let out = run(&["/nonexistent-dir/x.db"], "SELECT 1;\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "Error: unable to open database \"/nonexistent-dir/x.db\": unable to open database file\n"
    );
    // A byte that is not UTF-8 on standard input does not stop the shell.
    let mut child = Command::new(mica)
        .arg("-batch")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"SELECT 1;\nSELECT 'a\xffb';\nSELECT 3;\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "1\n3\n");
    assert_eq!(out.stderr, b"Parse error near line 2: non-UTF-8 input\n");
}

fn run_bytes(args: &[&str], sql: &[u8]) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mica"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(e) = child.stdin.take().unwrap().write_all(sql) {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    child.wait_with_output().unwrap()
}

#[test]
fn non_utf8_statements_preserve_valid_neighbors_and_multiline_boundaries() {
    let out = run_bytes(
        &["-batch"],
        b"CREATE TABLE t(v);\nINSERT INTO t VALUES('ok');\n\
          INSERT INTO t VALUES('left\n\xff; SELECT 99;\nright'); SELECT 2;\n\
          SELECT count(*), hex(v) FROM t;\n\
          SELECT 4; INSERT INTO t VALUES('bad\xff'); SELECT 5;\n\
          /* \xff */ INSERT INTO t VALUES('also bad'); SELECT 6;\n\
          SELECT hex(v) FROM t;\nSELECT '\xff'",
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"2\n1|6F6B\n4\n5\n6\n6F6B\n");
    assert_eq!(
        out.stderr,
        b"Parse error near line 3: non-UTF-8 input\n\
          Parse error near line 7: non-UTF-8 input\n\
          Parse error near line 8: non-UTF-8 input\n\
          Parse error near line 10: non-UTF-8 input\n"
    );
}

#[test]
fn non_utf8_trigger_is_rejected_as_a_whole_and_x1_does_not_bail() {
    let out = run_bytes(
        &["-batch"],
        b"CREATE TABLE t(v); CREATE TABLE log(v);\n\
          CREATE TRIGGER bad AFTER INSERT ON t BEGIN\n\
          INSERT INTO log VALUES('bad\xff');\n\
          INSERT INTO log VALUES('tail');\nEND;\n\
          INSERT INTO t VALUES('valid');\nSELECT v FROM t; SELECT count(*) FROM log;\n",
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"valid\n0\n");
    assert_eq!(out.stderr, b"Parse error near line 2: non-UTF-8 input\n");
    let out = run_bytes(
        &["-batch", "-bail"],
        b"SELECT 1; SELECT '\xff'; SELECT 2;\nSELECT 3;\n",
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"1\n2\n3\n");
    let out = run_bytes(&["-interactive"], b"SELECT '\xff';\nSELECT 2;\n.quit\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"Parse error: non-UTF-8 input\n");
    assert!(out.stdout.ends_with(b"mica> 2\nmica> "));
}

#[cfg(unix)]
#[test]
fn non_utf8_arguments_and_cmd_keep_failure_status_and_continue() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let mica = env!("CARGO_BIN_EXE_mica");
    for cmd in [false, true] {
        let mut child = Command::new(mica);
        if cmd {
            child.arg("-cmd");
        } else {
            child.arg(":memory:");
        }
        child.arg(OsString::from_vec(
            b"SELECT 1; SELECT '\xff'; SELECT 2;".to_vec(),
        ));
        if cmd {
            child.args(["-cmd", "SELECT 3;", ":memory:"]);
        }
        let out = child.arg("SELECT 4;").output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            out.stdout,
            if cmd {
                b"1\n2\n3\n4\n".as_slice()
            } else {
                b"1\n2\n4\n"
            }
        );
        assert_eq!(out.stderr, b"Error: in prepare, non-UTF-8 input\n");
    }
    let out = Command::new(mica)
        .args(["-bail", ":memory:"])
        .arg(OsString::from_vec(b"SELECT '\xff';".to_vec()))
        .arg("SELECT 9;")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"9\n");
}

#[cfg(unix)]
#[test]
fn closed_stdout_stops_before_trailing_dml_like_o2() {
    use std::{fs, io, os::unix::process::ExitStatusExt, path::Path};
    let root = std::env::temp_dir().join(format!("mica-cli-epipe-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("e"), []).unwrap();
    let oracle = fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.oracles/build/sqlite3"),
    )
    .unwrap();
    let input = b"CREATE TABLE t(x);\nINSERT INTO t VALUES(1);\nSELECT 1;\nUPDATE t SET x=99;\n";
    let mut contents = Vec::new();
    for (name, exe) in [
        ("mica", Path::new(env!("CARGO_BIN_EXE_mica"))),
        ("o2", oracle.as_path()),
    ] {
        let (reader, writer) = io::pipe().unwrap();
        drop(reader);
        let db = root.join(format!("{name}.db"));
        let mut child = Command::new(exe)
            .args(["-init", "e", "-batch"])
            .arg(&db)
            .current_dir(&root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(writer)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Err(e) = child.stdin.take().unwrap().write_all(input) {
            assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
        }
        let output = child.wait_with_output().unwrap();
        assert!(output.stderr.is_empty(), "{name}: {:?}", output.stderr);
        if name == "mica" {
            assert_eq!(output.status.code(), Some(141));
        } else {
            assert_eq!(output.status.signal(), Some(13));
        }
        let query = Command::new(&oracle)
            .args(["-init", "e"])
            .arg(&db)
            .arg("SELECT x FROM t;")
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(query.status.success(), "{:?}", query.stderr);
        assert!(query.stderr.is_empty());
        assert_eq!(query.stdout, b"1\n", "{name}: trailing DML ran");
        contents.push(query.stdout);
    }
    assert_eq!(contents[0], contents[1]);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn terminal_timer_and_prompt_order_match_o2() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("python3")
        .arg(root.join("tests/fixtures/cli_pty.py"))
        .arg(env!("CARGO_BIN_EXE_mica"))
        .arg(root.join(".oracles/build/sqlite3"))
        .output()
        .unwrap();
    if output.status.code() == Some(77) {
        eprintln!("SKIPPED: {}", String::from_utf8_lossy(&output.stdout));
        return;
    }
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn x1_exit_status_checks_observable_low_eight_bits() {
    for code in [256, 512, -256, 257, -255, 258, -254] {
        let sql = format!("SELECT '\u{fffd}';\n.exit {code}\nSELECT 9;\n");
        let input = sql
            .as_bytes()
            .windows(3)
            .position(|w| w == [239, 191, 189])
            .unwrap();
        let mut bytes = sql.into_bytes();
        bytes.splice(input..input + 3, [255]);
        let out = run_bytes(&["-batch"], &bytes);
        assert_eq!(
            out.status.code(),
            Some(if code & 255 == 0 { 1 } else { code & 255 }),
            "exit {code}"
        );
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, b"Parse error near line 1: non-UTF-8 input\n");
    }
}

#[cfg(unix)]
#[test]
fn exact_full_bulk_write_stops_same_group_trailing_insert() {
    use std::{fs, io, os::unix::process::ExitStatusExt, path::Path};
    let root = std::env::temp_dir().join(format!("mica-cli-bulk-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let oracle = fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.oracles/build/sqlite3"),
    )
    .unwrap();
    for (name, exe) in [
        ("mica", Path::new(env!("CARGO_BIN_EXE_mica"))),
        ("o2", oracle.as_path()),
    ] {
        let db = root.join(format!("{name}.db"));
        let (reader, writer) = io::pipe().unwrap();
        drop(reader);
        let mut child = Command::new(exe)
            .args(["-batch", "-newline", ""])
            .arg(&db)
            .stdin(Stdio::piped())
            .stdout(writer)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(
                b"CREATE TABLE t(x);\nSELECT printf('%4096s',''); INSERT INTO t VALUES(7);\n",
            )
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.stderr.is_empty());
        if name == "mica" {
            assert_eq!(out.status.code(), Some(141));
        } else {
            assert_eq!(out.status.signal(), Some(13));
        }
        let out = Command::new(&oracle)
            .arg(&db)
            .arg("SELECT count(*) FROM t;")
            .output()
            .unwrap();
        assert_eq!(out.stdout, b"0\n", "{name}: trailing insert ran");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn dump_bytes_and_sqlite_roundtrip_preserve_original_database() {
    use std::{fs, path::Path};
    let root = std::env::temp_dir().join(format!("mica-cli-roundtrip-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let oracle = fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.oracles/build/sqlite3"),
    )
    .unwrap();
    let original = root.join("original.db");
    let restored = root.join("restored.db");
    let sql = "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,x TEXT,y BLOB);\
        INSERT INTO t(x,y) VALUES('a',x'00ff'),('quote''s'||char(10)||'line',x'41');\
        INSERT INTO t(id,x) VALUES(10,'removed'); DELETE FROM t WHERE id=10;\
        CREATE INDEX i ON t(x); CREATE VIEW v AS SELECT x FROM t;\
        CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;";
    let created = Command::new(&oracle)
        .arg(&original)
        .arg(sql)
        .output()
        .unwrap();
    assert!(created.status.success(), "{created:?}");
    let expected = Command::new(&oracle)
        .arg(&original)
        .arg(".dump")
        .output()
        .unwrap();
    let actual = Command::new(env!("CARGO_BIN_EXE_mica"))
        .arg(&original)
        .arg(".dump")
        .output()
        .unwrap();
    assert!(actual.status.success(), "{actual:?}");
    assert!(actual.stderr.is_empty());
    assert_eq!(actual.stdout, expected.stdout);
    let mut replay = Command::new(&oracle)
        .arg(&restored)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    replay
        .stdin
        .take()
        .unwrap()
        .write_all(&actual.stdout)
        .unwrap();
    let replay = replay.wait_with_output().unwrap();
    assert!(replay.status.success(), "{replay:?}");
    assert!(replay.stderr.is_empty());
    let restored = Command::new(&oracle)
        .arg(restored)
        .arg(".dump")
        .output()
        .unwrap();
    assert_eq!(restored.stdout, expected.stdout);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn x1_cmd_exit_status_cannot_wrap_to_success() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    for code in [256, 512, -256, 258] {
        let out = Command::new(env!("CARGO_BIN_EXE_mica"))
            .arg("-cmd")
            .arg(OsString::from_vec(b"SELECT '\xff';".to_vec()))
            .arg("-cmd")
            .arg(format!(".exit {code}"))
            .arg(":memory:")
            .arg("SELECT 9;")
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(if code & 255 == 0 { 1 } else { code & 255 })
        );
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, b"Error: in prepare, non-UTF-8 input\n");
    }
}
