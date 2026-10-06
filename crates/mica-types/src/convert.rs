//! SQLite UTF-8 numeric conversion, casts and storage affinity.
use crate::{Affinity, Bytes, Value, decimal::Extended};

/// Reproduce `(sqlite3_int64)r` in the pinned SQLite 3.45.1 x86-64 build.
/// Values in [-2^63, 2^63) truncate toward zero; every other value, including
/// NaN and either infinity, yields `i64::MIN` (the `cvttsd2si` indefinite value).
/// Used by date.c (sqlite3.c:24383) and insert rendering (shell.c:19496).
pub fn c_cast_f64_to_i64(value: f64) -> i64 {
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&value) {
        value as i64
    } else {
        i64::MIN
    }
}

/// Interpret an unsigned SQL numeric token, optionally with a directly applied
/// unary minus. Keep this separate from CAST/text conversion: SQL accepts hex,
/// and decimal -9223372036854775808 is INTEGER. A negated minimum hex integer
/// is an error (`codeInteger`, sqlite3.c:112288–112325). The parser retains the
/// original token so the engine can call this before evaluating unary minus.
pub fn numeric_literal(token: &str, negative: bool) -> crate::Result<Value> {
    let invalid = || {
        crate::Error::new(
            crate::ResultCode::Error,
            format!("invalid numeric literal: {token}"),
        )
    };
    if token.starts_with("0x") || token.starts_with("0X") {
        let hex = token.get(2..).unwrap_or_default();
        let value = u64::from_str_radix(hex, 16).map_err(|_| {
            crate::Error::new(
                crate::ResultCode::Error,
                format!(
                    "hex literal too big: {}{token}",
                    if negative { "-" } else { "" }
                ),
            )
        })? as i64;
        if negative && value == i64::MIN {
            return Err(crate::Error::new(
                crate::ResultCode::Error,
                format!("hex literal too big: -{token}"),
            ));
        }
        return Ok(Value::Integer(if negative { -value } else { value }));
    }
    if token.is_empty() || token.bytes().any(space) || token.starts_with(['+', '-']) {
        return Err(invalid());
    }
    let real = parse_real(token.as_bytes());
    if real.kind <= 0 {
        return Err(invalid());
    }
    if real.kind == 1 {
        let (integer, status) = parse_integer(token.as_bytes());
        if status == 0 {
            return Ok(Value::Integer(if negative { -integer } else { integer }));
        }
        if status == 3 && negative {
            return Ok(Value::Integer(i64::MIN));
        }
    }
    Ok(Value::real(if negative { -real.value } else { real.value }))
}

fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Result of `sqlite3AtoF` (sqlite3.c:35050). `kind` is 1 for an entire
/// integer string, 2/3 for decimal/exponent strings, 0/-1 for invalid suffixes.
/// The converted prefix is returned even when `kind <= 0`.
#[derive(Clone, Copy, Debug)]
pub struct ParsedReal {
    pub value: f64,
    pub kind: i32,
}

