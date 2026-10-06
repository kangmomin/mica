//! The command line shared by the runner binaries: `NAME [--show N] FILE_OR_DIR...` runs every `*.test`
//! script found (directories recursively, in name order), each on a fresh connection from `open`, and
//! prints one line per script and a total; the exit status is 1 if any record failed.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::{SltEngine, run_script};

fn collect(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(path)
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        entries.sort();
        for e in entries {
            collect(&e, out);
        }
    } else if path.extension().is_some_and(|e| e == "test") {
        out.push(path.to_path_buf());
    }
}

/// Runs the command line of the binary `name` with connections from `open`.
pub fn run<E: SltEngine>(name: &str, mut open: impl FnMut() -> Result<E, String>) -> ExitCode {
    let mut files = Vec::new();
    let mut show = 3usize;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--show" {
            show = args.next().and_then(|n| n.parse().ok()).unwrap_or(3);
        } else {
            collect(Path::new(&a), &mut files);
        }
    }
    let (mut commands, mut failed, mut skipped, mut clean) = (0usize, 0usize, 0usize, 0usize);
    for f in &files {
        let text = match std::fs::read(f) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => {
                println!("ERROR {}: {e}", f.display());
                continue;
            }
        };
        let mut engine = match open() {
            Ok(e) => e,
            Err(e) => {
                println!("ERROR {}: cannot open a connection: {e}", f.display());
                return ExitCode::FAILURE;
            }
        };
        let r = run_script(&mut engine, &f.display().to_string(), &text, "sqlite", show);
        commands += r.commands;
        failed += r.failed_records;
        skipped += r.skipped;
        clean += usize::from(r.failed_records == 0);
        println!(
            "{} {}: {} records, {} failed, {} skipped{}",
            if r.failed_records == 0 {
                "ok  "
            } else {
                "FAIL"
            },
            f.display(),
            r.commands,
            r.failed_records,
            r.skipped,
            if r.halted { ", halted" } else { "" }
        );
        for m in &r.messages {
            println!("     {m}");
        }
    }
    println!(
        "{name}: {} files ({} clean), {} records run, {} passed, {} failed, {} skipped",
        files.len(),
        clean,
        commands,
        commands - failed.min(commands),
        failed,
        skipped
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
