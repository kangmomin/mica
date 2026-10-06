//! The mica shell, using the public engine API exclusively.
#![forbid(unsafe_code)]

use mica_engine::{Connection, OpenOptions, ResultCode, Step, ValueRef};
use mica_storage::vfs::Vfs;
use mica_types::{Value, convert, functions};
use mica_vfs_os::{OsMemoryVfs, OsVfs};
use std::io::{self, BufRead, IsTerminal, Write};

const VERSION: &str = concat!(
    "Mica ",
    env!("CARGO_PKG_VERSION"),
    " (SQLite 3.45.1 compatible)"
);
const USAGE: &str = "\
Usage: mica [OPTIONS] [FILENAME [SQL...]]
FILENAME is the name of a database file, created if it does not exist; the
default is a transient in-memory database. SQL arguments run in turn instead
of standard input.
OPTIONS include:
   -bail                stop after hitting an error
   -batch               force batch I/O
   -cmd COMMAND         run \"COMMAND\" before reading stdin
   -[no]header          turn headers on or off
   -help                show this message
   -interactive         force interactive I/O
   -list                set output mode to 'list'
   -nullvalue TEXT      set text string for NULL values. Default ''
   -quote               set output mode to 'quote'
   -version             show the Mica version
";
const HELP: &str = "\
.bail on|off             Stop after hitting an error.  Default OFF
.exit                    Exit this program
.headers on|off          Turn display of headers on or off
.help                    Show this message
.mode list|quote         Set output mode
.nullvalue STRING        Use STRING in place of NULL values
.quit                    Exit this program
.schema ?PATTERN?        Show the CREATE statements matching PATTERN
.tables                  List names of tables and views
";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    List,
    Quote,
}
/// Where SQL came from, which selects the error format (shell.c runOneSqlLine and main).
#[derive(Clone, Copy)]
enum Source {
    Line(usize),
    Interactive,
    Argument,
}
struct Shell {
    mode: Mode,
    headers: bool,
    nullvalue: String,
    interactive: bool,
    bail: bool,
    failed: bool,
    /// Encoding failures survive -cmd's ordinary-error reset and permit later SQL arguments.
    invalid_input: bool,
    /// The result code of the last error, the exit status after a failed SQL argument.
    code: i32,
    quit: bool,
}
impl Default for Shell {
    fn default() -> Self {
        Self {
            mode: Mode::List,
            headers: false,
            nullvalue: String::new(),
            interactive: false,
            bail: false,
            failed: false,
            invalid_input: false,
            code: 0,
            quit: false,
        }
    }
}