/// Convert a decimal prefix using the reference's significand truncation and
/// long-double scaling. Hexadecimal text is deliberately not recognized.
pub fn parse_real(bytes: &[u8]) -> ParsedReal {
    let mut p = 0;
    while bytes.get(p).is_some_and(|&c| space(c)) {
        p += 1;
    }
    let negative = bytes.get(p) == Some(&b'-');
    if matches!(bytes.get(p), Some(b'+' | b'-')) {
        p += 1;
    }
    let mut s = 0_u64;
    let mut d = 0_i32;
    let mut digits = 0;
    const MAX_SIGNIFICAND: u64 = (u64::MAX - 9) / 10;
    while let Some(c @ b'0'..=b'9') = bytes.get(p) {
        if s < MAX_SIGNIFICAND {
            s = s * 10 + u64::from(c - b'0');
            digits += 1;
        } else {
            d = d.saturating_add(1);
        }
        p += 1;
    }
    let mut kind = 1;
    if bytes.get(p) == Some(&b'.') {
        p += 1;
        kind += 1;
        while let Some(c @ b'0'..=b'9') = bytes.get(p) {
            if s < MAX_SIGNIFICAND {
                s = s * 10 + u64::from(c - b'0');
                d = d.saturating_sub(1);
                digits += 1;
            }
            p += 1;
        }
    }
    let mut e = 0_i32;
    let mut valid_exp = true;
    if matches!(bytes.get(p), Some(b'e' | b'E')) {
        p += 1;
        kind += 1;
        valid_exp = false;
        let neg_exp = bytes.get(p) == Some(&b'-');
        if matches!(bytes.get(p), Some(b'+' | b'-')) {
            p += 1;
        }
        while let Some(c @ b'0'..=b'9') = bytes.get(p) {
            e = (e * 10 + i32::from(c - b'0')).min(10000);
            p += 1;
            valid_exp = true;
        }
        if neg_exp {
            e = -e;
        }
    }
    while bytes.get(p).is_some_and(|&c| space(c)) {
        p += 1;
    }
    let status = if p == bytes.len() && digits > 0 && valid_exp {
        kind
    } else if kind >= 2 && (kind == 3 || valid_exp) && digits > 0 {
        -1
    } else {
        0
    };
    e = e.saturating_add(d);
    let mut value = 0.0;
    if s != 0 {
        while e > 0 && s < u64::MAX / 10 {
            s *= 10;
            e -= 1;
        }
        while e < 0 && s.is_multiple_of(10) {
            s /= 10;
            e += 1;
        }
        let mut ext = Extended::integer(s);
        // Beyond these exponents the binary64 result is certain; bound hostile input work.
        if e > 400 {
            value = f64::INFINITY;
        } else if e >= -400 {
            for k in [100, 10, 1] {
                while e >= k {
                    ext.multiply(Extended::power10(k));
                    e -= k;
                }
                while e <= -k {
                    ext.multiply(Extended::power10(-k));
                    e += k;
                }
            }
            // sqlite3.c:35188 checks against DBL_MAX in extended precision
            // before conversion; values just above it become infinity even
            // when a correctly rounded binary64 conversion would round down.
            value = if ext > Extended::float(f64::MAX) {
                f64::INFINITY
            } else {
                ext.to_float()
            };
        }
    }
    ParsedReal {
        value: if negative { -value } else { value },
        kind: status,
    }
}

/// Integer prefix and `sqlite3Atoi64` status (-1 no digits, 0 complete,
/// 1 suffix, 2 overflow, 3 positive 2^63). Overflow saturates (sqlite3.c:35330).
pub fn parse_integer(bytes: &[u8]) -> (i64, i32) {
    let mut p = 0;
    while bytes.get(p).is_some_and(|&c| space(c)) {
        p += 1;
    }
    let neg = bytes.get(p) == Some(&b'-');
    if matches!(bytes.get(p), Some(b'+' | b'-')) {
        p += 1;
    }
    let start = p;
    let mut value = 0_u64;
    let mut overflow = false;
    while let Some(c @ b'0'..=b'9') = bytes.get(p) {
        match value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(c - b'0')))
        {
            Some(v) => value = v,
            None => overflow = true,
        }
        p += 1;
    }
    let mut status = if p == start {
        -1
    } else if bytes.get(p..).unwrap_or_default().iter().all(|&c| space(c)) {
        0
    } else {
        1
    };
    let limit = (i64::MAX as u64) + u64::from(neg);
    if overflow || value > limit {
        status = if !overflow && value == 1_u64 << 63 {
            3
        } else {
            2
        };
        return (if neg { i64::MIN } else { i64::MAX }, status);
    }
    (
        if neg {
            (value as i64).wrapping_neg()
        } else {
            value as i64
        },
        status,
    )
}

/// SQLite's integer extraction: decimal prefix for TEXT/BLOB, saturating REAL truncation.
pub fn to_integer(v: &Value) -> i64 {
    match v {
        Value::Integer(i) => *i,
        Value::Real(r) => *r as i64,
        Value::Text(b) | Value::Blob(b) => parse_integer(b.as_bytes()).0,
        Value::Null => 0,
    }
}

/// SQLite's real extraction, including prefix conversion and NULL -> 0.0.
pub fn to_real(v: &Value) -> f64 {
    match v {
        Value::Integer(i) => *i as f64,
        Value::Real(r) => *r,
        Value::Text(b) | Value::Blob(b) => parse_real(b.as_bytes()).value,
        Value::Null => 0.0,
    }
}

/// Numeric classification used by arithmetic (`computeNumericType`, sqlite3.c:93015).
pub fn arithmetic_numeric(v: &Value) -> Value {
    if let Value::Text(b) | Value::Blob(b) = v {
        let r = parse_real(b.as_bytes());
        let (i, rc) = parse_integer(b.as_bytes());
        if (r.kind == 0 && rc <= 1) || (r.kind == 1 && rc == 0) {
            Value::Integer(i)
        } else {
            Value::real(r.value)
        }
    } else {
        v.clone()
    }
}

