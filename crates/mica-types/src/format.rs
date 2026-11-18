//! SQLite SQL printf/format subset, including numeric, string, quoting and
//! ordinal conversions (sqlite3.c:31038–31643). Internal %T/%S/%z ownership
//! operations are not exposed; SQL %z is simply %s, as in the oracle.
use crate::{Error, Result, ResultCode, Value, convert::*, functions::too_big, utf8};

#[derive(Default)]
struct Flags {
    left: bool,
    zero: bool,
    alternate: bool,
    characters: bool,
    comma: bool,
    prefix: Option<u8>,
    width: usize,
    precision: Option<usize>,
}

struct Arguments<'a> {
    values: &'a [Value],
    index: usize,
}
impl Arguments<'_> {
    fn next(&mut self) -> &Value {
        let result = self.values.get(self.index).unwrap_or(&Value::Null);
        self.index += 1;
        result
    }
}

pub(crate) fn call(args: &[Value], limit: usize) -> Result<Value> {
    // printfFunc (sqlite3.c:128157) builds the text in a StrAccum capped at the length limit and returns
    // what it holds: a result over the limit is NULL, not an error.
    match render(args, limit) {
        Err(e) if e.code == ResultCode::TooBig => Ok(Value::Null),
        other => other,
    }
}

fn render(args: &[Value], limit: usize) -> Result<Value> {
    let Some(format) = args.first().filter(|v| !matches!(v, Value::Null)) else {
        return Ok(Value::Null);
    };
    let format = text_bytes(format);
    let format = c_string(format.as_bytes());
    let mut p = 0;
    let mut out = Vec::new();
    let mut converted = false;
    let mut args = Arguments {
        values: args.get(1..).unwrap_or_default(),
        index: 0,
    };
    while let Some(&c) = format.get(p) {
        p += 1;
        if c != b'%' {
            append(&mut out, &[c], limit)?;
            continue;
        }
        if p == format.len() {
            append(&mut out, b"%", limit)?;
            break;
        }
        let mut flags = Flags::default();
        while let Some(&c) = format.get(p) {
            match c {
                b'-' => flags.left = true,
                b'+' => flags.prefix = Some(b'+'),
                b' ' => flags.prefix = Some(b' '),
                b'#' => flags.alternate = true,
                b'!' => flags.characters = true,
                b'0' => flags.zero = true,
                b',' => flags.comma = true,
                _ => break,
            }
            p += 1;
        }
        if format.get(p) == Some(&b'*') {
            p += 1;
            let width = to_integer(args.next()) as i32;
            if width < 0 {
                flags.left = true;
                flags.width = width.checked_neg().unwrap_or(0) as usize;
            } else {
                flags.width = width as usize;
            }
        } else {
            flags.width = number(format, &mut p);
        }
        if format.get(p) == Some(&b'.') {
            p += 1;
            flags.precision = if format.get(p) == Some(&b'*') {
                p += 1;
                let n = to_integer(args.next()) as i32;
                n.checked_abs().map(|n| n as usize)
            } else {
                Some(number(format, &mut p))
            };
        }
        if format.get(p) == Some(&b'l') {
            p += 1;
            if format.get(p) == Some(&b'l') {
                p += 1;
            }
        }
        if flags.width > limit || flags.precision.is_some_and(|n| n > limit) {
            return Err(too_big());
        }
        let Some(&kind) = format.get(p) else {
            break;
        };
        p += 1;
        let mut part = match kind {
            b'd' | b'i' | b'u' | b'x' | b'X' | b'o' | b'p' | b'r' => {
                integer(to_integer(args.next()), kind, &flags)
            }
            b'f' | b'e' | b'E' | b'g' | b'G' => floating(to_real(args.next()), kind, &flags),
            b's' | b'z' | b'q' | b'Q' | b'w' => string(args.next(), kind, &flags),
            b'c' => {
                let text = text_bytes(args.next());
                let bytes = text.as_bytes();
                let first = bytes.first().copied().unwrap_or(0);
                let mut unit = vec![first];
                let mut i = 1;
                if first >= 0xc0 {
                    while i < 4 && bytes.get(i).is_some_and(|c| c & 0xc0 == 0x80) {
                        unit.push(bytes[i]);
                        i += 1;
                    }
                }
                let count = flags.precision.unwrap_or(1).max(1);
                if unit.len().saturating_mul(count) > limit {
                    return Err(too_big());
                }
                flags.characters = true;
                unit.repeat(count)
            }
            b'n' => {
                converted = true;
                continue;
            }
            b'%' => vec![b'%'],
            _ => break,
        };
        converted = true;
        let count = if flags.characters && matches!(kind, b's' | b'z' | b'q' | b'Q' | b'w' | b'c') {
            part.len() - part.iter().filter(|&&b| b & 0xc0 == 0x80).count()
        } else {
            part.len()
        };
        let padding = flags.width.saturating_sub(count);
        if part.len().saturating_add(padding) > limit.saturating_sub(out.len()) {
            return Err(too_big());
        }
        if !flags.left {
            append_padding(&mut out, padding, limit)?;
        }
        out.append(&mut part);
        if flags.left {
            append_padding(&mut out, padding, limit)?;
        }
    }
    // A format with no literals/conversions leaves StrAccum unallocated; a
    // valid conversion producing zero bytes still produces empty SQL TEXT.
    Ok(if out.is_empty() && !converted {
        Value::Null
    } else {
        Value::Text(out.into())
    })
}