fn main() {
    let status = match entry() {
        Ok(code) => code,
        Err(e) => {
            match e.downcast_ref::<mica_engine::Error>() {
                // shell.c open_db: 'Error: unable to open database "NAME": unable to open database file'.
                Some(e) if e.code == ResultCode::CantOpen => eprintln!("Error: {}", e.message),
                _ => eprintln!("Error: {e}"),
            }
            1
        }
    };
    std::process::exit(status);
}
fn entry() -> Result<i32, Box<dyn std::error::Error>> {
    // shell.c passes raw SQL bytes through. Keep them intact until validation:
    // the engine takes &str and cannot execute non-UTF-8 SQL without altering it.
    let mut args = std::env::args_os().skip(1);
    let bare = args.len() == 0;
    let mut shell = Shell::default();
    let mut interactive = None;
    let mut commands = Vec::new();
    let mut positional = Vec::new();
    while let Some(raw) = args.next() {
        let arg = raw.to_string_lossy();
        // Like shell.c, options may start with one or two dashes.
        let Some(option) = arg.strip_prefix('-').filter(|o| !o.is_empty()) else {
            positional.push(raw);
            continue;
        };
        let mut value = || {
            args.next()
                .ok_or_else(|| format!("missing argument to {arg}"))
        };
        match option.strip_prefix('-').unwrap_or(option) {
            "batch" => interactive = Some(false),
            "interactive" => interactive = Some(true),
            "bail" => shell.bail = true,
            "header" => shell.headers = true,
            "noheader" => shell.headers = false,
            "list" => shell.mode = Mode::List,
            "quote" => shell.mode = Mode::Quote,
            "nullvalue" => shell.nullvalue = value()?.to_string_lossy().into_owned(),
            "cmd" => commands.push(value()?.into_encoded_bytes()),
            "version" => {
                println!("{VERSION}");
                return Ok(0);
            }
            "help" => {
                print!("{USAGE}");
                return Ok(0);
            }
            _ => {
                return Err(
                    format!("unknown option: {arg}\nUse -help for a list of options.").into(),
                );
            }
        }
    }
    let mut positional = positional.into_iter();
    let path = positional
        .next()
        .map(|p| (p.to_string_lossy().into_owned(), p.to_str().is_some()));
    let arguments: Vec<_> = positional.map(|a| a.into_encoded_bytes()).collect();
    shell.interactive =
        arguments.is_empty() && interactive.unwrap_or_else(|| io::stdin().is_terminal());
    let notice = bare.then_some("Connected to a transient in-memory database.\n");
    match path {
        None => run(
            || Connection::open_in_memory_with(OsMemoryVfs::new()),
            ":memory:",
            shell,
            &commands,
            &arguments,
            notice,
        ),
        Some((path, _)) if path == ":memory:" => run(
            || Connection::open_in_memory_with(OsMemoryVfs::new()),
            &path,
            shell,
            &commands,
            &arguments,
            notice,
        ),
        Some((path, utf8)) => run(
            || {
                if !utf8 {
                    return Err(mica_engine::Error::new(
                        ResultCode::CantOpen,
                        "file name is not UTF-8",
                    ));
                }
                Connection::open(OsVfs, &path, OpenOptions::default())
            },
            &path,
            shell,
            &commands,
            &arguments,
            None,
        ),
    }
}
fn run<V: Vfs, F: Fn() -> mica_engine::Result<Connection<V>>>(
    open: F,
    name: &str,
    mut shell: Shell,
    commands: &[Vec<u8>],
    arguments: &[Vec<u8>],
    notice: Option<&str>,
) -> Result<i32, Box<dyn std::error::Error>> {
    let mut db = LazyConnection {
        connection: None,
        open,
        name: name.into(),
    };
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let status = shell.input(&mut db, commands, arguments, notice, &mut out);
    out.flush()?;
    if let Some(db) = db.connection {
        db.close()?;
    }
    status
}

