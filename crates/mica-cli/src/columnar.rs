//! Table layout port: shell.c:20467-20816. Width counts UTF-8 lead bytes.
use crate::render::Rows;
use crate::{
    state::{Mode, Output, Settings},
    text,
};
use mica_engine::{Error, Step};
use mica_types::ValueRef;
use std::io::{self, Write};

/// translateForDisplayAndDup, including byte-based word wrapping and control splitting.
fn translate(b: &[u8], limit: usize, wordwrap: bool) -> (Vec<u8>, Option<&[u8]>) {
    let b = text::cstr(b);
    let limit = if limit == 0 { 1_000_000 } else { limit };
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let mut i = 0;
    let mut n = 0;
    while n < limit {
        if at(i) >= b' ' {
            n += 1;
            i += 1;
            while at(i) & 0xc0 == 0x80 {
                i += 1;
            }
        } else if at(i) == b'\t' {
            loop {
                n += 1;
                if n & 7 == 0 || n >= limit {
                    break;
                }
            }
            i += 1;
        } else {
            break;
        }
    }
    let mut k = i;
    if n >= limit && wordwrap {
        while k > i / 2 && !text::space(&at(k - 1)) {
            k -= 1;
        }
        if k <= i / 2 {
            k = i;
            while k > i / 2
                && !(at(k - 1).is_ascii_alphanumeric() != at(k).is_ascii_alphanumeric()
                    && at(k) & 0xc0 != 0x80)
            {
                k -= 1;
            }
        }
        if k <= i / 2 {
            k = i;
        } else {
            i = k;
            while at(i) == b' ' {
                i += 1;
            }
        }
    }
    let tail = if n >= limit && at(i) >= b' ' {
        Some(&b[i..])
    } else if at(i) == b'\r' && at(i + 1) == b'\n' {
        if at(i + 2) != 0 {
            Some(&b[i + 2..])
        } else {
            None
        }
    } else if at(i) == 0 || at(i + 1) == 0 {
        None
    } else {
        Some(&b[i + 1..])
    };
    let mut out = Vec::new();
    i = 0;
    n = 0;
    while i < k {
        if at(i) >= b' ' {
            n += 1;
            out.push(at(i));
            i += 1;
            while at(i) & 0xc0 == 0x80 {
                out.push(at(i));
                i += 1;
            }
        } else if at(i) == b'\t' {
            loop {
                n += 1;
                out.push(b' ');
                if n & 7 == 0 || n >= limit {
                    break;
                }
            }
            i += 1;
        } else {
            break;
        }
    }
    (out, tail)
}
fn quoted(v: ValueRef<'_>) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    match v {
        ValueRef::Null => out.extend_from_slice(b"NULL"),
        ValueRef::Text(b) => text::quoted(&mut out, b, b'\'')?,
        ValueRef::Blob(b) => text::hex_blob(&mut out, b, false)?,
        _ => out = text::plain(v, b""),
    }
    Ok(out)
}
fn rule(
    out: &mut dyn Write,
    widths: &[usize],
    left: &[u8],
    middle: &[u8],
    right: &[u8],
    dash: &[u8],
) -> io::Result<()> {
    out.write_all(left)?;
    for (i, &w) in widths.iter().enumerate() {
        text::repeat(out, dash, w.saturating_add(2))?;
        out.write_all(if i + 1 == widths.len() { right } else { middle })?;
    }
    out.write_all(b"\n")
}
pub(crate) fn statement(
    stmt: &mut dyn Rows,
    s: &mut Settings,
    out: &mut Output,
) -> io::Result<Option<Error>> {
    match stmt.step() {
        Ok(Step::Done) => return Ok(None),
        Err(e) => return Ok(Some(e)),
        Ok(Step::Row) => {}
    }
    let columns = stmt.column_count();
    if columns == 0 {
        return Ok(None);
    }
    if s.widths.len() < columns {
        s.widths.resize(columns, 0);
    }
    let mut limits = Vec::new();
    let mut widths = Vec::new();
    let mut header = Vec::new();
    for (i, &w) in s.widths[..columns].iter().enumerate() {
        let limit = if w == 0 {
            s.column.wrap.unsigned_abs()
        } else {
            w.unsigned_abs()
        } as usize;
        limits.push(limit);
        widths.push(w.unsigned_abs() as usize);
        header.push(
            translate(
                stmt.column_name(i).unwrap_or("").as_bytes(),
                limit,
                s.column.wordwrap,
            )
            .0,
        );
    }
    let mut rows: Vec<(Vec<Vec<u8>>, bool)> = Vec::new();
    let mut multiline = false;
    let failure = loop {
        let mut values = Vec::new();
        for i in 0..columns {
            let v = match stmt.column(i) {
                Ok(v) => v,
                Err(e) => return Ok(Some(e)),
            };
            values.push(if s.column.quote {
                quoted(v)?
            } else {
                text::plain(v, &s.null)
            });
        }
        let mut tails = Vec::new();
        for value in &values {
            tails.push(Some(value.as_slice()));
        }
        loop {
            let mut line = Vec::new();
            for i in 0..columns {
                let (part, tail) =
                    translate(tails[i].unwrap_or_default(), limits[i], s.column.wordwrap);
                line.push(part);
                tails[i] = tail;
            }
            let continued = tails.iter().any(Option::is_some);
            multiline |= continued;
            rows.push((line, !continued));
            if !continued {
                break;
            }
        }
        match stmt.step() {
            Ok(Step::Row) => {}
            Ok(Step::Done) => break None,
            Err(e) => break Some(e),
        }
    };
    grow_widths(&mut widths, &header);
    for (row, _) in &rows {
        grow_widths(&mut widths, row);
    }
    let boxmode = s.mode == Mode::Box;
    if s.mode == Mode::Table {
        rule(out, &widths, b"+", b"+", b"+", b"-")?;
    }
    if boxmode {
        rule(
            out,
            &widths,
            "┌".as_bytes(),
            "┬".as_bytes(),
            "┐".as_bytes(),
            "─".as_bytes(),
        )?;
    }
    if s.mode != Mode::Column || s.headers {
        if s.mode != Mode::Column {
            if boxmode {
                out.write_all("│ ".as_bytes())?;
            } else {
                out.direct().write_all(b"| ")?;
            }
        }
        for (i, b) in header.iter().enumerate() {
            if s.mode == Mode::Column {
                text::width_print(out, b, widths[i], s.widths[i] < 0)?;
            } else {
                let n = widths[i].saturating_sub(text::strlen_char(b));
                text::spaces(out, n / 2)?;
                out.write_all(b)?;
                text::spaces(out, n.div_ceil(2))?;
            }
            if s.mode == Mode::Column {
                out.direct()
                    .write_all(if i + 1 == columns { b"\n" } else { b"  " })?;
            } else {
                out.write_all(if boxmode {
                    if i + 1 == columns {
                        " │\n".as_bytes()
                    } else {
                        " │ ".as_bytes()
                    }
                } else if i + 1 == columns {
                    b" |\n"
                } else {
                    b" | "
                })?;
            }
        }
        match s.mode {
            Mode::Column => {
                for (i, &w) in widths.iter().enumerate() {
                    text::repeat(out, b"-", w)?;
                    out.direct()
                        .write_all(if i + 1 == columns { b"\n" } else { b"  " })?;
                }
            }
            Mode::Box => rule(
                out,
                &widths,
                "├".as_bytes(),
                "┼".as_bytes(),
                "┤".as_bytes(),
                "─".as_bytes(),
            )?,
            Mode::Markdown => rule(out, &widths, b"|", b"|", b"|", b"-")?,
            _ => rule(out, &widths, b"+", b"+", b"+", b"-")?,
        }
    }
    for (index, (row, end)) in rows.iter().enumerate() {
        if s.mode != Mode::Column {
            out.write_all(if boxmode { "│ ".as_bytes() } else { b"| " })?;
        }
        for (i, b) in row.iter().enumerate() {
            text::width_print(out, b, widths[i], s.widths[i] < 0)?;
            out.write_all(if s.mode == Mode::Column {
                if i + 1 == columns { b"\n" } else { b"  " }
            } else if boxmode {
                if i + 1 == columns {
                    " │\n".as_bytes()
                } else {
                    " │ ".as_bytes()
                }
            } else if i + 1 == columns {
                b" |\n"
            } else {
                b" | "
            })?;
        }
        if multiline && *end && index + 1 < rows.len() {
            match s.mode {
                Mode::Column => out.write_all(b"\n")?,
                Mode::Table => rule(out, &widths, b"+", b"+", b"+", b"-")?,
                Mode::Box => rule(
                    out,
                    &widths,
                    "├".as_bytes(),
                    "┼".as_bytes(),
                    "┤".as_bytes(),
                    "─".as_bytes(),
                )?,
                _ => {}
            }
        }
    }
    if s.mode == Mode::Table {
        rule(out, &widths, b"+", b"+", b"+", b"-")?;
    }
    if boxmode {
        rule(
            out,
            &widths,
            "└".as_bytes(),
            "┴".as_bytes(),
            "┘".as_bytes(),
            "─".as_bytes(),
        )?;
    }
    Ok(failure)
}

fn grow_widths(widths: &mut [usize], row: &[Vec<u8>]) {
    for (w, b) in widths.iter_mut().zip(row) {
        *w = (*w).max(text::strlen_char(b));
    }
}
