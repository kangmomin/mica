//! Mica shell core: SQLite 3.45.1 shell.c behavior over the public engine API.
#![forbid(unsafe_code)]
mod columnar;
mod db;
mod dump;
mod help;
mod import;
mod input;
mod meta;
mod render;
mod schema;
mod state;
mod text;
mod vfs;
use state::{Mode, ShellState, diagnostic, setting};
use std::io::{self, BufReader, IsTerminal, Write};
const VERSION: &str = concat!(
    "Mica ",
    env!("CARGO_PKG_VERSION"),
    " (SQLite 3.45.1 compatible)"
);
const USAGE: &str = r#"Usage: mica [OPTIONS] [FILENAME [SQL...]]
FILENAME is the name of a database file, created if it does not exist; the
default is a transient in-memory database. SQL arguments run in turn instead
of standard input.
OPTIONS include:
   -ascii               set output mode to 'ascii'
   -bail                stop after hitting an error
   -batch               force batch I/O
   -box                 set output mode to 'box'
   -cmd COMMAND         run "COMMAND" before reading stdin
   -column              set output mode to 'column'
   -csv                 set output mode to 'csv'
   -echo                print inputs before execution
   -[no]header          turn headers on or off
   -help                show this message
   -html                set output mode to 'html'
   -init FILENAME       read/process named file
   -interactive         force interactive I/O
   -json                set output mode to 'json'
   -line                set output mode to 'line'
   -list                set output mode to 'list'
   -markdown            set output mode to 'markdown'
   -newline SEP         set output row separator. Default '\n'
   -nullvalue TEXT      set text string for NULL values. Default ''
   -quote               set output mode to 'quote'
   -separator SEP       set output column separator. Default '|'
   -table               set output mode to 'table'
   -tabs                set output mode to 'tabs'
   -version             show the Mica version