fn number(bytes: &[u8], pos: &mut usize) -> usize {
    let mut value = 0_u32;
    while let Some(c @ b'0'..=b'9') = bytes.get(*pos) {
        value = value.wrapping_mul(10).wrapping_add(u32::from(c - b'0'));
        *pos += 1;
    }
    (value & 0x7fffffff) as usize
}
fn c_string(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len())]
}
fn append(out: &mut Vec<u8>, part: &[u8], limit: usize) -> Result<()> {
    if part.len() > limit.saturating_sub(out.len()) {
        return Err(too_big());
    }
    out.try_reserve(part.len())
        .map_err(|_| Error::new(ResultCode::NoMem, "out of memory"))?;
    out.extend_from_slice(part);
    Ok(())
}
fn append_padding(out: &mut Vec<u8>, n: usize, limit: usize) -> Result<()> {
    if n > limit.saturating_sub(out.len()) {
        return Err(too_big());
    }
    out.try_reserve(n)
        .map_err(|_| Error::new(ResultCode::NoMem, "out of memory"))?;
    out.resize(out.len() + n, b' ');
    Ok(())
}

fn integer(value: i64, kind: u8, f: &Flags) -> Vec<u8> {
    let signed = matches!(kind, b'd' | b'i' | b'r');
    let n = if signed {
        value.unsigned_abs()
    } else {
        value as u64
    };
    let prefix = if signed {
        if value < 0 { Some(b'-') } else { f.prefix }
    } else {
        None
    };
    let mut text = match kind {
        b'x' => format!("{n:x}"),
        b'X' | b'p' => format!("{n:X}"),
        b'o' => format!("{n:o}"),
        _ => n.to_string(),
    };
    if kind == b'r' {
        text.push_str(if (n / 10) % 10 == 1 {
            "th"
        } else {
            match n % 10 {
                1 => "st",
                2 => "nd",
                3 => "rd",
                _ => "th",
            }
        });
    }
    let precision = f.precision.unwrap_or(0).max(if f.zero {
        f.width.saturating_sub(usize::from(prefix.is_some()))
    } else {
        0
    });
    if precision > text.len() {
        text = format!("{}{}", "0".repeat(precision - text.len()), text);
    }
    if f.comma && matches!(kind, b'd' | b'i' | b'u') {
        let mut grouped = String::new();
        for (i, c) in text.chars().enumerate() {
            if i > 0 && (text.len() - i).is_multiple_of(3) {
                grouped.push(',');
            }
            grouped.push(c);
        }
        text = grouped;
    }
    if let Some(prefix) = prefix {
        text.insert(0, char::from(prefix));
    }
    if f.alternate && n != 0 {
        text.insert_str(
            0,
            match kind {
                b'x' => "0x",
                b'X' | b'p' => "0X",
                b'o' => "0",
                _ => "",
            },
        );
    }
    text.into_bytes()
}

fn floating(value: f64, kind: u8, f: &Flags) -> Vec<u8> {
    let mut text = format_float_flags(
        value,
        kind.to_ascii_lowercase(),
        f.precision.unwrap_or(6),
        f.characters,
        f.alternate,
        f.zero,
    );
    if kind.is_ascii_uppercase() {
        text = text.replace('e', "E");
    }
    if value >= 0.0
        && let Some(prefix) = f.prefix
    {
        text.insert(0, char::from(prefix));
    }
    if f.comma {
        let start = usize::from(text.starts_with(['-', '+', ' ']));
        let end = text.find(['.', 'e', 'E']).unwrap_or(text.len());
        if text
            .get(start..end)
            .is_some_and(|s| s.bytes().all(|c| c.is_ascii_digit()))
        {
            let mut i = end.saturating_sub(3);
            while i > start {
                text.insert(i, ',');
                i = i.saturating_sub(3);
            }
        }
    }
    if f.zero && !f.left && text.len() < f.width {
        let at = usize::from(text.starts_with(['-', '+', ' ']));
        text.insert_str(at, &"0".repeat(f.width - text.len()));
    }
    text.into_bytes()
}

fn string(value: &Value, kind: u8, f: &Flags) -> Vec<u8> {
    let null = matches!(value, Value::Null);
    let text = if null && matches!(kind, b'q' | b'Q' | b'w') {
        crate::Bytes::from(if kind == b'Q' { "NULL" } else { "(NULL)" })
    } else {
        text_bytes(value)
    };
    let mut part = c_string(text.as_bytes());
    if let Some(n) = f.precision {
        let length = if f.characters {
            utf8::boundaries(part, true)
                .get(n)
                .copied()
                .unwrap_or(part.len())
        } else {
            n.min(part.len())
        };
        part = &part[..length];
    }
    if matches!(kind, b's' | b'z') {
        return part.to_vec();
    }
    let quote = if kind == b'w' { b'"' } else { b'\'' };
    let surround = kind == b'Q' && !null;
    let mut out = Vec::new();
    if surround {
        out.push(quote);
    }
    for &c in part {
        out.push(c);
        if c == quote {
            out.push(c);
        }
    }
    if surround {
        out.push(quote);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sql_format_has_no_memory_write_conversion() {
        assert_eq!(
            call(&[Value::text("%n%d"), Value::Integer(7)], 100).unwrap(),
            Value::text("7")
        );
        assert_eq!(call(&[Value::text("%999d")], 20).unwrap(), Value::Null);
    }
}
