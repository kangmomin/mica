//! SQLite 3 record encoding (fileformat2 §2.1), including raw byte strings.

use mica_types::{Bytes, Error, Result, ResultCode, Value};

fn corrupt() -> Error {
    Error::new(ResultCode::Corrupt, "malformed SQLite record")
}

/// Appends SQLite's big-endian, one-to-nine-byte unsigned varint.
pub fn put_varint(mut v: u64, out: &mut Vec<u8>) {
    // sqlite3.c:35724–35764: the ninth byte contributes eight bits, not seven.
    let mut bytes = [0u8; 9];
    if v > 0x00ff_ffff_ffff_ffff {
        bytes[8] = v as u8;
        v >>= 8;
        for b in bytes[..8].iter_mut().rev() {
            *b = (v as u8 & 0x7f) | 0x80;
            v >>= 7;
        }
        out.extend_from_slice(&bytes);
    } else {
        let mut start = 8;
        bytes[start] = v as u8 & 0x7f;
        v >>= 7;
        while v != 0 {
            start -= 1;
            bytes[start] = (v as u8 & 0x7f) | 0x80;
            v >>= 7;
        }
        out.extend_from_slice(&bytes[start..]);
    }
}

/// Reads one varint, returning its value and width, or `None` if truncated.
pub fn get_varint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut v = 0u64;
    for i in 0..9 {
        let b = *buf.get(i)?;
        if i == 8 {
            return Some(((v << 8) | u64::from(b), 9));
        }
        v = (v << 7) | u64::from(b & 0x7f);
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

fn serial(value: &Value, format: u32) -> (u64, usize) {
    // sqlite3.c:88178–88244: smallest signed width, with 0/1 constants only
    // for schema format 4. REALs retain IEEE-754 bits (except NaN -> NULL).
    match value {
        Value::Null => (0, 0),
        Value::Real(n) if n.is_nan() => (0, 0),
        Value::Integer(n) => {
            if format >= 4 && (*n == 0 || *n == 1) {
                return (8 + *n as u64, 0);
            }
            for (code, len) in [(1, 1), (2, 2), (3, 3), (4, 4), (5, 6)] {
                let bits = len * 8 - 1;
                if *n >= -(1i64 << bits) && *n < (1i64 << bits) {
                    return (code, len);
                }
            }
            (6, 8)
        }
        Value::Real(_) => (7, 8),
        Value::Text(b) => (13 + 2 * b.len() as u64, b.len()),
        Value::Blob(b) => (12 + 2 * b.len() as u64, b.len()),
    }
}

/// Replaces `out` with one record. Formats 1–3 do not use serial types 8/9.
/// NaN is stored as NULL; TEXT bytes are preserved without UTF-8 validation.
pub fn encode(values: &[Value], schema_format: u32, out: &mut Vec<u8>) {
    let mut types = Vec::new();
    for value in values {
        put_varint(serial(value, schema_format).0, &mut types);
    }
    let mut header_len = types.len() + 1;
    loop {
        out.clear();
        put_varint(header_len as u64, out);
        let next = types.len() + out.len();
        if next == header_len {
            break;
        }
        header_len = next;
    }
    out.extend_from_slice(&types);
    for value in values {
        let (_, len) = serial(value, schema_format);
        match value {
            Value::Integer(n) => out.extend_from_slice(&n.to_be_bytes()[8 - len..]),
            Value::Real(n) if len != 0 => out.extend_from_slice(&n.to_bits().to_be_bytes()),
            Value::Text(b) | Value::Blob(b) => out.extend_from_slice(b.as_bytes()),
            _ => {}
        }
    }
}

/// Decodes a complete record. Invalid serial types, lengths, or trailing bytes
/// return `Corrupt`; missing table columns are left for the caller to supply.
pub fn decode(payload: &[u8]) -> Result<Vec<Value>> {
    let (header, mut pos) = get_varint(payload).ok_or_else(corrupt)?;
    let header = usize::try_from(header).map_err(|_| corrupt())?;
    if header < pos || header > payload.len() {
        return Err(corrupt());
    }
    let mut body = header;
    let mut values = Vec::new();
    while pos < header {
        let (code, width) = get_varint(&payload[pos..header]).ok_or_else(corrupt)?;
        pos += width;
        let len = match code {
            0 | 8 | 9 => 0,
            1..=4 => code,
            5 => 6,
            6 | 7 => 8,
            10 | 11 => return Err(corrupt()),
            _ => (code - 12) / 2,
        };
        let len = usize::try_from(len).map_err(|_| corrupt())?;
        let end = body.checked_add(len).ok_or_else(corrupt)?;
        let data = payload.get(body..end).ok_or_else(corrupt)?;
        let value = match code {
            0 => Value::Null,
            1..=6 => {
                let mut bytes = [if data[0] & 0x80 == 0 { 0 } else { 255 }; 8];
                bytes[8 - len..].copy_from_slice(data);
                Value::Integer(i64::from_be_bytes(bytes))
            }
            7 => {
                let bytes: [u8; 8] = data.try_into().map_err(|_| corrupt())?;
                Value::real(f64::from_bits(u64::from_be_bytes(bytes)))
            }
            8 | 9 => Value::Integer((code - 8) as i64),
            _ if code & 1 == 0 => Value::Blob(Bytes::copy_from(data)),
            _ => Value::Text(Bytes::copy_from(data)),
        };
        values.push(value);
        body = end;
    }
    if body != payload.len() {
        return Err(corrupt());
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mica_types::{Bytes, ResultCode, Value};

    #[test]
    fn sqlite_varints() {
        for (n, want) in [
            (0, vec![0]),
            (127, vec![127]),
            (128, vec![0x81, 0]),
            (16383, vec![0xff, 0x7f]),
            (16384, vec![0x81, 0x80, 0]),
            (u64::MAX, vec![255; 9]),
        ] {
            let mut out = Vec::new();
            put_varint(n, &mut out);
            assert_eq!(out, want);
            assert_eq!(get_varint(&out), Some((n, out.len())));
            for end in 0..out.len() {
                assert_eq!(get_varint(&out[..end]), None);
            }
        }
        for bits in 0..64 {
            for n in [(1u64 << bits) - 1, 1u64 << bits, (1u64 << bits) + 1] {
                let mut out = Vec::new();
                put_varint(n, &mut out);
                assert_eq!(get_varint(&out), Some((n, out.len())));
            }
        }
    }

    #[test]
    fn records_roundtrip_all_serial_types_and_large_header() {
        let mut values = vec![
            Value::Null,
            Value::real(-0.0),
            Value::real(f64::INFINITY),
            Value::Text(Bytes::copy_from(b"\xff\0x")),
            Value::blob(b"\0\xff"),
            Value::text(""),
            Value::blob(b""),
        ];
        for bits in [7, 15, 23, 31, 47, 63] {
            let n = 1i64.checked_shl(bits).unwrap();
            values.extend([
                Value::Integer(n),
                Value::Integer(n.wrapping_sub(1)),
                Value::Integer(n.wrapping_neg()),
                Value::Integer(n.wrapping_neg().wrapping_sub(1)),
            ]);
        }
        values.extend([Value::Integer(0), Value::Integer(1)]);
        values.extend((0..200).map(|_| Value::Null));
        for format in [1, 2, 3, 4] {
            let mut out = vec![99];
            encode(&values, format, &mut out);
            assert_eq!(decode(&out).unwrap(), values);
            let mut small = Vec::new();
            encode(&[Value::Integer(0), Value::Integer(1)], format, &mut small);
            assert_eq!(
                small,
                if format < 4 {
                    vec![3, 1, 1, 0, 1]
                } else {
                    vec![3, 8, 9]
                }
            );
        }
    }

    #[test]
    fn malformed_records_are_corrupt() {
        for bad in [
            &[][..],
            &[0],
            &[2],
            &[2, 10],
            &[2, 11],
            &[3, 1],
            &[2, 6, 0],
            &[2, 0, 1],
            &[0xff; 12],
            &[2, 0x80],
        ] {
            assert_eq!(
                decode(bad).unwrap_err().code,
                ResultCode::Corrupt,
                "{bad:?}"
            );
        }
        let mut bytes = Vec::new();
        encode(&[Value::Real(f64::NAN)], 4, &mut bytes);
        assert_eq!(decode(&bytes).unwrap(), vec![Value::Null]);
        for len in 0..100 {
            for byte in 0..=255 {
                let _ = decode(&vec![byte; len]);
            }
        }
    }
}
