//! Rendering of result values the way upstream's SQLite driver does (`slt_sqlite.c` `sqliteQuery`).

use mica_types::{Value, ValueRef};

/// One result value for type character `ty` (`T`, `I` or `R`).
pub fn render(v: ValueRef<'_>, ty: u8) -> String {
    match (v, ty) {
        (ValueRef::Null, _) => "NULL".to_string(),
        (_, b'I') => (column_int64(v) as i32).to_string(),
        (_, b'R') => r_value(column_double(v)),
        _ => {
            let text = column_text(v);
            // The C string ends at the first NUL; an empty one is "(empty)"; then every byte outside
            // ' '..='~' (UTF-8 bytes included, `char` being signed) becomes '@'.
            let text = match text.iter().position(|&b| b == 0) {
                Some(n) => &text[..n],
                None => &text[..],
            };
            if text.is_empty() {
                return "(empty)".to_string();
            }
            text.iter()
                .map(|&b| {
                    if (b' '..=b'~').contains(&b) {
                        b as char
                    } else {
                        '@'
                    }
                })
                .collect()
        }
    }
}

/// `sqlite3_column_text` bytes of a non-NULL value.
fn column_text(v: ValueRef<'_>) -> Vec<u8> {
    match v {
        ValueRef::Null => Vec::new(),
        ValueRef::Integer(i) => i.to_string().into_bytes(),
        ValueRef::Real(r) => mica_types::convert::real_to_text(r).into_bytes(),
        ValueRef::Text(t) | ValueRef::Blob(t) => t.to_vec(),
    }
}

/// `sqlite3_snprintf("%.3f", r)` (slt_sqlite.c:278): SQLite's printf, which keeps 16 significant digits
/// and pads with zeros (`-9223372036854775808.0` prints `-9223372036854776000.000`).
fn r_value(r: f64) -> String {
    match mica_types::functions::call("printf", &[Value::text("%.3f"), Value::Real(r)]) {
        Ok(Value::Text(t)) => String::from_utf8_lossy(t.as_bytes()).into_owned(),
        _ => format!("{r:.3}"),
    }
}

/// `sqlite3_column_int64` (sqlite3VdbeIntValue): REALs truncate and saturate, text and blobs read
/// their integer prefix as sqlite3Atoi64 does.
fn column_int64(v: ValueRef<'_>) -> i64 {
    match v {
        ValueRef::Null => 0,
        ValueRef::Integer(i) => i,
        ValueRef::Real(r) => r as i64,
        ValueRef::Text(t) | ValueRef::Blob(t) => atoi64_prefix(t),
    }
}

/// `sqlite3_column_double` (sqlite3VdbeRealValue): text and blobs read their numeric prefix.
fn column_double(v: ValueRef<'_>) -> f64 {
    match v {
        ValueRef::Null => 0.0,
        ValueRef::Integer(i) => i as f64,
        ValueRef::Real(r) => r,
        ValueRef::Text(t) | ValueRef::Blob(t) => atof_prefix(t),
    }
}

fn skip_space(b: &[u8]) -> &[u8] {
    let n = b
        .iter()
        .take_while(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r'))
        .count();
    &b[n..]
}

fn atoi64_prefix(b: &[u8]) -> i64 {
    let b = skip_space(b);
    let (neg, b) = match b.first() {
        Some(b'-') => (true, &b[1..]),
        Some(b'+') => (false, &b[1..]),
        _ => (false, b),
    };
    let mut v: i128 = 0;
    for &c in b.iter().take_while(|c| c.is_ascii_digit()) {
        v = (v * 10 + i128::from(c - b'0')).min(i128::from(i64::MAX) + 1);
    }
    let v = if neg { -v } else { v };
    v.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

fn atof_prefix(b: &[u8]) -> f64 {
    let b = skip_space(b);
    let mut n = 0;
    if matches!(b.first(), Some(b'-' | b'+')) {
        n += 1;
    }
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let int_digits = digits(n);
    n += int_digits;
    let mut frac_digits = 0;
    if b.get(n) == Some(&b'.') {
        frac_digits = digits(n + 1);
        if int_digits + frac_digits > 0 {
            n += 1 + frac_digits;
        }
    }
    if int_digits + frac_digits == 0 {
        return 0.0;
    }
    if matches!(b.get(n), Some(b'e' | b'E')) {
        let mut m = n + 1;
        if matches!(b.get(m), Some(b'-' | b'+')) {
            m += 1;
        }
        let e = digits(m);
        if e > 0 {
            n = m + e;
        }
    }
    std::str::from_utf8(&b[..n])
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendering_like_slt_sqlite() {
        assert_eq!(render(ValueRef::Null, b'T'), "NULL");
        assert_eq!(render(ValueRef::Text(b""), b'T'), "(empty)");
        assert_eq!(render(ValueRef::Text("é\tx".as_bytes()), b'T'), "@@@x");
        assert_eq!(render(ValueRef::Integer(5_000_000_000), b'I'), "705032704");
        assert_eq!(render(ValueRef::Real(-2.7), b'I'), "-2");
        assert_eq!(render(ValueRef::Text(b" 12abc"), b'I'), "12");
        assert_eq!(render(ValueRef::Integer(3), b'R'), "3.000");
        assert_eq!(render(ValueRef::Text(b"1.25e1x"), b'R'), "12.500");
        assert_eq!(
            render(ValueRef::Real(-9223372036854775808.0), b'R'),
            "-9223372036854776000.000"
        );
        assert_eq!(render(ValueRef::Real(0.0005), b'R'), "0.001");
        assert_eq!(render(ValueRef::Integer(-7), b'T'), "-7");
    }
}
