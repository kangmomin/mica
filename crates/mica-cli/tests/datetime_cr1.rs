#![cfg(unix)]

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{BufWriter, Write},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

const SQL: &str = "SELECT datetime('2000-01-01','localtime');";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn o2() -> PathBuf {
    std::env::var_os("MICA_O2")
        .map(PathBuf::from)
        .unwrap_or_else(|| root().join(".oracles/build/sqlite3"))
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = root().join(format!(
            "target/datetime-cr1-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn tzif(path: &std::path::Path, transitions: i32) {
    let mut file = BufWriter::new(File::create(path).unwrap());
    tzif_block(&mut file, 0, false, transitions);
    file.flush().unwrap();
}

fn tzif_block(file: &mut impl Write, version: u8, wide: bool, transitions: i32) {
    file.write_all(b"TZif").unwrap();
    file.write_all(&[version]).unwrap();
    file.write_all(&[0; 15]).unwrap();
    for count in [0_i32, 0, 0, transitions, 1, 4] {
        file.write_all(&count.to_be_bytes()).unwrap();
    }
    for t in 0..transitions {
        if wide {
            file.write_all(&i64::from(t).to_be_bytes()).unwrap();
        } else {
            file.write_all(&t.to_be_bytes()).unwrap();
        }
    }
    for _ in 0..transitions {
        file.write_all(&[0]).unwrap();
    }
    file.write_all(&3600_i32.to_be_bytes()).unwrap();
    file.write_all(b"\0\0ABC\0").unwrap();
}

fn limited(exe: PathBuf, zone: &std::path::Path, limit_kib: &str) -> Output {
    Command::new("bash")
        .args([
            "-c",
            "ulimit -c 0; ulimit -v \"$1\"; exec \"$2\" -batch :memory: \"$3\"",
            "tzif-test",
            limit_kib,
        ])
        .arg(exe)
        .arg(SQL)
        .env("TZ", zone)
        .env_remove("TZDIR")
        .output()
        .unwrap()
}

fn success(output: &Output, expected: &[u8]) {
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stderr, b"");
    assert_eq!(output.stdout, expected);
}

#[test]
fn non_utf8_timezone_environment_and_paths() {
    let fixture = Fixture::new();
    let raw_dir = fixture.0.join(OsStr::from_bytes(b"directory-\xff"));
    fs::create_dir(&raw_dir).unwrap();
    let ascii_zone = fixture.0.join("AsciiZone");
    let raw_zone = raw_dir.join(OsStr::from_bytes(b"Zone-\xfe"));
    tzif(&ascii_zone, 0);
    tzif(&raw_zone, 0);
    // Expected values are checked by this O2 command for each raw environment:
    // TZ=<bytes> TZDIR=<bytes> sqlite3 -batch <database> "SELECT ..." (SQL above).
    let cases = [
        (
            OsStr::new(":"),
            raw_dir.as_os_str(),
            "2000-01-01 00:00:00\n",
        ),
        (
            ascii_zone.as_os_str(),
            raw_dir.as_os_str(),
            "2000-01-01 01:00:00\n",
        ),
        (
            OsStr::from_bytes(b"Zone-\xfe"),
            raw_dir.as_os_str(),
            "2000-01-01 01:00:00\n",
        ),
        (
            raw_zone.as_os_str(),
            OsStr::from_bytes(b"\xff"),
            "2000-01-01 01:00:00\n",
        ),
        (
            OsStr::new("UTC0"),
            OsStr::from_bytes(b"\xff"),
            "2000-01-01 00:00:00\n",
        ),
        (
            OsStr::from_bytes(b"\xffABC0"),
            raw_dir.as_os_str(),
            "2000-01-01 00:00:00\n",
        ),
        (
            OsStr::from_bytes(b"ABC\xff0"),
            raw_dir.as_os_str(),
            "2000-01-01 00:00:00\n",
        ),
    ];
    let database = fixture.0.join("zone.db");
    for (tz, dir, expected) in cases {
        for db in [OsStr::new(":memory:"), database.as_os_str()] {
            for exe in [o2(), PathBuf::from(env!("CARGO_BIN_EXE_mica"))] {
                let output = Command::new(exe)
                    .args([OsStr::new("-batch"), db, OsStr::new(SQL)])
                    .env("TZ", tz)
                    .env("TZDIR", dir)
                    .output()
                    .unwrap();
                success(&output, expected.as_bytes());
            }
        }
    }
}

#[test]
fn large_tzif_with_bounded_address_space() {
    let fixture = Fixture::new();
    let zone = fixture.0.join("LargeValidZone");
    tzif(&zone, 3_000_000);
    assert_eq!(fs::metadata(&zone).unwrap().len(), 15_000_054);
    let run = |exe: PathBuf, limit: &str| {
        // O2 command: TZ=<zone> bash -c 'ulimit -c 0; ulimit -v 65536;
        // exec <pinned-sqlite3> -batch :memory: "SELECT ..."'.
        Command::new("bash")
            .args([
                "-c",
                "ulimit -c 0; ulimit -v \"$1\"; exec \"$2\" -batch :memory: \"$3\"",
                "tzif-test",
                limit,
            ])
            .arg(exe)
            .arg(SQL)
            .env("TZ", &zone)
            .env_remove("TZDIR")
            .output()
            .unwrap()
    };
    success(&run(o2(), "65536"), b"2000-01-01 01:00:00\n");
    success(
        &run(PathBuf::from(env!("CARGO_BIN_EXE_mica")), "65536"),
        b"2000-01-01 01:00:00\n",
    );
    // 16 MiB cannot hold the decoded tables; allocation failure
    // must be an ordinary SQL error, never SIGABRT or an incorrect UTC fallback.
    let failed = run(PathBuf::from(env!("CARGO_BIN_EXE_mica")), "16384");
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert!(failed.stdout.is_empty(), "{failed:?}");
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("local time unavailable"),
        "{failed:?}"
    );
}

