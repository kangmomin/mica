//! Shared settings and output ownership (shell.c ShellState and output_reset).
use crate::{
    db::{Db, OpenSpec},
    text,
};
use std::{
    fs::File,
    io::{self, Write},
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
pub(crate) enum Target {
    Stdout,
    Stderr,
    File(File),
}
pub(crate) struct Output {
    pub(crate) target: Target,
    pub(crate) name: Vec<u8>,
}
impl Default for Output {
    fn default() -> Self {
        Self {
            target: Target::Stdout,
            name: Vec::new(),
        }
    }
}
impl Write for Output {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        // shell.c's output helpers ignore stdio write errors. In particular,
        // .output /dev/full must still allow .output stdout and later commands.
        let _ = match &mut self.target {
            Target::Stdout => io::stdout().write_all(b),
            Target::Stderr => io::stderr().write_all(b),
            Target::File(f) => f.write_all(b),
        };
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        let _ = match &mut self.target {
            Target::Stdout => io::stdout().flush(),
            Target::Stderr => io::stderr().flush(),
            Target::File(f) => f.flush(),
        };
        Ok(())
    }
}
impl Output {
    /// shell.c:22999-23035: resetting always returns to stdout.
    pub(crate) fn reset(&mut self) -> io::Result<()> {
        self.flush()?;
        self.target = Target::Stdout;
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
    let mut err = io::stderr().lock();
    for p in parts {
        err.write_all(p)?;
    }
    Ok(())
}
