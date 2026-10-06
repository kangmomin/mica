//! Byte comparisons with the pinned SQLite shell (approved shell plan §7.1).
#![forbid(unsafe_code)]
#[cfg(unix)]
use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Root(PathBuf);
impl Root {
    fn new(case: &str, who: &str) -> io::Result<Self> {
        let root = env::temp_dir().join(format!(
            "mica-clitest-{}-{}-{case}-{who}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        Ok(Self(root))
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    if !src.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            fs::create_dir_all(&target)?;
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
fn lines(bytes: &[u8]) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut v: Vec<_> = bytes.split(|&c| c == b'\n').collect();
    if bytes.ends_with(b"\n") {
        v.pop();
    }
    v
}
fn optional(path: &Path) -> io::Result<Vec<u8>> {
    match fs::read(path) {
        Ok(b) => Ok(b),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}
#[cfg(unix)]
fn argument(b: &[u8]) -> OsString {
    OsString::from_vec(b.to_vec())
}
#[cfg(not(unix))]
fn argument(b: &[u8]) -> OsString {
    String::from_utf8_lossy(b).into_owned().into()
}
fn run(exe: &Path, root: &Path, args: &[OsString], input: Vec<u8>) -> io::Result<Output> {
    run_case(exe, root, args, input, None)
}
fn run_case(
    exe: &Path,
    root: &Path,
    args: &[OsString],
    input: Vec<u8>,
    case: Option<&Path>,
) -> io::Result<Output> {
    let enabled = |name| case.is_some_and(|p| p.join(name).exists());
    let merged = if enabled("merge") {
        Some(fs::File::create(root.join("clitest-merged"))?)
    } else {
        None
    };
    let stdout = if let Some(f) = &merged {
        Stdio::from(f.try_clone()?)
    } else if enabled("stdout-dev-full") {
        Stdio::from(fs::OpenOptions::new().write(true).open("/dev/full")?)
    } else {
        Stdio::piped()
    };
    let stderr = if let Some(f) = &merged {
        Stdio::from(f.try_clone()?)
    } else if enabled("stderr-dev-full") {
        Stdio::from(fs::OpenOptions::new().write(true).open("/dev/full")?)
    } else {
        Stdio::piped()
    };
    let mut child = Command::new(exe)
        .args(["-init", "clitest-empty-init"])
        .args(args)
        .current_dir(root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    let writer = std::thread::spawn(move || match stdin.write_all(&input) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        r => r,
    });
    let mut output = child.wait_with_output()?;
    if merged.is_some() {
        output.stdout = fs::read(root.join("clitest-merged"))?;
    }
    writer
        .join()
        .map_err(|_| io::Error::other("stdin writer panicked"))??;
    Ok(output)
}
fn setup(case: &Path, root: &Path) -> io::Result<()> {
    copy_tree(&case.join("files"), root)?;
    fs::write(root.join("clitest-empty-init"), [])?;
    for line in lines(&optional(&case.join("modes"))?) {
        if line.is_empty() {
            continue;
        }
        let text = std::str::from_utf8(line).map_err(io::Error::other)?;
        let (mode, name) = text
            .split_once(' ')
            .ok_or_else(|| io::Error::other("bad modes line"))?;
        let mode = u32::from_str_radix(mode, 8).map_err(io::Error::other)?;
        #[cfg(unix)]
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode))?;
        if mode & 0o222 == 0
            && fs::OpenOptions::new()
                .write(true)
                .open(root.join(name))
                .is_ok()
        {
            return Err(io::Error::other(format!(
                "readonly fixture {name} is writable; X3 fallback requires an unprivileged runner"
            )));
        }
    }
    Ok(())
}
fn prepare_header(line: &[u8]) -> Option<bool> {
    if line.starts_with(b"Parse error near line ")
        || line.starts_with(b"Parse error: ")
        || line.starts_with(b"Error: in prepare, ")
    {
        Some(true)
    } else if line.starts_with(b"Runtime error near line ")
        || line.starts_with(b"Runtime error: ")
        || line.starts_with(b"Error: stepping, ")
        || line.starts_with(b"Error:")
        || line.starts_with(b"Error near line ")
    {
        Some(false)
    } else {
        None
    }
}
fn module_line(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"/* ") else {
        return false;
    };
    if !rest.ends_with(b") */;") {
        return false;
    }
    let Some(end) = rest.iter().position(|&c| c == b'(') else {
        return false;
    };
    let name = &rest[..end];
    name.starts_with(b"pragma_")
        || [
            b"completion".as_slice(),
            b"fsdir",
            b"generate_series",
            b"json_each",
            b"json_tree",
        ]
        .contains(&name)
}
fn timer_line(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"Run Time: real ") else {
        return false;
    };
    let words: Vec<_> = rest.split(|&b| b == b' ').collect();
    fn number(b: &[u8], precision: usize) -> bool {
        let Some(dot) = b.iter().position(|&c| c == b'.') else {
            return false;
        };
        dot > 0
            && b.len() - dot - 1 == precision
            && b[..dot].iter().chain(&b[dot + 1..]).all(u8::is_ascii_digit)
    }
    words.len() == 5
        && words[1] == b"user"
        && words[3] == b"sys"
        && number(words[0], 3)
        && number(words[2], 6)
        && number(words[4], 6)
}
fn normalize(bytes: &[u8], flags: &[u8], oracle: bool, stderr: bool) -> Vec<u8> {
    let enabled = |name: &[u8]| flags.split(u8::is_ascii_whitespace).any(|x| x == name);
    let ls = lines(bytes);
    let mut keep = vec![true; ls.len()];
    let mut nearest = false;
    for (i, line) in ls.iter().enumerate() {
        if let Some(prep) = prepare_header(line) {
            nearest = prep;
        }
        let caret = line.starts_with(b" ")
            && [b"^--- error here".as_slice(), b"error here ---^"].contains(
                &line
                    .iter()
                    .position(|&c| c != b' ')
                    .map_or(b"".as_slice(), |n| &line[n..]),
            );
        if stderr && enabled(b"x2") && nearest && caret && i > 0 && ls[i - 1].starts_with(b"  ") {
            keep[i] = false;
            keep[i - 1] = false;
        }
        if !stderr
            && (enabled(b"banner") || enabled(b"x4"))
            && (line.starts_with(b"SQLite version ")
                || line.starts_with(b"SQLite 3.45.1 ")
                || line.starts_with(b"Mica ")
                || line.starts_with(b"3.45.1 2024-")
                || line.starts_with(b"gcc-")
                || line.starts_with(b"zlib version "))
        {
            keep[i] = false;
        }
    }
    if oracle && !stderr && enabled(b"x5") {
        let mut i = 0;
        while i < ls.len() {
            if !module_line(ls[i]) {
                i += 1;
                continue;
            }
            let start = i;
            while i < ls.len() && module_line(ls[i]) {
                i += 1;
            }
            if start == 0 || ls[start - 1].ends_with(b";") {
                keep[start..i].fill(false);
            }
        }
    }
    let mut result = Vec::new();
    for (i, line) in ls.iter().enumerate() {
        if !keep[i] {
            continue;
        }
        if enabled(b"timer") && timer_line(line) {
            result.extend_from_slice(b"Run Time: <measured>");
        } else {
            result.extend_from_slice(line);
        }
        if i + 1 < ls.len() || bytes.ends_with(b"\n") {
            result.push(b'\n');
        }
    }
    result
}
fn compare(label: &str, actual: &[u8], expected: &[u8]) -> Result<(), String> {
    if actual == expected {
        return Ok(());
    }
    let at = actual
        .iter()
        .zip(expected)
        .position(|(a, b)| a != b)
        .unwrap_or(actual.len().min(expected.len()));
    let range = at.saturating_sub(80)..(at + 240).min(actual.len());
    let other = at.saturating_sub(80)..(at + 240).min(expected.len());
    Err(format!(
        "{label}: mismatch at byte {at}, mica length {}, expected length {}\n mica {:?}\n expected {:?}",
        actual.len(),
        expected.len(),
        String::from_utf8_lossy(&actual[range]),
        String::from_utf8_lossy(&expected[other])
    ))
}
fn one(case: &Path, mica: &Path, o2: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let name = case
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid case name")?;
    if !name
        .bytes()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err("case name must be lowercase letters, digits, hyphens".into());
    }
    let args = if case.join("args0").exists() {
        let mut b = fs::read(case.join("args0"))?;
        if b.last() == Some(&0) {
            b.pop();
        }
        if b.is_empty() && fs::metadata(case.join("args0"))?.len() == 0 {
            Vec::new()
        } else {
            b.split(|&c| c == 0).map(argument).collect::<Vec<_>>()
        }
    } else {
        lines(&fs::read(case.join("args"))?)
            .into_iter()
            .map(argument)
            .collect()
    };
    let input = fs::read(case.join("stdin"))?;
    let flags = optional(&case.join("normalize"))?;
    let mr = Root::new(name, "mica")?;
    let or = Root::new(name, "o2")?;
    setup(case, &mr.0)?;
    setup(case, &or.0)?;
    let actual = run_case(mica, &mr.0, &args, input.clone(), Some(case))?;
    let fixed = case.join("expect-mica");
    let (expected_out, expected_err, expected_code) = if fixed.exists() {
        (
            fs::read(fixed.join("stdout"))?,
            fs::read(fixed.join("stderr"))?,
            fs::read_to_string(fixed.join("status"))?
                .trim()
                .parse::<i32>()?,
        )
    } else {
        let expected = run_case(o2, &or.0, &args, input, Some(case))?;
        if let Some(record) = env::var_os("CLITEST_RECORD_O2") {
            let dest = PathBuf::from(record).join(name);
            fs::create_dir_all(&dest)?;
            fs::write(dest.join("stdout"), &expected.stdout)?;
            fs::write(dest.join("stderr"), &expected.stderr)?;
            fs::write(
                dest.join("status"),
                format!("{}\n", expected.status.code().ok_or("O2 killed")?),
            )?;
            copy_tree(&or.0, &dest.join("files"))?;
        }
        (
            expected.stdout,
            expected.stderr,
            expected.status.code().ok_or("O2 killed by signal")?,
        )
    };
    compare(
        "stdout",
        &normalize(&actual.stdout, &flags, false, case.join("merge").exists()),
        &normalize(
            &expected_out,
            &flags,
            !fixed.exists(),
            case.join("merge").exists(),
        ),
    )?;
    compare(
        "stderr",
        &normalize(&actual.stderr, &flags, false, true),
        &normalize(&expected_err, &flags, !fixed.exists(), true),
    )?;
    if actual.status.code() != Some(expected_code) {
        return Err(format!(
            "status {:?}, expected {expected_code}",
            actual.status.code()
        )
        .into());
    }
    for entry in lines(&optional(&case.join("expect"))?) {
        if entry.is_empty() {
            continue;
        }
        let (kind, raw_name) = if let Some(name) = entry.strip_prefix(b"absent ") {
            ("absent", name)
        } else if let Some(name) = entry.strip_prefix(b"db ") {
            ("db", name)
        } else {
            ("file", entry.strip_prefix(b"file ").unwrap_or(entry))
        };
        let file_name = argument(raw_name);
        let name = String::from_utf8_lossy(raw_name);
        let path = mr.0.join(&file_name);
        match kind {
            "absent" => {
                if path.exists() {
                    return Err(format!("unexpected file {name}").into());
                }
                if !fixed.exists() && or.0.join(&file_name).exists() {
                    return Err(format!("O2 unexpectedly created {name}").into());
                }
            }
            "file" => {
                let expected = if fixed.exists() {
                    fixed.join("files").join(&file_name)
                } else {
                    or.0.join(&file_name)
                };
                compare(&name, &fs::read(path)?, &fs::read(expected)?)?;
            }
            "db" => {
                if !path.exists() {
                    return Err(format!("missing database {name}").into());
                }
                let dbargs = vec![argument(raw_name), argument(b".dump")];
                let got = run(o2, &mr.0, &dbargs, Vec::new())?;
                if !got.status.success() || !got.stderr.is_empty() {
                    return Err(format!(
                        "O2 could not query Mica database {name}: {:?}",
                        got.stderr
                    )
                    .into());
                }
                let want = if fixed.exists() {
                    fs::read(fixed.join("files").join(&file_name))?
                } else {
                    if !or.0.join(&file_name).exists() {
                        return Err(format!("O2 database missing: {name}").into());
                    }
                    let probe = run(o2, &or.0, &dbargs, Vec::new())?;
                    if !probe.status.success() || !probe.stderr.is_empty() {
                        return Err(format!(
                            "O2 could not query its database {name}: {:?}",
                            probe.stderr
                        )
                        .into());
                    }
                    probe.stdout
                };
                compare(&name, &got.stdout, &want)?;
            }
            _ => return Err(format!("unknown expect kind {kind}").into()),
        }
    }
    Ok(())
}
#[test]
fn shell_cases() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mica = fs::canonicalize(env!("CARGO_BIN_EXE_mica")).expect("Mica executable");
    let o2 = fs::canonicalize(manifest.join("../../.oracles/build/sqlite3"))
        .expect("build the pinned O2 oracle");
    let mut cases: Vec<_> = fs::read_dir(manifest.join("tests/cli"))
        .expect("cases directory")
        .map(|e| e.expect("case entry").path())
        .filter(|p| p.is_dir())
        .collect();
    cases.sort();
    let filter = env::var("CLITEST_FILTER").unwrap_or_default();
    let mut failed = Vec::new();
    let mut count = 0;
    for case in cases {
        if !case
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .contains(&filter)
        {
            continue;
        }
        count += 1;
        if let Err(e) = one(&case, &mica, &o2) {
            failed.push(format!("{}: {e}", case.display()));
        }
    }
    assert!(count > 0, "no matching cases");
    assert!(
        failed.is_empty(),
        "{} of {count} shell cases failed:\n{}",
        failed.len(),
        failed.join("\n\n")
    );
    eprintln!("{count} byte-comparing shell cases passed");
}
#[test]
fn normalization_keeps_messages_and_schema_literals() {
    let err = b"Parse error: no such column: a\nb.x\n  SELECT x;\n      ^--- error here\nRuntime error: bad\n  actual\n  ^--- error here\n";
    assert_eq!(
        normalize(err, b"x2", true, true),
        b"Parse error: no such column: a\nb.x\nRuntime error: bad\n  actual\n  ^--- error here\n"
    );
    let schema = b"CREATE TABLE t(x DEFAULT '\n/* json_each(x) */;\n');\n/* json_each(x) */;\n";
    assert_eq!(
        normalize(schema, b"x5", true, false),
        b"CREATE TABLE t(x DEFAULT '\n/* json_each(x) */;\n');\n"
    );
    let tab_caret = b"Parse error: bad\n  SELECT x;\n \t^--- error here\n";
    assert_eq!(normalize(tab_caret, b"x2", true, true), tab_caret);
    assert_eq!(
        normalize(b"Mica diagnostic\n", b"banner", false, true),
        b"Mica diagnostic\n"
    );
    assert_eq!(normalize(schema, b"x5", false, false), schema);
    let misleading_module = b"prefix\n/* json_each(x) */;\n";
    assert_eq!(
        normalize(misleading_module, b"x5", true, false),
        misleading_module
    );
    let malformed_timer = b"Run Time: real 0.00 user 0.000000 sys 0.000000\n";
    assert_eq!(
        normalize(malformed_timer, b"timer", true, false),
        malformed_timer
    );
    assert_eq!(
        normalize(
            b"Run Time: real 0.001 user 0.000000 sys 0.000001\n",
            b"timer",
            true,
            false
        ),
        b"Run Time: <measured>\n"
    );
}