/// `sqlite3_value_numeric_type`: complete TEXT conversion without narrowing REAL.
/// Aggregates and sign() use this, rather than arithmetic or CAST conversion.
pub fn numeric_type(v: &Value) -> Value {
    if let Value::Text(b) = v {
        let r = parse_real(b.as_bytes());
        if r.kind <= 0 {
            return v.clone();
        }
        let (i, rc) = parse_integer(b.as_bytes());
        if r.kind == 1 && rc == 0 {
            Value::Integer(i)
        } else {
            Value::real(r.value)
        }
    } else {
        v.clone()
    }
}

fn narrow(v: Value) -> Value {
    if let Value::Real(r) = v {
        let i = r as i64;
        if i > i64::MIN && i < i64::MAX && r == i as f64 {
            return Value::Integer(i);
        }
    }
    v
}

/// Apply column affinity without forcing lossy text conversions (datatype3 §3).
/// REAL affinity returns the logical REAL value seen on reads, independent of
/// SQLite's internal integer optimization for on-disk REAL columns.
pub fn apply_affinity(v: &Value, affinity: Affinity) -> Value {
    match affinity {
        Affinity::Blob => v.clone(),
        Affinity::Text => match v {
            Value::Integer(_) | Value::Real(_) => Value::Text(text_bytes(v)),
            _ => v.clone(),
        },
        Affinity::Numeric | Affinity::Integer | Affinity::Real => {
            let v = narrow(numeric_type(v));
            if affinity == Affinity::Real
                && let Value::Integer(i) = v
            {
                return Value::Real(i as f64);
            }
            v
        }
    }
}

/// Forced conversion for CAST. Determine its class with `Affinity::from_declared_type`.
/// NUMERIC's 51-bit float-to-int rule is `sqlite3RealSameAsInt` (sqlite3.c:83039).
pub fn cast(v: &Value, affinity: Affinity) -> Value {
    if matches!(v, Value::Null) {
        return Value::Null;
    }
    match affinity {
        Affinity::Blob => Value::Blob(text_bytes(v)),
        Affinity::Text => Value::Text(text_bytes(v)),
        Affinity::Integer => Value::Integer(to_integer(v)),
        Affinity::Real => Value::real(to_real(v)),
        Affinity::Numeric => {
            if let Value::Text(b) | Value::Blob(b) = v {
                let r = parse_real(b.as_bytes());
                let (i, rc) = parse_integer(b.as_bytes());
                if (r.kind == 0 || r.kind == 1) && rc <= 1 {
                    return Value::Integer(i);
                }
                let i = r.value as i64;
                if r.value == 0.0
                    || (r.value == i as f64 && (-2251799813685248..2251799813685248).contains(&i))
                {
                    Value::Integer(i)
                } else {
                    Value::real(r.value)
                }
            } else {
                v.clone()
            }
        }
    }
}

/// UTF-8 representation used by string functions. NULL yields empty bytes;
/// callers implement their own SQL NULL propagation. TEXT/BLOB bytes survive unchanged.
pub fn text_bytes(v: &Value) -> Bytes {
    match v {
        Value::Null => Bytes::default(),
        Value::Text(b) | Value::Blob(b) => b.clone(),
        Value::Integer(i) => Bytes::from(i.to_string().as_str()),
        Value::Real(r) => Bytes::from(real_to_text(*r).as_str()),
    }
}

