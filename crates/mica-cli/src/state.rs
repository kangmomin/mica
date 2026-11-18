//! Shared settings and output ownership (shell.c ShellState and output_reset).
use crate::{
    db::{Db, OpenSpec},
    text,
};
use std::{
    fs::File,
    io::{self, IsTerminal, Write},
    sync::{Mutex, MutexGuard},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Line,
    Column,
    List,
    Html,
    Tcl,
    Csv,
    Insert,
    Quote,
    Ascii,
    Markdown,
    Table,
    Box,
    Count,
    Off,
    Json,
}
impl Mode {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Column => "column",
            Self::List => "list",
            Self::Html => "html",
            Self::Tcl => "tcl",
            Self::Csv => "csv",
            Self::Insert => "insert",
            Self::Quote => "quote",
            Self::Ascii => "ascii",
            Self::Markdown => "markdown",
            Self::Table => "table",
            Self::Box => "box",
            Self::Count => "count",
            Self::Off => "off",
            Self::Json => "json",
        }
    }
    pub(crate) fn columnar(self) -> bool {
        matches!(
            self,
            Self::Column | Self::Markdown | Self::Table | Self::Box
        )
    }
}
#[derive(Clone, Copy, Default)]
pub(crate) struct ColumnOptions {
    pub(crate) wrap: i32,
    pub(crate) wordwrap: bool,
    pub(crate) quote: bool,
}
impl ColumnOptions {
    pub(crate) fn mode_default() -> Self {
        Self {
            wrap: 60,
            wordwrap: false,
            quote: false,
        }
    }
}
pub(crate) struct Settings {
    pub(crate) mode: Mode,
    pub(crate) headers: bool,
    pub(crate) newlines: bool,
    pub(crate) header_set: bool,
    pub(crate) null: Vec<u8>,
    pub(crate) col_sep: Vec<u8>,
    pub(crate) row_sep: Vec<u8>,
    pub(crate) widths: Vec<i32>,
    pub(crate) column: ColumnOptions,
    pub(crate) table: Vec<u8>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::List,
            headers: false,
            newlines: false,
            header_set: false,
            null: Vec::new(),
            col_sep: b"|".to_vec(),
            row_sep: b"\n".to_vec(),
            widths: Vec::new(),
            column: ColumnOptions::default(),
            table: b"\"table\"".to_vec(),
        }
    }
}
impl Settings {
    pub(crate) fn mode_description(&self) -> String {
        if self.mode.columnar() {
            format!(
                "{} --wrap {} --wordwrap {} --{}quote",
                self.mode.name(),
                self.column.wrap,
                onoff(self.column.wordwrap),
                if self.column.quote { "" } else { "no" }
            )
        } else {
            self.mode.name().into()
        }
    }
}
/// A FILE-like stream shared by all handles referring to the same destination.
/// Unlike Rust Stdout, redirected stdout is fully buffered. shell.c:823-845.
#[derive(Clone, Copy)]
pub(crate) struct Stream(usize);
enum Sink {
    File(File),
    Stdout,
    Stderr,
    Closed,
}
struct Buffer {
    sink: Sink,
    bytes: Vec<u8>,
    block: usize,
    line: bool,
    unbuffered: bool,
    owned_file: bool,
    allocated: bool,
}
/// C stdio ignores ordinary write errors. Rust ignores SIGPIPE at startup, so
/// X14 exits at the failing write, without diagnostics, cleanup, or more SQL.
fn write_result(result: io::Result<()>) {
    if result.is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe) {
        std::process::exit(141);
    }
}
impl Buffer {
    fn emit(&mut self, bytes: &[u8]) {
        write_result(match &mut self.sink {
            Sink::File(f) => f.write_all(bytes),
            Sink::Stdout => {
                let mut out = io::stdout().lock();
                out.write_all(bytes).and_then(|()| out.flush())
            }
            Sink::Stderr => io::stderr().write_all(bytes),
            Sink::Closed => Ok(()),
        });
    }
    fn flush(&mut self) {
        let bytes = std::mem::take(&mut self.bytes);
        if !bytes.is_empty() {
            self.emit(&bytes);
        }
        self.bytes = bytes;
        self.bytes.clear();
        // Raw File writes have no second Rust buffer.
        match self.sink {
            Sink::Stdout => write_result(io::stdout().flush()),
            Sink::Stderr => write_result(io::stderr().flush()),
            _ => {}
        }
    }
    fn write(&mut self, mut bytes: &[u8]) {
        if self.unbuffered {
            self.emit(bytes);
            return;
        }
        // glibc _IO_new_file_xsputn: fill an allocated put area first, then
        // emit complete blocks directly. A small write filling an existing
        // area exactly is retained; an initial block-sized fputs is emitted.
        if !self.line {
            if self.allocated {
                let n = bytes.len().min(self.block - self.bytes.len());
                self.bytes.extend_from_slice(&bytes[..n]);
                bytes = &bytes[n..];
            }
            if !bytes.is_empty() {
                self.flush();
                self.allocated = true;
                let n = bytes.len() / self.block * self.block;
                if n != 0 {
                    self.emit(&bytes[..n]);
                    bytes = &bytes[n..];
                }
                self.bytes.extend_from_slice(bytes);
            }
            return;
        }
        self.allocated = true;
        while !bytes.is_empty() {
            if self.bytes.len() == self.block {
                self.flush();
            }
            let n = bytes.len().min(self.block - self.bytes.len());
            let n = bytes[..n]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(n, |i| i + 1);
            self.bytes.extend_from_slice(&bytes[..n]);
            let newline = bytes.get(n - 1) == Some(&b'\n');
            bytes = &bytes[n..];
            if newline {
                self.flush();
            }
        }
    }
}
impl Buffer {
    fn new(sink: Sink, line: bool, unbuffered: bool, owned_file: bool) -> Self {
        #[cfg(unix)]
        let block = {
            use std::os::unix::fs::MetadataExt;
            match &sink {
                Sink::File(f) => f
                    .metadata()
                    .ok()
                    .and_then(|m| usize::try_from(m.blksize()).ok()),
                Sink::Stdout => std::fs::metadata("/proc/self/fd/1")
                    .ok()
                    .and_then(|m| usize::try_from(m.blksize()).ok()),
                Sink::Stderr => std::fs::metadata("/proc/self/fd/2")
                    .ok()
                    .and_then(|m| usize::try_from(m.blksize()).ok()),
                Sink::Closed => None,
            }
            .filter(|&n| n > 0)
            .unwrap_or(4096)
        };
        #[cfg(not(unix))]
        let block = 4096;
        Self {
            sink,
            bytes: Vec::new(),
            block,
            line,
            unbuffered,
            owned_file,
            allocated: false,
        }
    }
    fn standard(stderr: bool) -> Self {
        let sink = if stderr { Sink::Stderr } else { Sink::Stdout };
        Self::new(sink, !stderr && io::stdout().is_terminal(), stderr, false)
    }
    fn close_file(&mut self) {
        if self.owned_file {
            self.flush();
            self.sink = Sink::Closed;
        }
    }
}
// Index 0 is stdout and 1 is stderr. Retain files abandoned by X6 until exit,
// just as C retains open FILEs after p->out alone has been reassigned.
static STREAMS: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());
fn streams() -> MutexGuard<'static, Vec<Buffer>> {
    let mut streams = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    if streams.is_empty() {
        streams.push(Buffer::standard(false));
        streams.push(Buffer::standard(true));
    }
    streams
}
impl Stream {
    fn close_file(&mut self) {
        if let Some(buffer) = streams().get_mut(self.0) {
            buffer.close_file();
        }
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(buffer) = streams().get_mut(self.0) {
            buffer.write(bytes);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some(buffer) = streams().get_mut(self.0) {
            buffer.flush();
        }
        Ok(())
    }
}
pub(crate) fn stdout() -> Stream {
    Stream(0)
}
fn stderr() -> Stream {
    Stream(1)
}
/// C exit flushes open streams even on early command-line returns.
pub(crate) fn finish_output() {
    for buffer in streams().iter_mut().rev() {
        buffer.flush();
    }
}
pub(crate) enum Target {
    Stdout,
    Stderr,
    File(File),
}
pub(crate) struct Output {
    direct: Stream,
    designated: Stream,
    pub(crate) name: Vec<u8>,
}
impl Default for Output {
    fn default() -> Self {
        Self {
            direct: stdout(),
            designated: stdout(),
            name: Vec::new(),
        }
    }
}
impl Write for Output {
    fn write_all(&mut self, b: &[u8]) -> io::Result<()> {
        self.designated.write_all(b)
    }
    fn write_fmt(&mut self, args: std::fmt::Arguments<'_>) -> io::Result<()> {
        self.designated.write_fmt(args)
    }
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.designated.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.designated.flush()
    }
}
impl Output {
    /// p->out, distinct from the designated oput* stream (shell.c:26629).
    pub(crate) fn direct(&mut self) -> &mut Stream {
        &mut self.direct
    }
    pub(crate) fn read_pipe_refused(&mut self) {
        self.direct = stdout();
    }
    pub(crate) fn redirect(&mut self, target: Target) {
        let stream = match target {
            Target::Stdout => stdout(),
            Target::Stderr => stderr(),
            Target::File(f) => {
                let mut s = streams();
                // Reclaim closed tail slots; abandoned X6 files stay in opening order.
                while s.len() > 2 && s.last().is_some_and(|b| matches!(b.sink, Sink::Closed)) {
                    s.pop();
                }
                let stream = Stream(s.len());
                let line = f.is_terminal();
                s.push(Buffer::new(Sink::File(f), line, false, true));
                stream
            }
        };
        self.direct = stream;
        self.designated = stream;
    }
    /// shell.c:22502,22999-23035: close only p->out files, never fflush stdout.
    pub(crate) fn reset(&mut self) -> io::Result<()> {
        self.direct.close_file();
        self.redirect(Target::Stdout);
        self.name.clear();
        Ok(())
    }
}
pub(crate) struct ShellState {
    pub(crate) settings: Settings,
    pub(crate) output: Output,
    pub(crate) open: OpenSpec,
    pub(crate) db: Option<Db>,
    pub(crate) once: u8,
    pub(crate) interactive: bool,
    pub(crate) bail: bool,
    pub(crate) echo: bool,
    pub(crate) changes: bool,
    pub(crate) timer: bool,
    pub(crate) prompt: [u8; 20],
    pub(crate) continue_prompt: [u8; 20],
    pub(crate) depth: usize,
    pub(crate) exit: Option<i32>,
    /// Existing X1 contract: encoding failures survive -cmd's error reset.
    pub(crate) invalid_input: bool,
}
impl ShellState {
    pub(crate) fn new(name: Vec<u8>) -> Self {
        Self {
            settings: Settings::default(),
            output: Output::default(),
            open: OpenSpec { name },
            db: None,
            once: 0,
            interactive: false,
            bail: false,
            echo: false,
            changes: false,
            timer: false,
            prompt: prompt(b"mica> "),
            continue_prompt: prompt(b" ...> "),
            depth: 0,
            exit: None,
            invalid_input: false,
        }
    }
    /// The meta-command common end, shell.c:28118-28124. Early returns bypass it.
    pub(crate) fn meta_end(&mut self) -> io::Result<()> {
        if self.once > 0 {
            self.once -= 1;
            if self.once == 0 {
                self.output.reset()?;
            }
        }
        Ok(())
    }
    /// Only process_input's completed SQL group consumes .once (28527-28535).
    pub(crate) fn group_end(&mut self) -> io::Result<()> {
        if self.once > 0 {
            self.output.reset()?;
            self.once = 0;
        }
        Ok(())
    }
    pub(crate) fn show(&mut self) -> io::Result<()> {
        let s = &self.settings;
        let out = &mut self.output;
        for (label, value) in [
            ("echo", onoff(self.echo)),
            ("eqp", "off"),
            ("explain", "auto"),
            ("headers", onoff(s.headers)),
        ] {
            writeln!(out, "{label:>12}: {value}")?;
        }
        writeln!(out, "{:>12}: {}", "mode", s.mode_description())?;
        write!(out, "{:>12}: ", "nullvalue")?;
        text::c_string(out, &s.null)?;
        out.write_all(b"\n")?;
        write!(out, "{:>12}: ", "output")?;
        let name = if out.name.is_empty() {
            b"stdout".to_vec()
        } else {
            out.name.clone()
        };
        out.write_all(&name)?;
        out.write_all(b"\n")?;
        for (label, value) in [("colseparator", &s.col_sep), ("rowseparator", &s.row_sep)] {
            write!(out, "{label:>12}: ")?;
            text::c_string(out, value)?;
            out.write_all(b"\n")?;
        }
        writeln!(out, "{:>12}: off", "stats")?;
        write!(out, "{:>12}: ", "width")?;
        for w in &s.widths {
            write!(out, "{w} ")?;
        }
        out.write_all(b"\n")?;
        write!(out, "{:>12}: ", "filename")?;
        out.write_all(&self.open.name)?;
        out.write_all(b"\n")
    }
}
pub(crate) fn onoff(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}
pub(crate) fn setting(b: &[u8]) -> Vec<u8> {
    let b = text::cstr(b);
    b[..b.len().min(19)].to_vec()
}
fn prompt(b: &[u8]) -> [u8; 20] {
    let mut p = [0; 20];
    set_prompt(&mut p, b);
    p
}
/// shell_strncpy, shell.c:1505: terminate without clearing bytes beyond the NUL.
pub(crate) fn set_prompt(p: &mut [u8; 20], b: &[u8]) {
    let n = text::cstr(b).len().min(18);
    p[..n].copy_from_slice(&b[..n]);
    p[n] = 0;
}
pub(crate) fn diagnostic(parts: &[&[u8]]) -> io::Result<()> {
    let mut err = stderr();
    for p in parts {
        err.write_all(p)?;
    }
    Ok(())
}