struct LazyConnection<V: Vfs, F> {
    connection: Option<Connection<V>>,
    open: F,
    name: String,
}
impl<V: Vfs, F: Fn() -> mica_engine::Result<Connection<V>>> LazyConnection<V, F> {
    fn get(&mut self) -> mica_engine::Result<&Connection<V>> {
        if self.connection.is_none() {
            let connection = (self.open)().map_err(|e| match e.code {
                // sqlite3_open_v2 reports SQLITE_CANTOPEN with this message; shell.c names the file.
                ResultCode::CantOpen => mica_engine::Error::new(
                    ResultCode::CantOpen,
                    format!(
                        "unable to open database \"{}\": unable to open database file",
                        self.name
                    ),
                ),
                _ => e,
            })?;
            self.connection = Some(connection);
        }
        self.connection.as_ref().ok_or_else(|| {
            mica_engine::Error::new(
                mica_engine::ResultCode::Internal,
                "connection was not opened",
            )
        })
    }
}
impl Shell {
    /// shell.c main and process_input: -cmd commands, then the SQL arguments or standard input.
    fn input<V: Vfs, F: Fn() -> mica_engine::Result<Connection<V>>>(
        &mut self,
        db: &mut LazyConnection<V, F>,
        commands: &[Vec<u8>],
        arguments: &[Vec<u8>],
        notice: Option<&str>,
        out: &mut impl Write,
    ) -> Result<i32, Box<dyn std::error::Error>> {
        for command in commands {
            self.command(db, command, Source::Argument, out)?;
            if self.bail && (self.failed || self.invalid_input || self.quit) {
                return Ok(if self.quit { 0 } else { self.code });
            }
            // Without -bail, an error or .quit in -cmd does not end the shell.
            self.failed = false;
            self.quit = false;
        }
        if !arguments.is_empty() {
            for argument in arguments {
                self.command(db, argument, Source::Argument, out)?;
                if self.quit {
                    break;
                }
                if self.failed || (self.bail && self.invalid_input) {
                    return Ok(self.code);
                }
            }
            return Ok(i32::from(self.invalid_input));
        }
        if self.interactive {
            writeln!(out, "{VERSION}\nEnter \".help\" for usage hints.")?;
            out.write_all(notice.unwrap_or("").as_bytes())?;
        }
        let mut buffer = Vec::new();
        let mut startline = 1;
        let mut input = io::stdin().lock();
        let mut raw = Vec::new();
        let mut lineno = 0;
        while !(self.quit
            || (self.bail && (self.failed || self.invalid_input) && !self.interactive))
        {
            if self.interactive {
                out.write_all(if buffer.is_empty() {
                    b"mica> "
                } else {
                    b" ...> "
                })?;
                out.flush()?;
            }
            raw.clear();
            if input.read_until(b'\n', &mut raw)? == 0 {
                if self.interactive {
                    out.write_all(b"\n")?;
                }
                break;
            }
            if raw.last() == Some(&b'\n') {
                raw.pop();
                if raw.last() == Some(&b'\r') {
                    raw.pop();
                }
            }
            lineno += 1;
            if buffer.is_empty() && matches!(raw.first(), Some(b'.' | b'#')) {
                if raw.starts_with(b".") {
                    self.command(db, &raw, self.source(lineno), out)?;
                }
                continue;
            }
            if buffer.is_empty() {
                startline = lineno;
                let line = std::str::from_utf8(&raw)
                    .map_or_else(|_| raw.trim_ascii_start(), |s| s.trim_start().as_bytes());
                buffer.extend_from_slice(line);
            } else {
                buffer.push(b'\n');
                buffer.extend_from_slice(&raw);
            }
            let scan = scan_sql(&buffer);
            if scan.complete {
                let source = self.source(startline);
                self.sql_input(db, &buffer, source, out)?;
                buffer.clear();
            } else if !scan.significant && scan.plain {
                buffer.clear();
            }
        }
        if !buffer.is_empty() && !self.quit {
            let source = self.source(startline);
            self.sql_input(db, &buffer, source, out)?;
        }
        Ok(i32::from(self.failed || self.invalid_input))
    }
    fn source(&self, line: usize) -> Source {
        if self.interactive {
            Source::Interactive
        } else {
            Source::Line(line)
        }
    }
    fn command<V: Vfs, F: Fn() -> mica_engine::Result<Connection<V>>>(
        &mut self,
        db: &mut LazyConnection<V, F>,
        command: &[u8],
        source: Source,
        out: &mut impl Write,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if command.starts_with(b".") {
            match std::str::from_utf8(command) {
                Ok(command) => self.dot(db, command, out)?,
                Err(_) => self.non_utf8(source),
            }
        } else {
            self.sql_input(db, command, source, out)?;
        }
        Ok(())
    }
    fn non_utf8(&mut self, source: Source) {
        let failed = self.failed;
        self.error(
            true,
            source,
            &mica_engine::Error::new(ResultCode::Error, "non-UTF-8 input"),
        );
        self.failed = failed;
        self.invalid_input = true;
    }
    fn sql_input<V: Vfs, F: Fn() -> mica_engine::Result<Connection<V>>>(
        &mut self,
        db: &mut LazyConnection<V, F>,
        input: &[u8],
        mut source: Source,
        out: &mut impl Write,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if let Ok(sql) = std::str::from_utf8(input) {
            self.sql(db.get()?, sql, source, out)?;
            return Ok(());
        }
        // Split raw bytes with the same quote/comment/trigger scanner as stdin.
        // Reject a whole malformed statement, while retaining valid neighbors.
        let mut tail = input;
        while !tail.is_empty() {
            let end = scan_sql(tail).first_end.unwrap_or(tail.len());
            let (statement, rest) = tail.split_at(end);
            match std::str::from_utf8(statement) {
                Ok(sql) => {
                    let earlier_failure = std::mem::take(&mut self.failed);
                    self.sql(db.get()?, sql, source, out)?;
                    let failed = self.failed;
                    self.failed |= earlier_failure;
                    if failed || self.quit {
                        break;
                    }
                }
                Err(_) => self.non_utf8(source),
            }
            if self.bail && !self.interactive && self.invalid_input {
                break;
            }
            if let Source::Line(line) = &mut source {
                *line += statement.iter().filter(|b| **b == b'\n').count();
            }
            tail = rest;
        }
        Ok(())
    }
    fn error(&mut self, prepare: bool, source: Source, e: &mica_engine::Error) {
        self.failed = true;
        self.code = e.code.code();
        let code = if e.code == ResultCode::Error {
            String::new()
        } else {
            format!(" ({})", e.code.code())
        };
        let message = &e.message;
        let kind = if prepare {
            "Parse error"
        } else {
            "Runtime error"
        };
        match source {
            Source::Line(line) => eprintln!("{kind} near line {line}: {message}{code}"),
            Source::Interactive => eprintln!("{kind}: {message}{code}"),
            Source::Argument => {
                let phase = if prepare { "in prepare" } else { "stepping" };
                eprintln!("Error: {phase}, {message}{code}");
            }
        }
    }
    fn sql<V: Vfs>(
        &mut self,
        db: &Connection<V>,
        sql: &str,
        source: Source,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let mut tail = sql;
        loop {
            let prepared = match db.prepare(tail) {
                Ok(value) => value,
                Err(e) => {
                    self.error(true, source, &e);
                    if e.code == ResultCode::Error {
                        eprintln!("  {}", tail.trim().lines().next().unwrap_or(""));
                        eprintln!("  ^--- error here");
                    }
                    return Ok(());
                }
            };
            let Some((mut statement, used)) = prepared else {
                return Ok(());
            };
            let mut header = false;
            loop {
                match statement.step() {
                    Ok(Step::Done) => break,
                    Ok(Step::Row) => {
                        if self.headers && !header {
                            for i in 0..statement.column_count() {
                                if i > 0 {
                                    out.write_all(self.separator())?;
                                }
                                self.value(
                                    ValueRef::Text(
                                        statement.column_name(i).unwrap_or("").as_bytes(),
                                    ),
                                    out,
                                )?;
                            }
                            out.write_all(b"\n")?;
                            header = true;
                        }
                        for i in 0..statement.column_count() {
                            if i > 0 {
                                out.write_all(self.separator())?;
                            }
                            match statement.column(i) {
                                Ok(value) => self.value(value, out)?,
                                Err(e) => {
                                    self.error(false, source, &e);
                                    return Ok(());
                                }
                            }
                        }
                        out.write_all(b"\n")?;
                    }
                    Err(e) => {
                        self.error(false, source, &e);
                        return Ok(());
                    }
                }
            }
            let Some(rest) = tail.get(used..) else {
                return Ok(());
            };
            if rest.len() == tail.len() {
                return Ok(());
            }
            tail = rest;
        }
    }
    fn separator(&self) -> &'static [u8] {
        if self.mode == Mode::Quote { b"," } else { b"|" }
    }
    fn value(&self, value: ValueRef<'_>, out: &mut impl Write) -> io::Result<()> {
        match value {
            ValueRef::Null => out.write_all(if self.mode == Mode::Quote {
                b"NULL"
            } else {
                self.nullvalue.as_bytes()
            }),
            ValueRef::Integer(i) => write!(out, "{i}"),
            ValueRef::Real(r) if self.mode == Mode::Quote => {
                // shell.c:19580-19585 (MODE_Quote) uses %!.20g, including
                // Inf/-Inf. MODE_Insert's integer/infinity rules are separate.
                let text = functions::call("printf", &[Value::text("%!.20g"), Value::Real(r)])
                    .map_err(io::Error::other)?;
                let Value::Text(text) = text else {
                    return Err(io::Error::other("REAL formatting did not return text"));
                };
                out.write_all(text.as_bytes())
            }
            ValueRef::Real(r) => out.write_all(convert::real_to_text(r).as_bytes()),
            ValueRef::Blob(bytes) if self.mode == Mode::Quote => {
                out.write_all(b"X'")?;
                for b in bytes {
                    write!(out, "{b:02x}")?;
                }
                out.write_all(b"'")
            }
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                let bytes = bytes.split(|b| *b == 0).next().unwrap_or(&[]);
                if self.mode == Mode::Quote {
                    out.write_all(b"'")?;
                    for b in bytes {
                        if *b == b'\'' {
                            out.write_all(b"''")?;
                        } else {
                            out.write_all(std::slice::from_ref(b))?;
                        }
                    }
                    out.write_all(b"'")
                } else {
                    out.write_all(bytes)
                }
            }
        }
    }
    fn dot<V: Vfs, F: Fn() -> mica_engine::Result<Connection<V>>>(
        &mut self,
        db: &mut LazyConnection<V, F>,
        line: &str,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let args = dot_words(line);
        match args.first().map(String::as_str).unwrap_or("") {
            ".quit" | ".exit" => self.quit = true,
            ".bail" => match args.get(1).map(String::as_str) {
                Some("on") | Some("1") => self.bail = true,
                Some("off") | Some("0") => self.bail = false,
                _ => self.dot_error("Usage: .bail on|off"),
            },
            ".help" => out.write_all(HELP.as_bytes())?,
            ".headers" => match args.get(1).map(String::as_str) {
                Some("on") | Some("1") => self.headers = true,
                Some("off") | Some("0") => self.headers = false,
                _ => self.dot_error("Usage: .headers on|off"),
            },
            ".mode" => match args.get(1).map(String::as_str) {
                Some("list") => self.mode = Mode::List,
                Some("quote") => self.mode = Mode::Quote,
                _ => self.dot_error("mode should be one of: list quote"),
            },
            ".nullvalue" => self.nullvalue = args.get(1).cloned().unwrap_or_default(),
            ".tables" => {
                let query = "SELECT name FROM sqlite_schema WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name";
                match db.get().and_then(|db| collect(db, query)) {
                    Ok(rows) => {
                        let names: Vec<_> = rows
                            .into_iter()
                            .filter_map(|row| row.first().cloned())
                            .collect();
                        for (i, n) in names.iter().enumerate() {
                            if i > 0 {
                                out.write_all(b"  ")?;
                            }
                            out.write_all(n.as_bytes())?;
                        }
                        if !names.is_empty() {
                            out.write_all(b"\n")?;
                        }
                    }
                    Err(e) => self.dot_error(&e.message),
                }
            }
            ".schema" => {
                let filter = args.get(1).map_or(String::new(), |n| {
                    format!(" AND tbl_name LIKE '{}'", n.replace('\'', "''"))
                });
                let query = format!(
                    "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL{filter} ORDER BY rowid"
                );
                match db.get().and_then(|db| collect(db, &query)) {
                    Ok(rows) => {
                        for row in rows {
                            if let Some(sql) = row.first() {
                                writeln!(out, "{sql};")?;
                            }
                        }
                    }
                    Err(e) => self.dot_error(&e.message),
                }
            }
            _ => self.dot_error(&format!(
                "unknown command or invalid arguments:  \"{}\". Enter \".help\" for help",
                args.first()
                    .map_or("", |a| a.strip_prefix('.').unwrap_or(a))
            )),
        }
        Ok(())
    }
    fn dot_error(&mut self, message: &str) {
        self.failed = true;
        self.code = 1;
        eprintln!("Error: {message}");
    }
}
fn collect<V: Vfs>(db: &Connection<V>, sql: &str) -> mica_engine::Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    if let Some((mut s, _)) = db.prepare(sql)? {
        while s.step()? == Step::Row {
            let mut row = Vec::new();
            for i in 0..s.column_count() {
                row.push(
                    String::from_utf8_lossy(
                        convert::text_bytes(&s.column(i)?.to_owned()).as_bytes(),
                    )
                    .into_owned(),
                );
            }
            rows.push(row);
        }
    }
    Ok(rows)
}
fn dot_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for c in line.chars() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            started = true;
        } else if c.is_ascii_whitespace() {
            if started {
                words.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(c);
            started = true;
        }
    }
    if started {
        words.push(word);
    }
    words
}
struct Scan {
    complete: bool,
    significant: bool,
    plain: bool,
    first_end: Option<usize>,
}
fn scan_sql(b: &[u8]) -> Scan {
    let mut i = 0;
    let mut quote = None;
    let mut block = false;
    let mut line = false;
    let mut significant = false;
    let mut first_end = None;
    // sqlite3.c:177817-177839: CREATE TRIGGER ends only at "; END;".
    const TRANSITIONS: [[usize; 8]; 8] = [
        [1, 0, 2, 3, 4, 2, 2, 2],
        [1, 1, 2, 3, 4, 2, 2, 2],
        [1, 2, 2, 2, 2, 2, 2, 2],
        [1, 3, 3, 2, 4, 2, 2, 2],
        [1, 4, 2, 2, 2, 4, 5, 2],
        [6, 5, 5, 5, 5, 5, 5, 5],
        [6, 6, 5, 5, 5, 5, 5, 7],
        [1, 7, 5, 5, 5, 5, 5, 5],
    ];
    let mut state = 0;
    while let Some(&c) = b.get(i) {
        if line {
            if c == b'\n' {
                line = false;
            }
            i += 1;
            continue;
        }
        if block {
            if c == b'*' && b.get(i + 1) == Some(&b'/') {
                block = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                if q != b']' && b.get(i + 1) == Some(&q) {
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            line = true;
            i += 2;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            block = true;
            i += 2;
            continue;
        }
        if !c.is_ascii_whitespace() {
            let token = if c == b';' {
                0
            } else if c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80 {
                let start = i;
                while b.get(i).is_some_and(|c| {
                    c.is_ascii_alphanumeric() || *c == b'_' || *c == b'$' || *c >= 0x80
                }) {
                    i += 1;
                }
                let word = b.get(start..i).unwrap_or(&[]);
                i = i.saturating_sub(1);
                if word.eq_ignore_ascii_case(b"EXPLAIN") {
                    3
                } else if word.eq_ignore_ascii_case(b"CREATE") {
                    4
                } else if word.eq_ignore_ascii_case(b"TEMP")
                    || word.eq_ignore_ascii_case(b"TEMPORARY")
                {
                    5
                } else if word.eq_ignore_ascii_case(b"TRIGGER") {
                    6
                } else if word.eq_ignore_ascii_case(b"END") {
                    7
                } else {
                    2
                }
            } else {
                2
            };
            state = TRANSITIONS[state][token];
            if c == b';' && state == 1 && first_end.is_none() {
                first_end = Some(i + 1);
            }
            significant |= c != b';';
            if [b'\'', b'"', b'`', b'['].contains(&c) {
                quote = Some(if c == b'[' { b']' } else { c });
            }
        }
        i += 1;
    }
    Scan {
        complete: state == 1 && quote.is_none() && !block,
        significant,
        plain: quote.is_none() && !block,
        first_end,
    }
}
