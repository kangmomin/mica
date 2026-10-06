//! Byte encoders ported from the public-domain SQLite 3.45.1 shell.c.
use mica_types::{Value, ValueRef, convert, functions};
use std::io::{self, Write};

/// shell.c IsSpace uses the C locale's six whitespace bytes, including VT.
pub(crate) fn space(c: &u8) -> bool {
    matches!(*c, b' ' | b'\t'..=b'\r')
}
pub(crate) fn trim_start(mut b: &[u8]) -> &[u8] {
    while b.first().is_some_and(space) {
        b = &b[1..];
    }
    b
}

/// C-string view; SQL result blobs use their full length only in typed modes.
pub(crate) fn cstr(b: &[u8]) -> &[u8] {
    b.split(|&c| c == 0).next().unwrap_or_default()
}
pub(crate) fn plain(value: ValueRef<'_>, null: &[u8]) -> Vec<u8> {
    match value {
        ValueRef::Null => null.to_vec(),
        ValueRef::Integer(i) => i.to_string().into_bytes(),
        ValueRef::Real(r) => convert::real_to_text(r).into_bytes(),
        ValueRef::Text(b) | ValueRef::Blob(b) => cstr(b).to_vec(),
    }
}
/// shell.c:19579-19583; retain the original shell's %!.20g implementation.
pub(crate) fn real20(r: f64) -> io::Result<Vec<u8>> {
    match functions::call("printf", &[Value::text("%!.20g"), Value::Real(r)])
        .map_err(io::Error::other)?
    {
        Value::Text(b) => Ok(b.as_bytes().to_vec()),
        _ => Err(io::Error::other("REAL formatting did not return text")),
    }
}
pub(crate) fn quoted(out: &mut dyn Write, b: &[u8], delimiter: u8) -> io::Result<()> {
    // output_quoted_string's mode changes flush the designated FILE, even on Linux.
    if delimiter == b'\'' {
        out.flush()?;
    }
    out.write_all(&[delimiter])?;
    // Emit contiguous runs as shell.c does, rather than locking once per byte.
    let mut tail = cstr(b);
    while let Some(i) = tail.iter().position(|&c| c == delimiter) {
        out.write_all(&tail[..=i])?;
        out.write_all(&[delimiter])?;
        tail = &tail[i + 1..];
    }
    out.write_all(tail)?;
    out.write_all(&[delimiter])?;
    if delimiter == b'\'' {
        out.flush()?;
    }
    Ok(())
}
/// shell.c:18576-18588, used by output_quoted_escaped_string (18642-18705).
fn unused(b: &[u8], first: &[u8], second: &[u8]) -> Vec<u8> {
    for candidate in [first, second] {
        if !b.windows(candidate.len()).any(|w| w == candidate) {
            return candidate.to_vec();
        }
    }
    // At most b.len() distinct candidates can occur in a finite input.
    for i in 0..=b.len() {
        let mut candidate = vec![b'('];
        candidate.extend_from_slice(first);
        candidate.extend_from_slice(i.to_string().as_bytes());
        candidate.push(b')');
        if !b.windows(candidate.len()).any(|w| w == candidate) {
            return candidate;
        }
    }
    Vec::new()
}
pub(crate) fn quoted_escaped(out: &mut dyn Write, b: &[u8]) -> io::Result<()> {
    // shell.c:18646,18700: flush before and after the complete escaped value.
    out.flush()?;
    let b = cstr(b);
    let nl = b.contains(&b'\n').then(|| unused(b, b"\\n", b"\\012"));
    let cr = b.contains(&b'\r').then(|| unused(b, b"\\r", b"\\015"));
    if nl.is_some() {
        out.write_all(b"replace(")?;
    }
    if cr.is_some() {
        out.write_all(b"replace(")?;
    }
    out.write_all(b"'")?;
    for &c in b {
        match c {
            b'\'' => out.write_all(b"''")?,
            b'\n' => out.write_all(nl.as_deref().unwrap_or_default())?,
            b'\r' => out.write_all(cr.as_deref().unwrap_or_default())?,
            _ => out.write_all(&[c])?,
        }
    }
    out.write_all(b"'")?;
    for (token, code) in [(cr, 13), (nl, 10)] {
        if let Some(t) = token {
            out.write_all(b",'")?;
            out.write_all(&t)?;
            write!(out, "',char({code}))")?;
        }
    }
    out.flush()
}
pub(crate) fn hex_blob(out: &mut dyn Write, bytes: &[u8], upper: bool) -> io::Result<()> {
    out.write_all(if upper { b"X'" } else { b"x'" })?;
    for b in bytes {
        write!(out, "{b:02x}")?;
    }
    out.write_all(b"'")
}
/// shell.c:1075-1102 zSkipValidUtf8 checks byte structure, not Unicode validity.
fn utf8_sequence(b: &[u8]) -> usize {
    let Some(&c) = b.first() else {
        return 0;
    };
    if c < 0x80 {
        return usize::from(c >= 0x20);
    }
    if c & 0xc0 != 0xc0 {
        return 0;
    }
    let count = c.leading_ones() as usize;
    if !(2..=4).contains(&count) || b.len() < count || !b[1..count].iter().all(|c| c & 0xc0 == 0x80)
    {
        return 0;
    }
    count
}
/// output_c_string, shell.c:18727-18764 (including raw valid UTF-8).
pub(crate) fn c_string(out: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    let mut b = cstr(bytes);
    out.write_all(b"\"")?;
    while let Some((&c, rest)) = b.split_first() {
        let escaped = match c {
            b'\\' => Some(b'\\'),
            b'"' => Some(b'"'),
            b'\t' => Some(b't'),
            b'\n' => Some(b'n'),
            b'\r' => Some(b'r'),
            12 => Some(b'f'),
            _ => None,
        };
        if let Some(e) = escaped {
            out.write_all(&[b'\\', e])?;
            b = rest;
            continue;
        }
        let n = utf8_sequence(b);
        if n > 0 && c != 127 {
            out.write_all(&b[..n])?;
            b = &b[n..];
        } else {
            write!(out, "\\{c:03o}")?;
            b = rest;
        }
    }
    out.write_all(b"\"")
}
/// output_json_string, shell.c:18769-18813; the missing slash in u%04x is intentional.
pub(crate) fn json_string(out: &mut dyn Write, mut b: &[u8]) -> io::Result<()> {
    out.write_all(b"\"")?;
    while let Some((&c, rest)) = b.split_first() {
        let escaped = match c {
            b'\\' => Some(b'\\'),
            b'"' => Some(b'"'),
            8 => Some(b'b'),
            12 => Some(b'f'),
            b'\n' => Some(b'n'),
            b'\r' => Some(b'r'),
            b'\t' => Some(b't'),
            _ => None,
        };
        if let Some(e) = escaped {
            out.write_all(&[b'\\', e])?;
            b = rest;
            continue;
        }
        let n = utf8_sequence(b);
        if n > 0 {
            out.write_all(&b[..n])?;
            b = &b[n..];
        } else {
            write!(out, "u{:04x}", i32::from(c as i8) as u32)?;
            b = rest;
        }
    }
    out.write_all(b"\"")
}
pub(crate) fn html(out: &mut dyn Write, b: &[u8]) -> io::Result<()> {
    for &c in cstr(b) {
        out.write_all(match c {
            b'<' => b"&lt;",
            b'>' => b"&gt;",
            b'&' => b"&amp;",
            b'"' => b"&quot;",
            b'\'' => b"&#39;",
            _ => std::slice::from_ref(&c),
        })?;
    }
    Ok(())
}
/// needCsvQuote and output_csv, shell.c:18854-18902.
pub(crate) fn csv(
    out: &mut dyn Write,
    b: Option<&[u8]>,
    separator: &[u8],
    null: &[u8],
) -> io::Result<()> {
    let Some(b) = b else {
        return out.write_all(null);
    };
    let b = cstr(b);
    if b.is_empty()
        || b.iter()
            .any(|&c| c <= 32 || c >= 127 || c == b'\'' || c == b'"')
        || separator.is_empty()
        || b.windows(separator.len()).any(|w| w == separator)
    {
        quoted(out, b, b'"')
    } else {
        out.write_all(b)
    }
}
/// strlenChar (shell.c:1706); deliberately counts non-continuation bytes.
pub(crate) fn strlen_char(b: &[u8]) -> usize {
    cstr(b).iter().filter(|&&c| c & 0xc0 != 0x80).count()
}
pub(crate) fn width_print(
    out: &mut dyn Write,
    b: &[u8],
    width: usize,
    right: bool,
) -> io::Result<()> {
    let b = cstr(b);
    let mut n = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] & 0xc0 != 0x80 {
            n += 1;
            if n == width {
                i += 1;
                while b.get(i).is_some_and(|c| c & 0xc0 == 0x80) {
                    i += 1;
                }
                break;
            }
        }
        i += 1;
    }
    if n >= width {
        out.write_all(&b[..i])
    } else {
        if right {
            spaces(out, width - n)?;
        }
        out.write_all(b)?;
        if !right {
            spaces(out, width - n)?;
        }
        Ok(())
    }
}
pub(crate) fn spaces(out: &mut dyn Write, n: usize) -> io::Result<()> {
    repeat(out, b" ", n)
}
pub(crate) fn repeat(out: &mut dyn Write, b: &[u8], n: usize) -> io::Result<()> {
    for _ in 0..n {
        out.write_all(b)?;
    }
    Ok(())
}
pub(crate) fn identifier(out: &mut dyn Write, name: &[u8]) -> io::Result<()> {
    let name = cstr(name);
    if !name
        .first()
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        || name
            .iter()
            .any(|c| !c.is_ascii_alphanumeric() && *c != b'_')
        || KEYWORDS
            .split_ascii_whitespace()
            .any(|k| name.eq_ignore_ascii_case(k.as_bytes()))
    {
        quoted(out, name, b'"')
    } else {
        out.write_all(name)
    }
}
/// sqlite3Utf8Read, sqlite3.c:34149: accept SQLite's byte sequences,
/// replacing overlong encodings, surrogates, and U+FFFE/U+FFFF.
fn utf8_read(b: &[u8], pos: &mut usize) -> u32 {
    let Some(&first) = b.get(*pos) else {
        return 0;
    };
    *pos += 1;
    let mut c = u32::from(first);
    if first >= 0xc0 {
        c &= match first {
            0xc0..=0xdf => 31,
            0xe0..=0xef => 15,
            0xf0..=0xf7 => 7,
            0xf8..=0xfb => 3,
            0xfc..=0xfd => 1,
            _ => 0,
        };
        while let Some(&byte) = b.get(*pos) {
            if byte & 0xc0 != 0x80 {
                break;
            }
            c = c.wrapping_shl(6).wrapping_add(u32::from(byte & 63));
            *pos += 1;
        }
        if c < 128 || c & 0xfffff800 == 0xd800 || c & 0xfffffffe == 0xfffe {
            c = 0xfffd;
        }
    }
    c
}
/// patternCompare, sqlite3.c:128574-128697. Keep the wildcard retry position
/// explicitly rather than recursing on user input; there is no SQL pattern limit.
fn pattern_compare(pattern: &[u8], value: &[u8], glob: bool, escape: Option<u8>) -> bool {
    let pattern = cstr(pattern);
    let value = cstr(value);
    let (all, one) = if glob { (b'*', b'?') } else { (b'%', b'_') };
    let mut p = 0;
    let mut t = 0;
    let mut star = None;
    loop {
        let c = utf8_read(pattern, &mut p);
        if c == u32::from(all) {
            star = Some((p, t));
            if p == pattern.len() {
                return true;
            }
            continue;
        }
        let mut matched = false;
        if c == 0 {
            if t == value.len() {
                return true;
            }
        } else {
            let d = utf8_read(value, &mut t);
            if glob && c == u32::from(b'[') {
                let mut next = utf8_read(pattern, &mut p);
                let invert = next == u32::from(b'^');
                if invert {
                    next = utf8_read(pattern, &mut p);
                }
                let mut seen = false;
                if next == u32::from(b']') {
                    seen = d == next;
                    next = utf8_read(pattern, &mut p);
                }
                let mut prior = 0;
                while next != 0 && next != u32::from(b']') {
                    if next == u32::from(b'-')
                        && prior > 0
                        && pattern.get(p).is_some_and(|&c| c != b']')
                    {
                        next = utf8_read(pattern, &mut p);
                        seen |= prior <= d && d <= next;
                        prior = 0;
                    } else {
                        seen |= d == next;
                        prior = next;
                    }
                    next = utf8_read(pattern, &mut p);
                }
                matched = d != 0 && next != 0 && seen != invert;
            } else {
                let escaped = !glob && escape.map(u32::from) == Some(c);
                let c = if escaped {
                    utf8_read(pattern, &mut p)
                } else {
                    c
                };
                matched = c != 0
                    && d != 0
                    && (c == d
                        || (!glob
                            && c < 128
                            && d < 128
                            && (c as u8).eq_ignore_ascii_case(&(d as u8)))
                        || (!escaped && c == u32::from(one)));
            }
        }
        if matched {
            continue;
        }
        let Some((retry, mut next)) = star else {
            return false;
        };
        if next == value.len() {
            return false;
        }
        utf8_read(value, &mut next);
        star = Some((retry, next));
        p = retry;
        t = next;
    }
}
/// sqlite3_strglob, sqlite3.c:128707, independent of SQL's guarded scalar.
pub(crate) fn strglob(pattern: &[u8], value: &[u8]) -> bool {
    pattern_compare(pattern, value, true, None)
}
/// sqlite3_strlike, sqlite3.c:128715, ASCII folding with an optional byte escape.
pub(crate) fn strlike(pattern: &[u8], value: &[u8], escape: Option<u8>) -> bool {
    pattern_compare(pattern, value, false, escape)
}
/// integerValue, shell.c:1847-1888; C integer overflow is made explicitly wrapping.
pub(crate) fn integer(b: &[u8]) -> i64 {
    let mut b = cstr(b);
    let negative = b.first() == Some(&b'-');
    if matches!(b.first(), Some(b'+' | b'-')) {
        b = &b[1..];
    }
    let hex = b.starts_with(b"0x");
    if hex {
        b = &b[2..];
    }
    let mut v = 0_i64;
    let mut n = 0;
    for &c in b {
        let digit = if hex {
            hex_digit(c)
        } else if c.is_ascii_digit() {
            Some(c - b'0')
        } else {
            None
        };
        let Some(d) = digit else {
            break;
        };
        v = v
            .wrapping_mul(if hex { 16 } else { 10 })
            .wrapping_add(i64::from(d));
        n += 1;
    }
    for (suffix, mult) in [
        (b"KiB".as_slice(), 1024_i64),
        (b"MiB", 1048576),
        (b"GiB", 1073741824),
        (b"KB", 1000),
        (b"MB", 1000000),
        (b"GB", 1000000000),
        (b"K", 1000),
        (b"M", 1000000),
        (b"G", 1000000000),
    ] {
        if b[n..].eq_ignore_ascii_case(suffix) {
            v = v.wrapping_mul(mult);
            break;
        }
    }
    if negative { v.wrapping_neg() } else { v }
}
pub(crate) fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

