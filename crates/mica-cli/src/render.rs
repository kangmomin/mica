//! Streaming shell_callback and exec_prepared_stmt, shell.c:19232-19619,20821-20898.
use crate::{
    state::{Mode, Output, Settings},
    text,
};
use mica_engine::{Error, Statement, Step};
use mica_storage::vfs::Vfs;
use mica_types::{ValueRef, convert};
use std::io::{self, Write};

/// The public statement API behind a VFS-independent rendering cursor. This
/// keeps all formatting code shared by file and memory connections.
pub(crate) trait Rows {
    fn step(&mut self) -> mica_engine::Result<Step>;
    fn column_count(&self) -> usize;
    fn column_name(&self, index: usize) -> Option<&str>;
    fn column(&self, index: usize) -> mica_engine::Result<ValueRef<'_>>;
}
impl<V: Vfs> Rows for Statement<'_, V> {
    fn step(&mut self) -> mica_engine::Result<Step> {
        self.step()
    }
    fn column_count(&self) -> usize {
        self.column_count()
    }
    fn column_name(&self, index: usize) -> Option<&str> {
        self.column_name(index)
    }
    fn column(&self, index: usize) -> mica_engine::Result<ValueRef<'_>> {
        self.column(index)
    }
}
pub(crate) fn statement(
    stmt: &mut dyn Rows,
    settings: &mut Settings,
    out: &mut Output,
) -> io::Result<Option<Error>> {
    if settings.mode.columnar() {
        return crate::columnar::statement(stmt, settings, out);
    }
    let mut count = 0_u64;
    let mut names = Vec::new();
    let failure = loop {
        match stmt.step() {
            Ok(Step::Done) => break None,
            Err(e) => break Some(e),
            Ok(Step::Row) => {}
        }
        if count == 0 {
            for i in 0..stmt.column_count() {
                names.push(stmt.column_name(i).unwrap_or("").as_bytes().to_vec());
            }
        }
        let mut row = Vec::new();
        for i in 0..stmt.column_count() {
            match stmt.column(i) {
                Ok(v) => row.push(v),
                Err(e) => return Ok(Some(e)),
            }
        }
        callback(settings, out, &names, &row, count)?;
        count = count.saturating_add(1);
    };
    if count > 0 {
        match settings.mode {
            Mode::Json => out.write_all(b"]\n")?,
            Mode::Count => writeln!(
                crate::state::stdout(),
                "{count} row{}",
                if count == 1 { "" } else { "s" }
            )?,
            _ => {}
        }
    }
    Ok(failure)
}
fn typed(out: &mut dyn Write, v: ValueRef<'_>, mode: Mode, newlines: bool) -> io::Result<()> {
    match v {
        ValueRef::Null => out.write_all(if mode == Mode::Json { b"null" } else { b"NULL" }),
        ValueRef::Integer(i) => write!(out, "{i}"),
        ValueRef::Real(r) => {
            if mode != Mode::Quote && r.is_infinite() {
                return out.write_all(if r.is_sign_negative() {
                    b"-9.0e+999"
                } else {
                    b"9.0e+999"
                });
            }
            if mode == Mode::Insert {
                let i = convert::c_cast_f64_to_i64(r);
                if i as f64 == r {
                    return write!(out, "{i}.0");
                }
            }
            out.write_all(&text::real20(r)?)
        }
        ValueRef::Text(b) => match mode {
            Mode::Json => text::json_string(out, text::cstr(b)),
            Mode::Insert if !newlines => text::quoted_escaped(out, b),
            _ => text::quoted(out, b, b'\''),
        },
        ValueRef::Blob(b) => {
            if mode == Mode::Json {
                text::json_string(out, b)
            } else {
                text::hex_blob(out, b, true)
            }
        }
    }
}
fn delimited(s: &Settings, out: &mut Output, values: &[ValueRef<'_>]) -> io::Result<()> {
    for (i, &v) in values.iter().enumerate() {
        if i > 0 {
            if s.mode == Mode::Quote {
                out.direct().write_all(&s.col_sep)?;
            } else {
                out.write_all(&s.col_sep)?;
            }
        }
        let b = text::plain(v, &s.null);
        match s.mode {
            Mode::Quote => typed(out, v, Mode::Quote, s.newlines)?,
            Mode::Tcl => text::c_string(out, &b)?,
            Mode::Csv => text::csv(
                out,
                if matches!(v, ValueRef::Null) {
                    None
                } else {
                    Some(&b)
                },
                &s.col_sep,
                &s.null,
            )?,
            _ => out.write_all(&b)?,
        }
    }
    if s.mode == Mode::Quote {
        out.direct().write_all(&s.row_sep)
    } else {
        out.write_all(&s.row_sep)
    }
}
fn html_row(
    s: &Settings,
    out: &mut dyn Write,
    values: &[ValueRef<'_>],
    header: bool,
) -> io::Result<()> {
    out.write_all(b"<TR>")?;
    for &v in values {
        out.write_all(if header { b"<TH>" } else { b"<TD>" })?;
        text::html(out, &text::plain(v, &s.null))?;
        out.write_all(if header { b"</TH>\n" } else { b"</TD>\n" })?;
    }
    out.write_all(b"</TR>\n")
}
fn callback(
    s: &Settings,
    out: &mut Output,
    names: &[Vec<u8>],
    row: &[ValueRef<'_>],
    count: u64,
) -> io::Result<()> {
    match s.mode {
        Mode::Count | Mode::Off => Ok(()),
        Mode::Line => {
            let width = names
                .iter()
                .map(|n| text::cstr(n).len())
                .max()
                .unwrap_or(0)
                .max(5);
            if count > 0 {
                out.write_all(&s.row_sep)?;
            }
            for (name, &v) in names.iter().zip(row) {
                text::spaces(out, width.saturating_sub(text::cstr(name).len()))?;
                out.write_all(text::cstr(name))?;
                out.write_all(b" = ")?;
                out.write_all(&text::plain(v, &s.null))?;
                out.write_all(&s.row_sep)?;
            }
            Ok(())
        }
        Mode::Insert => {
            out.write_all(b"INSERT INTO ")?;
            out.write_all(&s.table)?;
            if s.headers {
                out.write_all(b"(")?;
                for (i, n) in names.iter().enumerate() {
                    if i > 0 {
                        out.write_all(b",")?;
                    }
                    text::identifier(out, n)?;
                }
                out.write_all(b")")?;
            }
            out.write_all(b" VALUES(")?;
            for (i, &v) in row.iter().enumerate() {
                if i > 0 {
                    out.write_all(b",")?;
                }
                typed(out, v, Mode::Insert, s.newlines)?;
            }
            out.write_all(b");\n")
        }
        Mode::Json => {
            out.direct()
                .write_all(if count == 0 { b"[{" } else { b",\n{" })?;
            for (i, (n, &v)) in names.iter().zip(row).enumerate() {
                if i > 0 {
                    out.write_all(b",")?;
                }
                text::json_string(out, text::cstr(n))?;
                out.write_all(b":")?;
                typed(out, v, Mode::Json, s.newlines)?;
            }
            out.write_all(b"}")
        }
        _ => {
            // setBinaryMode/setTextMode(p->out,1), shell.c:19439,19452.
            if s.mode == Mode::Csv {
                out.direct().flush()?;
            }
            if count == 0 && s.headers {
                let mut header = Vec::new();
                for n in names {
                    header.push(ValueRef::Text(n));
                }
                if s.mode == Mode::Html {
                    html_row(s, out, &header, true)?;
                } else {
                    delimited(s, out, &header)?;
                }
            }
            if s.mode == Mode::Html {
                html_row(s, out, row, false)
            } else {
                delimited(s, out, row)
            }?;
            if s.mode == Mode::Csv {
                out.direct().flush()?;
            }
            Ok(())
        }
    }
}
