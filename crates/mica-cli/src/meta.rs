//! Dot-command parsing and dispatch, shell.c:24748-28125.
use crate::{
    db, help, schema,
    state::{ColumnOptions, Mode, ShellState, Target, diagnostic, setting},
    text,
};
use std::{
    fs::File,
    io::{self, BufReader, Write},
};

pub(crate) fn option(arg: &[u8], name: &[u8]) -> bool {
    arg.strip_prefix(b"--")
        .or_else(|| arg.strip_prefix(b"-"))
        .is_some_and(|s| s == name)
}
/// resolve_backslashes, shell.c:22413-22464, used only inside double quotes.
fn backslashes(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        i += 1;
        let mut c = c;
        if c == b'\\' && i < b.len() {
            c = b[i];
            i += 1;
            c = match c {
                b'a' => 7,
                b'b' => 8,
                b't' => 9,
                b'n' => 10,
                b'v' => 11,
                b'f' => 12,
                b'r' => 13,
                b'x' => {
                    let mut v = 0_u8;
                    for _ in 0..2 {
                        if let Some(d) = b.get(i).and_then(|&c| text::hex_digit(c)) {
                            v = (v << 4) | d;
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    v
                }
                b'0'..=b'7' => {
                    let mut v = c - b'0';
                    for _ in 0..2 {
                        if let Some(&c @ b'0'..=b'7') = b.get(i) {
                            v = v.wrapping_mul(8).wrapping_add(c - b'0');
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    v
                }
                _ => c,
            };
        }
        out.push(c);
    }
    out.truncate(text::cstr(&out).len());
    out
}
/// Tokenization recognizes quotes only at token start, at most 51 tokens.
pub(crate) fn words(line: &[u8]) -> Vec<Vec<u8>> {
    let line = text::cstr(line);
    let mut h = usize::from(!line.is_empty());
    let mut words = Vec::new();
    while h < line.len() && words.len() < 51 {
        while line.get(h).is_some_and(text::space) {
            h += 1;
        }
        let Some(&q) = line.get(h) else {
            break;
        };
        if q == b'\'' || q == b'"' {
            h += 1;
            let start = h;
            while let Some(&c) = line.get(h) {
                if c == q {
                    break;
                }
                if c == b'\\' && q == b'"' && h + 1 < line.len() {
                    h += 1;
                }
                h += 1;
            }
            let value = &line[start..h];
            words.push(if q == b'"' {
                backslashes(value)
            } else {
                value.to_vec()
            });
            if h < line.len() {
                h += 1;
            }
        } else {
            let start = h;
            while line.get(h).is_some_and(|c| !text::space(c)) {
                h += 1;
            }
            words.push(line[start..h].to_vec());
        }
    }
    words
}
fn boolean(b: &[u8]) -> io::Result<i32> {
    let numeric = if let Some(hex) = b.strip_prefix(b"0x") {
        hex.iter().all(|&c| text::hex_digit(c).is_some())
    } else {
        !b.is_empty() && b.iter().all(u8::is_ascii_digit)
    };
    if numeric {
        return Ok(text::integer(b) as i32);
    }
    if b.eq_ignore_ascii_case(b"on") || b.eq_ignore_ascii_case(b"yes") {
        return Ok(1);
    }
    if b.eq_ignore_ascii_case(b"off") || b.eq_ignore_ascii_case(b"no") {
        return Ok(0);
    }
    diagnostic(&[
        b"ERROR: Not a boolean value: \"",
        b,
        b"\". Assuming \"no\".\n",
    ])?;
    Ok(0)
}
/// Preserve shell.c's chain order and command-specific minimum lengths.
fn command(token: &[u8]) -> Option<&'static str> {
    const COMMANDS: &[(&str, usize)] = &[
        ("auth", 1),
        ("backup", 3),
        ("save", 3),
        ("bail", 3),
        ("binary", 3),
        ("breakpoint", 3),
        ("cd", 2),
        ("changes", 3),
        ("check", 3),
        ("clone", 1),
        ("connection", 1),
        ("crnl", 4),
        ("databases", 2),
        ("dbconfig", 3),
        ("dump", 1),
        ("echo", 1),
        ("eqp", 1),
        ("exit", 1),
        ("explain", 1),
        ("expert", 1),
        ("filectrl", 1),
        ("fullschema", 1),
        ("headers", 1),
        ("help", 1),
        ("import", 1),
        ("imposter", 1),
        ("limits", 5),
        ("lint", 3),
        ("load", 1),
        ("log", 1),
        ("mode", 1),
        ("nonce", 5),
        ("nullvalue", 1),
        ("open", 2),
        ("once", 1),
        ("output", 1),
        ("excel", 5),
        ("parameter", 3),
        ("print", 3),
        ("progress", 3),
        ("prompt", 1),
        ("quit", 1),
        ("read", 3),
        ("restore", 3),
        ("scanstats", 1),
        ("schema", 1),
        ("selecttrace", 11),
        ("treetrace", 9),
        ("selftest", 4),
        ("separator", 1),
        ("sha3sum", 4),
        ("shell", 1),
        ("system", 1),
        ("show", 1),
        ("stats", 1),
        ("tables", 2),
        ("indices", 1),
        ("indexes", 1),
        ("testcase", 8),
        ("testctrl", 8),
        ("timeout", 5),
        ("timer", 5),
        ("trace", 1),
        ("version", 1),
        ("vfsinfo", 1),
        ("vfslist", 1),
        ("vfsname", 1),
        ("wheretrace", 1),
        ("width", 1),
    ];
    for &(name, min) in COMMANDS {
        if token.len() >= min && name.as_bytes().starts_with(token) {
            return Some(name);
        }
    }
    // X7 also explicitly excludes optional commands absent from the pinned Linux build.
    ["archive", "recover", "session", "dbinfo", "iotrace"]
        .into_iter()
        .find(|&name| token == name.as_bytes())
        .map(|v| v as _)
}
impl ShellState {
    pub(crate) fn meta(&mut self, line: &[u8], lineno: usize) -> io::Result<i32> {
        let args = words(line);
        let Some(token) = args.first() else {
            return Ok(0);
        };
        let mut rc = 0;
        match command(token) {
            Some("binary" | "crnl") => {
                let name = command(token).unwrap_or("");
                if args.len() == 2 {
                    boolean(&args[1])?;
                    self.output.direct().flush()?;
                } else {
                    // shell.c:24908-24910,25043-25045: notices only on bad arity.
                    diagnostic(&[if name == "binary" {
                        b"The \".binary\" command is deprecated. Use \".crnl\" instead.\n"
                            .as_slice()
                    } else {
                        b"The \".crnl\" is a no-op on non-Windows machines.\n"
                    }])?;
                    diagnostic(&[format!("Usage: .{name} on|off\n").as_bytes()])?;
                    rc = 1;
                }
            }
            Some("breakpoint" | "selecttrace" | "treetrace" | "wheretrace") => {}
            Some("bail" | "changes" | "echo" | "headers" | "timer") => {
                let name = command(token).unwrap_or("");
                if args.len() != 2 {
                    diagnostic(&[format!("Usage: .{name} on|off\n").as_bytes()])?;
                    rc = 1;
                } else {
                    let on = boolean(&args[1])? != 0;
                    match name {
                        "bail" => self.bail = on,
                        "changes" => self.changes = on,
                        "echo" => self.echo = on,
                        "headers" => {
                            self.settings.headers = on;
                            self.settings.header_set = true;
                        }
                        "timer" => self.timer = on,
                        _ => {}
                    }
                }
            }
            Some("help") => {
                let p = args.get(1).map(Vec::as_slice);
                if help::show(self.output.direct(), p)? == 0
                    && let Some(p) = p
                {
                    self.output.write_all(b"Nothing matches '")?;
                    self.output.write_all(p)?;
                    self.output.write_all(b"'\n")?;
                }
            }
            Some("nullvalue") => {
                if args.len() != 2 {
                    diagnostic(&[b"Usage: .nullvalue STRING\n"])?;
                    rc = 1;
                } else {
                    self.settings.null = setting(&args[1]);
                }
            }
            Some("separator") => {
                if args.len() < 2 || args.len() > 3 {
                    diagnostic(&[b"Usage: .separator COL ?ROW?\n"])?;
                    rc = 1;
                }
                if let Some(v) = args.get(1) {
                    self.settings.col_sep = setting(v);
                }
                if let Some(v) = args.get(2) {
                    self.settings.row_sep = setting(v);
                }
            }
            Some("width") => {
                self.settings.widths.clear();
                for arg in &args[1..] {
                    self.settings.widths.push(text::integer(arg) as i32);
                }
            }
            Some("print") => {
                for (i, v) in args.iter().skip(1).enumerate() {
                    if i > 0 {
                        self.output.write_all(b" ")?;
                    }
                    self.output.write_all(v)?;
                }
                self.output.write_all(b"\n")?;
            }
            Some("prompt") => {
                if let Some(v) = args.get(1) {
                    crate::state::set_prompt(&mut self.prompt, v);
                }
                if let Some(v) = args.get(2) {
                    crate::state::set_prompt(&mut self.continue_prompt, v);
                }
            }
            Some("show") => {
                if args.len() != 1 {
                    diagnostic(&[b"Usage: .show\n"])?;
                    rc = 1;
                } else {
                    self.show()?;
                }
            }
            Some("mode") => rc = self.set_mode(&args)?,
            Some("open") => rc = self.open_command(&args)?,
            Some("once" | "output") => rc = self.output_command(&args)?,
            Some("read") => rc = self.read_command(&args, lineno)?,
            Some("quit") => rc = 2,
            Some("exit") => {
                if let Some(n) = args.get(1) {
                    let code = text::integer(n) as i32;
                    if code != 0 {
                        self.exit = Some(code);
                        return Ok(2);
                    }
                }
                rc = 2;
            }
            Some("tables" | "indexes" | "indices") => {
                let (status, early) = schema::tables(self, &args, token.starts_with(b"i"))?;
                if early {
                    return Ok(status);
                }
                rc = status;
            }
            Some("schema") => rc = schema::schema(self, &args)?,
            Some("version") => writeln!(self.output, "{}", crate::VERSION)?,
            // Stage B replaces only these arms; both use the common meta end in stage A.
            Some("dump") => {
                diagnostic(&[b"Error: .dump is not supported by mica\n"])?;
                rc = 1;
            }
            Some("import") => {
                diagnostic(&[b"Error: .import is not supported by mica\n"])?;
                rc = 1;
            }
            Some(name) => {
                diagnostic(&[b"Error: .", name.as_bytes(), b" is not supported by mica\n"])?;
                rc = 1;
            }
            None => {
                diagnostic(&[
                    b"Error: unknown command or invalid arguments:  \"",
                    token,
                    b"\". Enter \".help\" for help\n",
                ])?;
                rc = 1;
            }
        }
        self.meta_end()?;
        Ok(rc)
    }
    fn set_mode(&mut self, args: &[Vec<u8>]) -> io::Result<i32> {
        let mut options = ColumnOptions::mode_default();
        let mut mode = None;
        let mut table = None;
        let mut i = 1;
        while i < args.len() {
            let z = &args[i];
            if option(z, b"wrap") && i + 1 < args.len() {
                i += 1;
                options.wrap = text::integer(&args[i]) as i32;
            } else if option(z, b"ww") {
                options.wordwrap = true;
            } else if option(z, b"wordwrap") && i + 1 < args.len() {
                i += 1;
                options.wordwrap = boolean(&args[i])? as u8 != 0;
            } else if option(z, b"quote") {
                options.quote = true;
            } else if option(z, b"noquote") {
                options.quote = false;
            } else if mode.is_none() {
                if z == b"qbox" {
                    mode = Some(b"box".as_slice());
                    options = ColumnOptions {
                        quote: true,
                        ..ColumnOptions::mode_default()
                    };
                } else {
                    mode = Some(z.as_slice());
                }
            } else if table.is_none() {
                table = Some(z.as_slice());
            } else if z.starts_with(b"-") {
                diagnostic(&[b"unknown option: ",z,b"\noptions:\n  --noquote\n  --quote\n  --wordwrap on/off\n  --wrap N\n  --ww\n"])?;
                return Ok(1);
            } else {
                diagnostic(&[b"extra argument: \"", z, b"\"\n"])?;
                return Ok(1);
            }
            i += 1;
        }
        let fallback = self.settings.mode.name().as_bytes();
        if mode.is_none() {
            writeln!(
                self.output,
                "current output mode: {}",
                self.settings.mode_description()
            )?;
            mode = Some(fallback);
        }
        let z = mode.unwrap_or_default();
        let s = &mut self.settings;
        let mut picked = None;
        for (name, m) in [
            ("lines", Mode::Line),
            ("columns", Mode::Column),
            ("list", Mode::List),
            ("html", Mode::Html),
            ("tcl", Mode::Tcl),
            ("csv", Mode::Csv),
            ("tabs", Mode::List),
            ("insert", Mode::Insert),
            ("quote", Mode::Quote),
            ("ascii", Mode::Ascii),
            ("markdown", Mode::Markdown),
            ("table", Mode::Table),
            ("box", Mode::Box),
            ("count", Mode::Count),
            ("off", Mode::Off),
            ("json", Mode::Json),
        ] {
            if name.as_bytes().starts_with(z) {
                picked = Some((name, m));
                break;
            }
        }
        let Some((name, mode)) = picked else {
            diagnostic(&[b"Error: mode should be one of: ascii box column csv html insert json line list markdown qbox quote table tabs tcl\n"])?;
            return Ok(1);
        };
        s.mode = mode;
        match name {
            "lines" => s.row_sep = b"\n".to_vec(),
            "columns" => {
                s.row_sep = b"\n".to_vec();
                if !s.header_set {
                    s.headers = true;
                }
                s.column = options;
            }
            "list" => {
                s.col_sep = b"|".to_vec();
                s.row_sep = b"\n".to_vec();
            }
            "tcl" => {
                s.col_sep = b" ".to_vec();
                s.row_sep = b"\n".to_vec();
            }
            "csv" => {
                s.col_sep = b",".to_vec();
                s.row_sep = b"\r\n".to_vec();
            }
            "tabs" => s.col_sep = b"\t".to_vec(),
            "quote" => {
                s.col_sep = b",".to_vec();
                s.row_sep = b"\n".to_vec();
            }
            "ascii" => {
                s.col_sep = vec![31];
                s.row_sep = vec![30];
            }
            "insert" => {
                s.table.clear();
                text::identifier(&mut s.table, table.unwrap_or(b"table"))?;
            }
            "markdown" | "table" | "box" => s.column = options,
            _ => {}
        }
        Ok(0)
    }
    fn open_command(&mut self, args: &[Vec<u8>]) -> io::Result<i32> {
        let mut new = false;
        let mut name = None;
        for z in args.iter().skip(1) {
            if option(z, b"new") {
                new = true;
            } else if [
                b"readonly".as_slice(),
                b"zip",
                b"append",
                b"deserialize",
                b"hexdb",
                b"nofollow",
                b"maxsize",
            ]
            .iter()
            .any(|o| option(z, o))
            {
                let opt = z
                    .strip_prefix(b"--")
                    .or_else(|| z.strip_prefix(b"-"))
                    .unwrap_or(z);
                diagnostic(&[b"Error: .open --", opt, b" is not supported by mica\n"])?;
                return Ok(1);
            } else if z.starts_with(b"-") {
                diagnostic(&[b"unknown option: ", z, b"\n"])?;
                return Ok(1);
            } else if name.is_some() {
                diagnostic(&[b"extra argument: \"", z, b"\"\n"])?;
                return Ok(1);
            } else {
                name = Some(z.clone());
            }
        }
        self.close_db()?;
        self.open.name = name.unwrap_or_default();
        if new {
            let _ = std::fs::remove_file(db::path(&self.open.name));
        }
        self.open_db(true)?;
        Ok(0)
    }
    fn read_command(&mut self, args: &[Vec<u8>], lineno: usize) -> io::Result<i32> {
        if args.len() != 2 {
            diagnostic(&[b"Usage: .read FILE\n"])?;
            return Ok(1);
        }
        let name = &args[1];
        if name.starts_with(b"|") {
            diagnostic(&[b"Error: pipes are not supported in this OS\n"])?;
            self.output.read_pipe_refused();
            return Ok(1);
        }
        match open_input(name) {
            Ok(file) => self.process_input(&mut BufReader::new(file), false, lineno),
            Err(_) => {
                diagnostic(&[b"Error: cannot open \"", name, b"\"\n"])?;
                Ok(1)
            }
        }
    }
    fn output_command(&mut self, args: &[Vec<u8>]) -> io::Result<i32> {
        let once = b"once".starts_with(&args[0]);
        let mut file = None;
        let mut bom = false;
        for (i, z) in args.iter().enumerate().skip(1) {
            if option(z, b"bom") {
                bom = true;
            } else if option(z, b"e") || option(z, b"x") {
                diagnostic(&[b"Error: .once -e/-x is not supported by mica\n"])?;
                return Ok(1);
            } else if z.starts_with(b"-") {
                self.output.write_all(b"ERROR: unknown option: \"")?;
                self.output.write_all(z)?;
                self.output.write_all(b"\".  Usage:\n")?;
                help::show(self.output.direct(), Some(&args[0]))?;
                return Ok(1);
            } else if file.is_none() {
                file = Some(z.clone());
                if z.starts_with(b"|") {
                    let mut joined = z.clone();
                    for a in &args[i + 1..] {
                        joined.push(b' ');
                        joined.extend_from_slice(a);
                    }
                    file = Some(joined);
                    break;
                }
            } else {
                self.output.write_all(b"ERROR: extra parameter: \"")?;
                self.output.write_all(z)?;
                self.output.write_all(b"\".  Usage:\n")?;
                help::show(self.output.direct(), Some(&args[0]))?;
                return Ok(1);
            }
        }
        self.once = if once { 2 } else { 0 };
        self.output.reset()?;
        let name = file.unwrap_or_else(|| b"stdout".to_vec());
        let target = match name.as_slice() {
            b"stdout" => Target::Stdout,
            b"stderr" => Target::Stderr,
            b"off" => return Ok(1),
            n if n.starts_with(b"|") => {
                diagnostic(&[b"Error: pipes are not supported in this OS\n"])?;
                return Ok(1);
            }
            _ => match File::create(db::path(&name)) {
                Ok(f) => Target::File(f),
                Err(_) => {
                    diagnostic(&[
                        b"Error: cannot open \"",
                        &name,
                        b"\"\nError: cannot write to \"",
                        &name,
                        b"\"\n",
                    ])?;
                    return Ok(1);
                }
            },
        };
        self.output.redirect(target);
        self.output.name = name[..name.len().min(4095)].to_vec();
        if bom {
            self.output.write_all(b"\xef\xbb\xbf\xef\xbb\xbf")?;
        }
        Ok(0)
    }
}
pub(crate) fn open_input(name: &[u8]) -> io::Result<File> {
    let path = db::path(name);
    if std::fs::metadata(&path)?.is_dir() {
        return Err(io::Error::other("not an input file"));
    }
    File::open(path)
}