// sqlite3.c:176541-176646 keywordhash.h, default SQLite 3.45.1 keywords.
const KEYWORDS: &str = "ABORT ACTION ADD AFTER ALL ALTER ALWAYS ANALYZE AND AS ASC ATTACH AUTOINCREMENT BEFORE BEGIN BETWEEN BY CASCADE CASE CAST CHECK COLLATE COLUMN COMMIT CONFLICT CONSTRAINT CREATE CROSS CURRENT CURRENT_DATE CURRENT_TIME CURRENT_TIMESTAMP DATABASE DEFAULT DEFERRABLE DEFERRED DELETE DESC DETACH DISTINCT DO DROP EACH ELSE END ESCAPE EXCEPT EXCLUDE EXCLUSIVE EXISTS EXPLAIN FAIL FILTER FIRST FOLLOWING FOR FOREIGN FROM FULL GENERATED GLOB GROUP GROUPS HAVING IF IGNORE IMMEDIATE IN INDEX INDEXED INITIALLY INNER INSERT INSTEAD INTERSECT INTO IS ISNULL JOIN KEY LAST LEFT LIKE LIMIT MATCH MATERIALIZED NATURAL NO NOT NOTHING NOTNULL NULL NULLS OF OFFSET ON OR ORDER OTHERS OUTER OVER PARTITION PLAN PRAGMA PRECEDING PRIMARY QUERY RAISE RANGE RECURSIVE REFERENCES REGEXP REINDEX RELEASE RENAME REPLACE RESTRICT RETURNING RIGHT ROLLBACK ROW ROWS SAVEPOINT SELECT SET TABLE TEMP TEMPORARY THEN TIES TO TRANSACTION TRIGGER UNBOUNDED UNION UNIQUE UPDATE USING VACUUM VALUES VIEW VIRTUAL WHEN WHERE WINDOW WITH WITHOUT";