fn decode(r: f64, round: i32, max_round: usize) -> (Vec<u8>, i32) {
    if r == 0.0 {
        return (vec![b'0'], 1);
    }
    let mut ext = Extended::float(r.abs());
    let mut exp = 0;
    if ext >= Extended::power10(19) {
        for (threshold, step) in [(119, 100), (29, 10), (19, 1)] {
            while ext >= Extended::power10(threshold) {
                ext.multiply(Extended::power10(-step));
                exp += step;
            }
        }
    } else {
        for (threshold, step) in [(-97, 100), (7, 10), (17, 1)] {
            while ext < Extended::power10(threshold) {
                ext.multiply(Extended::power10(step));
                exp -= step;
            }
        }
    }
    let mut digits = ext.floor().to_string().into_bytes();
    let mut dp = digits.len() as i32 + exp;
    let mut n = round;
    if n < 0 {
        n = dp - n;
        if n == 0 && digits.first().is_some_and(|&d| d >= b'5') {
            n = 1;
            digits.insert(0, b'0');
            dp += 1;
        }
    }
    if n > 0 && ((n as usize) < digits.len() || digits.len() > max_round) {
        let n = (n as usize).min(max_round);
        let up = digits.get(n).is_some_and(|&d| d >= b'5');
        digits.truncate(n);
        if up {
            let mut carry = true;
            for d in digits.iter_mut().rev() {
                if *d < b'9' {
                    *d += 1;
                    carry = false;
                    break;
                }
                *d = b'0';
            }
            if carry {
                digits.insert(0, b'1');
                dp += 1;
            }
        }
    }
    while digits.last() == Some(&b'0') {
        digits.pop();
    }
    (digits, dp)
}

pub(crate) fn format_float(r: f64, mode: u8, precision: usize, alternate2: bool) -> String {
    format_float_flags(r, mode, precision, alternate2, false, false)
}

pub(crate) fn format_float_flags(
    r: f64,
    mode: u8,
    precision: usize,
    alternate2: bool,
    alternate: bool,
    zero: bool,
) -> String {
    if r.is_nan() {
        return "NaN".into();
    }
    if r.is_infinite() && !zero {
        return if r < 0.0 { "-Inf" } else { "Inf" }.into();
    }
    let round = match mode {
        b'f' => -(precision as i32),
        b'e' => precision as i32 + 1,
        _ => precision as i32,
    };
    let (digits, dp) = if r.is_infinite() {
        (vec![b'9'], 1000)
    } else {
        decode(r, round, if alternate2 { 26 } else { 16 })
    };
    let significant = precision.max(1);
    let exponent = mode == b'e' || (mode == b'g' && (dp - 1 < -4 || dp > significant as i32));
    let fractional = if mode == b'g' {
        (significant as i32 - if exponent { 1 } else { dp }).max(0) as usize
    } else {
        precision
    };
    let mut out = String::new();
    if r < 0.0 {
        out.push('-');
    }
    let mut j = 0;
    let before = if exponent { 1 } else { dp };
    if before <= 0 {
        out.push('0');
    } else {
        for _ in 0..before {
            out.push(char::from(*digits.get(j).unwrap_or(&b'0')));
            j += 1;
        }
    }
    if fractional > 0 || alternate2 || alternate {
        out.push('.');
    }
    for k in 0..fractional {
        if !exponent && (k as i32) < -dp {
            out.push('0');
        } else {
            out.push(char::from(*digits.get(j).unwrap_or(&b'0')));
            j += 1;
        }
    }
    if (if mode == b'g' { !alternate } else { alternate2 }) && out.contains('.') {
        while out.ends_with('0') {
            out.pop();
        }
        if out.ends_with('.') {
            if alternate2 {
                out.push('0');
            } else {
                out.pop();
            }
        }
    }
    if exponent {
        out.push_str(&format!(
            "e{}{:#02}",
            if dp - 1 < 0 { '-' } else { '+' },
            (dp - 1).unsigned_abs()
        ));
    }
    out
}

/// SQLite's `%!.15g` rendering used by CAST(... AS TEXT) and the shell
/// (`sqlite3VdbeMemStringify`, sqlite3.c:82749; formatter:31316).
pub fn real_to_text(r: f64) -> String {
    format_float(r, b'g', 15, true)
}

/// REAL SQL literal used by quote(): retry with `%!.20e` if 15 digits do not
/// round-trip (sqlite3.c:128946). NaN is a SQL NULL producer.
pub fn quote_real(r: f64) -> String {
    if r.is_nan() {
        return "NULL".into();
    }
    let text = real_to_text(r);
    if parse_real(text.as_bytes()).value == r {
        text
    } else {
        format_float(r, b'e', 20, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefix_status() {
        assert_eq!(parse_integer(b"-9223372036854775808"), (i64::MIN, 0));
        assert_eq!(parse_integer(b"9223372036854775808"), (i64::MAX, 3));
        assert_eq!(parse_real(b"12.3abc").kind, -1);
        assert_eq!(parse_real(b"12abc").kind, 0);
        assert_eq!(parse_real(b" 1e3 ").value, 1000.0);
        assert_eq!(real_to_text(1e-5), "1.0e-05");
    }
}