#[test]
fn sparse_non_tzif_uses_utc_with_bounded_address_space() {
    let fixture = Fixture::new();
    let zone = fixture.0.join("SparseNonTzif");
    File::create(&zone).unwrap().set_len(1 << 30).unwrap();
    // O2 reads the magic before allocating: a 1 GiB ordinary file falls back
    // to UTC even with a 256 MiB address-space limit (plan §2.4.1(b)).
    for exe in [o2(), PathBuf::from(env!("CARGO_BIN_EXE_mica"))] {
        success(&limited(exe, &zone, "262144"), b"2000-01-01 00:00:00\n");
    }
}

#[test]
fn large_v2_tzif_with_bounded_address_space() {
    let fixture = Fixture::new();
    let zone = fixture.0.join("LargeV2Zone");
    let mut file = BufWriter::new(File::create(&zone).unwrap());
    tzif_block(&mut file, b'2', false, 3_000_000);
    tzif_block(&mut file, b'2', true, 3_000_000);
    file.write_all(b"\n<+01>-1\n").unwrap();
    file.flush().unwrap();
    assert_eq!(fs::metadata(&zone).unwrap().len(), 42_000_117);
    // CR2 edge v2big.py: both blocks must be validated, but only the second
    // block's tables are retained. Pinned O2 succeeds at 64 MiB.
    for exe in [o2(), PathBuf::from(env!("CARGO_BIN_EXE_mica"))] {
        success(&limited(exe, &zone, "65536"), b"2000-01-01 01:00:00\n");
    }
    // Release Mica's measured floor is 32048 KiB; allow 4 MiB above it.
    success(
        &limited(PathBuf::from(env!("CARGO_BIN_EXE_mica")), &zone, "36144"),
        b"2000-01-01 01:00:00\n",
    );
}

#[test]
fn declared_tzif_blocks_larger_than_file_fail_cleanly_with_bounded_address_space() {
    let fixture = Fixture::new();
    let zone = fixture.0.join("TruncatedLargeZone");
    for (version, retained) in [(0, false), (b'2', false), (b'2', true)] {
        let mut bytes = Vec::new();
        tzif_block(&mut bytes, version, false, 0);
        let count_offset = if retained {
            let second = bytes.len();
            tzif_block(&mut bytes, version, true, 0);
            second + 32
        } else {
            32
        };
        bytes[count_offset..count_offset + 4].copy_from_slice(&3_000_000_i32.to_be_bytes());
        bytes.resize(1024, 0);
        fs::write(&zone, &bytes).unwrap();
        assert_eq!(fs::metadata(&zone).unwrap().len(), 1024);
        let failed = limited(PathBuf::from(env!("CARGO_BIN_EXE_mica")), &zone, "16384");
        assert_eq!(failed.status.code(), Some(1), "{failed:?}");
        assert!(failed.stdout.is_empty(), "{failed:?}");
        assert!(
            String::from_utf8_lossy(&failed.stderr).contains("local time unavailable"),
            "{failed:?}"
        );
    }
}

#[test]
fn fractional_seconds_match_o2() {
    let output = Command::new("python3")
        .arg(root().join("tests/datetime_fraction_matrix.py"))
        .args(["--mica", env!("CARGO_BIN_EXE_mica"), "--o2"])
        .arg(o2())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