"#;
// Keep refusal policy in data rather than a second option-dispatch chain.
const REFUSED_OPTIONS: &[&[u8]] = &[
    b"safe",
    b"memtrace",
    b"mmap",
    b"vfs",
    b"zip",
    b"append",
    b"deserialize",
    b"maxsize",
    b"nofollow",
    b"lookaside",
    b"pagecache",
    b"heap",
    b"sorterref",
    b"stats",
    b"A",
    b"eqp",
    b"eqpfull",
    b"scanstats",
    b"nonce",
    b"unsafe-testing",
    b"backslash",
    b"pcachetrace",
];
fn main() {
    let status = match entry() {
        Ok(status) => status,
        Err(e) => {
            let _ = diagnostic(&[b"Error: ", e.to_string().as_bytes(), b"\n"]);
            1
        }
    };
    state::finish_output();
    std::process::exit(status);
}
fn option(arg: &[u8]) -> Option<&[u8]> {
    let rest = arg.strip_prefix(b"-")?;
    Some(rest.strip_prefix(b"-").unwrap_or(rest))
}
fn missing(arg: &[u8]) -> io::Result<i32> {
    diagnostic(&[b"mica: Error: missing argument to ", arg, b"\n"])?;
    Ok(1)
}
fn entry() -> io::Result<i32> {
    let mut args = Vec::new();
    for arg in std::env::args_os().skip(1) {
        args.push(arg.into_encoded_bytes());
    }
    let mut shell = ShellState::new(b":memory:".to_vec());
    let result = run(&mut shell, args);
    result.map(|code| {
        if code & 255 == 0 && shell.invalid_input {
            1
        } else {
            code
        }
    })
}
fn run(shell: &mut ShellState, args: Vec<Vec<u8>>) -> io::Result<i32> {
    shell.interactive = io::stdin().is_terminal();
    let mut name = None;
    let mut commands = Vec::new();
    let mut init = None;
    let mut end = args.len();
    let mut i = 0;
    // First pass (shell.c:29003-29149): database, init and early settings only.
    while i < args.len() {
        let arg = &args[i];
        if i > end || option(arg).is_none() {
            if name.is_none() {
                name = Some(arg.clone());
            } else {
                commands.push(arg.clone());
            }
            i += 1;
            continue;
        }
        let opt = option(arg).unwrap_or_default();
        match opt {
            b"" => end = i,
            b"separator" | b"nullvalue" | b"newline" | b"cmd" | b"init" | b"threadsafe" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return missing(arg);
                };
                if opt == b"init" {
                    init = Some(value.clone());
                }
            }
            b"batch" => shell.interactive = false,
            b"bail" => shell.bail = true,
            b"readonly" => {
                diagnostic(&[b"mica: -readonly is not supported\n"])?;
                return Ok(1);
            }
            opt if REFUSED_OPTIONS.contains(&opt) => {
                diagnostic(&[b"mica: -", opt, b" is not supported\n"])?;
                return Ok(1);
            }
            _ => {}
        }
        i += 1;
    }
    let default_name = name.is_none();
    if let Some(name) = name {
        shell.open.name = name;
    }
    if db::path(&shell.open.name).exists() && !shell.open_db(false)? {
        return Ok(1);
    }
    if let Some(init) = init {
        match std::fs::File::open(db::path(&init)) {
            Ok(file) => {
                if shell.interactive {
                    diagnostic(&[b"-- Loading resources from ", &init, b"\n"])?;
                }
                let rc = shell.process_input(&mut BufReader::new(file), false, 0)?;
                if let Some(code) = shell.exit {
                    return Ok(code);
                }
                if rc != 0 && shell.bail {
                    return Ok(1);
                }
            }
            Err(_) => {
                diagnostic(&[b"cannot open: \"", &init, b"\"\n"])?;
                if shell.bail {
                    return Ok(1);
                }
            }
        }
    }
    // Second pass applies modes at the point encountered and executes -cmd inline.
    i = 0;
    while i < end {
        let arg = &args[i];
        let Some(opt) = option(arg) else {
            i += 1;
            continue;
        };
        match opt {
            b"init" => i += 1,
            // shell.c:29322: also skip the argument after N.
            b"threadsafe" => i += 2,
            b"utf8" | b"no-utf8" => {}
            b"html" => shell.settings.mode = Mode::Html,
            b"list" => shell.settings.mode = Mode::List,
            b"line" => shell.settings.mode = Mode::Line,
            b"column" => shell.settings.mode = Mode::Column,
            b"json" => shell.settings.mode = Mode::Json,
            b"markdown" => shell.settings.mode = Mode::Markdown,
            b"table" => shell.settings.mode = Mode::Table,
            b"box" => shell.settings.mode = Mode::Box,
            b"quote" => {
                shell.settings.mode = Mode::Quote;
                shell.settings.col_sep = b",".to_vec();
                shell.settings.row_sep = b"\n".to_vec();
            }
            b"csv" => {
                shell.settings.mode = Mode::Csv;
                shell.settings.col_sep = b",".to_vec();
            }
            b"ascii" => {
                shell.settings.mode = Mode::Ascii;
                shell.settings.col_sep = vec![31];
                shell.settings.row_sep = vec![30];
            }
            b"tabs" => {
                shell.settings.mode = Mode::List;
                shell.settings.col_sep = b"\t".to_vec();
                shell.settings.row_sep = b"\n".to_vec();
            }
            b"separator" | b"newline" | b"nullvalue" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return missing(arg);
                };
                match opt {
                    b"separator" => shell.settings.col_sep = setting(value),
                    b"newline" => shell.settings.row_sep = setting(value),
                    _ => shell.settings.null = setting(value),
                }
            }
            b"header" | b"noheader" => {
                shell.settings.headers = opt == b"header";
                shell.settings.header_set = true;
            }
            b"echo" => shell.echo = true,
            b"bail" | b"batch" => {}
            b"interactive" => shell.interactive = true,
            b"version" => {
                writeln!(crate::state::stdout(), "{VERSION}")?;
                return Ok(0);
            }
            b"help" => {
                diagnostic(&[USAGE.as_bytes()])?;
                return Ok(1);
            }
            b"cmd" => {
                i += 1;
                let Some(cmd) = args.get(i) else {
                    return missing(arg);
                };
                let rc = if cmd.starts_with(b".") {
                    shell.meta(cmd, 0)?
                } else {
                    shell.argument_sql(cmd, false)?
                };
                if let Some(code) = shell.exit {
                    return Ok(code);
                }
                if rc != 0 && shell.bail {
                    return Ok(if rc == 2 { 0 } else { rc });
                }
            }
            _ => {
                diagnostic(&[
                    b"mica: Error: unknown option: -",
                    opt,
                    b"\nUse -help for a list of options.\n",
                ])?;
                return Ok(1);
            }
        }
        i += 1;
    }
    let mut status = 0;
    if !commands.is_empty() {
        for cmd in commands {
            let rc = if cmd.starts_with(b".") {
                shell.meta(&cmd, 0)?
            } else {
                shell.argument_sql(&cmd, true)?
            };
            if let Some(code) = shell.exit {
                status = code;
                break;
            }
            if rc != 0 {
                status = if rc == 2 { 0 } else { rc };
                break;
            }
        }
    } else {
        if shell.interactive {
            writeln!(
                crate::state::stdout(),
                "{VERSION}\nEnter \".help\" for usage hints."
            )?;
            if default_name && args.is_empty() {
                crate::state::stdout()
                    .write_all(b"Connected to a transient in-memory database.\n")?;
            }
        }
        let interactive = shell.interactive;
        status = shell.process_input(&mut io::stdin().lock(), interactive, 0)?;
    }
    if let Some(code) = shell.exit {
        status = code;
    }
    shell.close_db()?;
    Ok(status)
}
