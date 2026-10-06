//! Frozen SQLite scalar-function registry. Binding uses arity-aware `lookup`;
//! the executor must honor `evaluation` before evaluating argument expressions.
//! Function definitions follow func.c in sqlite3.c:127895–129430; the frozen
//! arities and flags come from sqlite3.c:130411–130575.
use crate::{
    Bytes, Collation, Error, Result, ResultCode, Value, cmp::raw_cmp, convert::*, ops, pattern,
    utf8,
};
use std::cmp::Ordering;

/// How the executor evaluates argument expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evaluation {
    /// Evaluate all arguments before calling the scalar implementation.
    Eager,
    /// Evaluate until the first non-NULL argument (coalesce/ifnull).
    Coalesce,
    /// Evaluate the condition and only the selected branch.
    Iif,
    /// Feed rows into `aggregate::Aggregate`, including executor-managed DISTINCT.
    Aggregate,
}

/// Metadata for one resolved overload.
#[derive(Clone, Copy, Debug)]
pub struct FunctionInfo {
    /// Lowercase name of the resolved overload.
    pub name: &'static str,
    /// Inclusive minimum accepted argument count.
    pub min_args: usize,
    /// Inclusive maximum accepted argument count.
    pub max_args: usize,
    /// Whether equal arguments and collation produce the same result.
    pub deterministic: bool,
    /// Stable within a statement (SQLite SQLITE_FUNC_SLOCHNG).
    pub slow_change: bool,
    /// Argument evaluation policy the executor must apply before calling.
    pub evaluation: Evaluation,
}

/// Connection values supplied by the engine; defaults describe a new connection.
pub trait FunctionContext {
    /// Statement-cached Julian milliseconds; unavailable clocks return an error.
    fn current_time(&self) -> Result<i64> {
        Err(error("current time unavailable"))
    }
    /// Host local civil time, including a possible leap second.
    fn local_time(&self, _unix_seconds: i64) -> Result<crate::datetime::LocalTime> {
        Err(error("local time unavailable"))
    }
    /// Runtime purity restriction for date.c's sqlite3NotPureFunc calls.
    fn date_time_context(&self) -> crate::datetime::DateTimeContext {
        crate::datetime::DateTimeContext::Normal
    }
    /// Rows changed by the connection's most recently completed statement.
    fn changes(&self) -> i64 {
        0
    }
    /// Rows changed over the lifetime of the connection.
    fn total_changes(&self) -> i64 {
        0
    }
    /// Rowid of the connection's most recent successful rowid-table insertion.
    fn last_insert_rowid(&self) -> i64 {
        0
    }
    /// Collation resolved from function arguments by the binder.
    fn collation(&self) -> Collation {
        Collation::Binary
    }
    /// SQLite's SQLITE_LIMIT_LENGTH, in bytes.
    fn max_length(&self) -> usize {
        1_000_000_000
    }
}

impl FunctionContext for () {}

pub(crate) fn error(message: impl Into<String>) -> Error {
    Error::new(ResultCode::Error, message)
}
pub(crate) fn arity_error(name: &str) -> Error {
    error(format!("wrong number of arguments to function {name}()"))
}
pub(crate) fn too_big() -> Error {
    Error::new(ResultCode::TooBig, "string or blob too big")
}

/// Find an overload, validating SQLite 3.45.1 arities. Names are ASCII-insensitive.
/// Registry reference: sqlite3.c:130411–130575.
pub fn lookup(name: &str, argc: usize) -> Result<FunctionInfo> {
    use Evaluation::*;
    if argc > 127 {
        return Err(error(format!("too many arguments on function {name}")));
    }
    let (canonical, min, max, evaluation) = match name.to_ascii_lowercase().as_str() {
        "abs" => ("abs", 1, 1, Eager),
        "char" => ("char", 0, 127, Eager),
        "printf" => ("printf", 0, 127, Eager),
        "format" => ("format", 0, 127, Eager),
        "coalesce" => ("coalesce", 2, 127, Coalesce),
        "ifnull" => ("ifnull", 2, 2, Coalesce),
        "iif" => ("iif", 3, 3, Iif),
        "glob" => ("glob", 2, 2, Eager),
        "hex" => ("hex", 1, 1, Eager),
        "instr" => ("instr", 2, 2, Eager),
        "length" => ("length", 1, 1, Eager),
        "like" => ("like", 2, 3, Eager),
        "lower" => ("lower", 1, 1, Eager),
        "ltrim" => ("ltrim", 1, 2, Eager),
        "rtrim" => ("rtrim", 1, 2, Eager),
        "trim" => ("trim", 1, 2, Eager),
        "max" => (
            "max",
            if argc == 1 { 1 } else { 2 },
            127,
            if argc == 1 { Aggregate } else { Eager },
        ),
        "min" => (
            "min",
            if argc == 1 { 1 } else { 2 },
            127,
            if argc == 1 { Aggregate } else { Eager },
        ),
        "nullif" => ("nullif", 2, 2, Eager),
        "quote" => ("quote", 1, 1, Eager),
        "replace" => ("replace", 3, 3, Eager),
        "round" => ("round", 1, 2, Eager),
        "sign" => ("sign", 1, 1, Eager),
        "substr" => ("substr", 2, 3, Eager),
        "substring" => ("substring", 2, 3, Eager),
        "typeof" => ("typeof", 1, 1, Eager),
        "unicode" => ("unicode", 1, 1, Eager),
        "upper" => ("upper", 1, 1, Eager),
        "zeroblob" => ("zeroblob", 1, 1, Eager),
        "changes" => ("changes", 0, 0, Eager),
        "total_changes" => ("total_changes", 0, 0, Eager),
        "last_insert_rowid" => ("last_insert_rowid", 0, 0, Eager),
        // sqlite3.c:25710–25719: PURE_DATE and DFUNCTION registrations.
        "julianday" => ("julianday", 0, 127, Eager),
        "unixepoch" => ("unixepoch", 0, 127, Eager),
        "date" => ("date", 0, 127, Eager),
        "time" => ("time", 0, 127, Eager),
        "datetime" => ("datetime", 0, 127, Eager),
        "strftime" => ("strftime", 0, 127, Eager),
        "timediff" => ("timediff", 2, 2, Eager),
        "current_date" => ("current_date", 0, 0, Eager),
        "current_time" => ("current_time", 0, 0, Eager),
        "current_timestamp" => ("current_timestamp", 0, 0, Eager),
        "avg" => ("avg", 1, 1, Aggregate),
        "count" => ("count", 0, 1, Aggregate),
        "group_concat" => ("group_concat", 1, 2, Aggregate),
        "sum" => ("sum", 1, 1, Aggregate),
        "total" => ("total", 1, 1, Aggregate),
        _ => return Err(error(format!("no such function: {name}"))),
    };
    if argc < min || argc > max {
        return Err(arity_error(name));
    }
    Ok(FunctionInfo {
        name: canonical,
        min_args: min,
        max_args: max,
        deterministic: !matches!(
            canonical,
            "changes"
                | "total_changes"
                | "last_insert_rowid"
                | "current_date"
                | "current_time"
                | "current_timestamp"
        ),
        slow_change: crate::datetime::is_date_function(canonical),
        evaluation,
    })
}

/// Call a scalar with default connection state and BINARY collation. Arguments
/// are already evaluated; lazy SQL expressions must use the registry's policy.
pub fn call(name: &str, args: &[Value]) -> Result<Value> {
    call_with_context(name, args, &())
}

/// Call a scalar using the engine's connection counters, collation and length limit.
pub fn call_with_context(
    name: &str,
    args: &[Value],
    context: &dyn FunctionContext,
) -> Result<Value> {
    let info = lookup(name, args.len())?;
    if info.evaluation == Evaluation::Aggregate {
        return Err(error(format!("misuse of aggregate function {name}()")));
    }
    let null = Value::Null;
    let a = args.first().unwrap_or(&null);
    let b = args.get(1).unwrap_or(&null);
    let result = match info.name {
        name if info.slow_change => crate::datetime::call(name, args, context)?,
        "printf" | "format" => crate::format::call(args, context.max_length())?,
        "changes" => Value::Integer(context.changes()),
        "total_changes" => Value::Integer(context.total_changes()),
        "last_insert_rowid" => Value::Integer(context.last_insert_rowid()),
        "coalesce" | "ifnull" => args
            .iter()
            .find(|v| !matches!(v, Value::Null))
            .cloned()
            .unwrap_or(Value::Null),
        "iif" => args
            .get(if ops::truth(a) == Some(true) { 1 } else { 2 })
            .cloned()
            .unwrap_or(Value::Null),
        "typeof" => Value::text(type_name(a)),
        "quote" => Value::Text(quote(a)),
        "hex" => Value::text(&hex(text_bytes(a).as_bytes())),
        "char" => {
            let mut out = Vec::new();
            for v in args {
                let i = to_integer(v);
                utf8::encode(
                    if !(0..=0x10ffff).contains(&i) {
                        0xfffd
                    } else {
                        i as u32
                    },
                    &mut out,
                );
            }
            Value::Text(out.into())
        }
        "zeroblob" => {
            let n = usize::try_from(to_integer(a).max(0)).map_err(|_| too_big())?;
            if n > context.max_length() {
                return Err(too_big());
            }
            let mut out = Vec::new();
            out.try_reserve_exact(n)
                .map_err(|_| Error::new(ResultCode::NoMem, "out of memory"))?;
            out.resize(n, 0);
            Value::Blob(out.into())
        }
        "replace" => replace(args, context.max_length())?,
        "like" | "glob" => {
            let p = text_bytes(a);
            let t = text_bytes(b);
            if p.len() > 50000 {
                return Err(error("LIKE or GLOB pattern too complex"));
            }
            let esc = args.get(2).map(text_bytes);
            if args.get(2).is_some_and(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // Escape validation precedes NULL checking of the other two operands.
            let matched = if info.name == "like" {
                pattern::like(
                    p.as_bytes(),
                    t.as_bytes(),
                    esc.as_ref().map(Bytes::as_bytes),
                )?
            } else {
                pattern::glob(p.as_bytes(), t.as_bytes())
            };
            if matches!(a, Value::Null) || matches!(b, Value::Null) {
                Value::Null
            } else {
                Value::Integer(i64::from(matched))
            }
        }
        "nullif" => {
            if raw_cmp(a.as_ref(), b.as_ref(), context.collation()) == Ordering::Equal {
                Value::Null
            } else {
                a.clone()
            }
        }
        "min" | "max" => {
            // minmaxFunc's asymmetric tie handling: sqlite3.c:127895–127919.
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let mut best = a;
            for v in args.iter().skip(1) {
                let cmp = raw_cmp(best.as_ref(), v.as_ref(), context.collation());
                if (info.name == "min" && cmp != Ordering::Less)
                    || (info.name == "max" && cmp == Ordering::Less)
                {
                    best = v;
                }
            }
            best.clone()
        }
        _ if args.iter().any(|v| matches!(v, Value::Null)) => Value::Null,
        "abs" => match a {
            Value::Integer(i) => {
                Value::Integer(i.checked_abs().ok_or_else(|| error("integer overflow"))?)
            }
            _ => {
                let r = to_real(a);
                Value::real(if r < 0.0 { -r } else { r })
            }
        },
        "length" => {
            let bytes = text_bytes(a);
            Value::Integer(if matches!(a, Value::Text(_)) {
                (utf8::boundaries(bytes.as_bytes(), true).len() - 1) as i64
            } else {
                bytes.len() as i64
            })
        }
        "unicode" => {
            let bytes = text_bytes(a);
            let c = utf8::read(bytes.as_bytes(), &mut 0);
            if c == 0 {
                Value::Null
            } else {
                Value::Integer(i64::from(c))
            }
        }
        "lower" | "upper" => {
            let bytes = text_bytes(a);
            let out = bytes
                .as_bytes()
                .iter()
                .map(|c| {
                    if info.name == "lower" {
                        c.to_ascii_lowercase()
                    } else {
                        c.to_ascii_uppercase()
                    }
                })
                .collect::<Vec<_>>();
            Value::Text(out.into())
        }
        "instr" => instr(a, b),
        "substr" | "substring" => substr(args),
        "trim" | "ltrim" | "rtrim" => trim(info.name, args),
        "sign" => {
            // signFunc uses sqlite3_value_numeric_type; BLOB remains nonnumeric.
            let n = match a {
                Value::Blob(_) => return Ok(Value::Null),
                Value::Text(bytes) => {
                    let r = parse_real(bytes.as_bytes());
                    if r.kind <= 0 {
                        return Ok(Value::Null);
                    }
                    r.value
                }
                _ => to_real(a),
            };
            Value::Integer(if n < 0.0 { -1 } else { i64::from(n > 0.0) })
        }
        "round" => {
            // roundFunc narrows precision to int and rounds through SQLite's
            // formatter and AtoF, rather than a binary pow10: sqlite3.c:128288.
            let n = args
                .get(1)
                .map_or(0, |v| (to_integer(v) as i32).clamp(0, 30)) as usize;
            let r = to_real(a);
            Value::real(
                if !(-4503599627370496.0..=4503599627370496.0).contains(&r) {
                    r
                } else if n == 0 {
                    (r + if r < 0.0 { -0.5 } else { 0.5 }) as i64 as f64
                } else {
                    parse_real(format_float(r, b'f', n, true).as_bytes()).value
                },
            )
        }
        _ => return Err(error(format!("no such function: {name}"))),
    };
    if matches!(&result,Value::Text(b)|Value::Blob(b) if b.len()>context.max_length()) {
        return Err(too_big());
    }
    Ok(result)
}

/// SQLite typeof() label.
pub fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Integer(_) => "integer",
        Value::Real(_) => "real",
        Value::Text(_) => "text",
        Value::Blob(_) => "blob",
    }
}

/// Byte-preserving SQL quote() result; text is truncated at the first NUL.
/// Reference: quoteFunc and its shared helper, sqlite3.c:128945–129023.
pub fn quote(value: &Value) -> Bytes {
    match value {
        Value::Null => Bytes::from("NULL"),
        Value::Integer(i) => Bytes::from(i.to_string().as_str()),
        Value::Real(r) => Bytes::from(quote_real(*r).as_str()),
        Value::Blob(b) => Bytes::from(format!("X'{}'", hex(b.as_bytes())).as_str()),
        Value::Text(b) => {
            let mut out = vec![b'\''];
            for &c in b.as_bytes().iter().take_while(|&&c| c != 0) {
                out.push(c);
                if c == b'\'' {
                    out.push(c);
                }
            }
            out.push(b'\'');
            out.into()
        }
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::new();
    for &c in bytes {
        out.push(char::from(HEX[(c >> 4) as usize]));
        out.push(char::from(HEX[(c & 15) as usize]));
    }
    out
}

fn instr(a: &Value, b: &Value) -> Value {
    // instrFunc selects byte offsets only for two BLOBs: sqlite3.c:128089.
    let h = text_bytes(a);
    let n = text_bytes(b);
    let (h, n) = (h.as_bytes(), n.as_bytes());
    if n.is_empty() {
        return Value::Integer(1);
    }
    let text = !(matches!(a, Value::Blob(_)) && matches!(b, Value::Blob(_)));
    let mut pos = 0;
    let mut count = 1;
    while pos <= h.len() {
        if h.get(pos..).is_some_and(|s| s.starts_with(n)) {
            return Value::Integer(count);
        }
        pos += 1;
        if text {
            while h.get(pos).is_some_and(|c| c & 0xc0 == 0x80) {
                pos += 1;
            }
        }
        count += 1;
    }
    Value::Integer(0)
}

fn substr(args: &[Value]) -> Value {
    // Signed, one-based character/byte slicing: sqlite3.c:128193–128277.
    let a = &args[0];
    let bytes = text_bytes(a);
    let bytes = bytes.as_bytes();
    let blob = matches!(a, Value::Blob(_));
    // sqlite3_value_blob returns a null pointer for a zero-length BLOB;
    // substrFunc returns SQL NULL on that path (sqlite3.c:128214).
    if blob && bytes.is_empty() {
        return Value::Null;
    }
    let positions = if blob {
        (0..=bytes.len()).collect::<Vec<_>>()
    } else {
        utf8::boundaries(bytes, true)
    };
    let len = (positions.len() - 1) as i64;
    // sqlite3_value_int deliberately narrows to 32 bits, even on a 64-bit host.
    let mut start = i64::from(to_integer(&args[1]) as i32);
    let mut count = args
        .get(2)
        .map_or(1_000_000_000, |v| i64::from(to_integer(v) as i32));
    let backwards = count < 0;
    if backwards {
        count = -count;
    }
    if start < 0 {
        start += len;
        if start < 0 {
            count = (count + start).max(0);
            start = 0;
        }
    } else if start > 0 {
        start -= 1;
    } else if count > 0 {
        count -= 1;
    }
    if backwards {
        start -= count;
        if start < 0 {
            count += start;
            start = 0;
        }
    }
    let begin = start.min(len).max(0) as usize;
    let end = (start + count).min(len).max(begin as i64) as usize;
    let part = bytes
        .get(positions[begin]..positions[end])
        .unwrap_or_default();
    if blob {
        Value::blob(part)
    } else {
        Value::Text(Bytes::from(part))
    }
}

fn trim(name: &str, args: &[Value]) -> Value {
    // trimFunc compares encoded character units verbatim: sqlite3.c:129319.
    let bytes = text_bytes(&args[0]);
    let chars = args.get(1).map_or_else(|| Bytes::from(" "), text_bytes);
    let positions = utf8::boundaries(chars.as_bytes(), true);
    let mut part = bytes.as_bytes();
    let units = positions
        .windows(2)
        .map(|w| &chars.as_bytes()[w[0]..w[1]])
        .collect::<Vec<_>>();
    if name != "rtrim" {
        while let Some(unit) = units.iter().find(|u| part.starts_with(u)) {
            part = &part[unit.len()..];
        }
    }
    if name != "ltrim" {
        while let Some(unit) = units.iter().find(|u| part.ends_with(u)) {
            part = &part[..part.len() - unit.len()];
        }
    }
    Value::Text(Bytes::from(part))
}

fn replace(args: &[Value], limit: usize) -> Result<Value> {
    // replaceFunc checks an empty pattern before the replacement's NULL value
    // and preserves the source value on that path: sqlite3.c:129226–129308.
    if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
        return Ok(Value::Null);
    }
    let src = text_bytes(&args[0]);
    let pat = text_bytes(&args[1]);
    if pat.as_bytes().first().is_none_or(|&b| b == 0) {
        return Ok(if matches!(args[0], Value::Blob(_)) {
            Value::Text(src)
        } else {
            args[0].clone()
        });
    }
    if matches!(args[2], Value::Null) {
        return Ok(Value::Null);
    }
    let repl = text_bytes(&args[2]);
    let mut out = Vec::new();
    let mut p = 0;
    while let Some(&b) = src.as_bytes().get(p) {
        if src
            .as_bytes()
            .get(p..)
            .is_some_and(|s| s.starts_with(pat.as_bytes()))
        {
            if out.len().saturating_add(repl.len()) > limit {
                return Err(too_big());
            }
            out.extend_from_slice(repl.as_bytes());
            p += pat.len();
        } else {
            out.push(b);
            p += 1;
        }
    }
    Ok(Value::Text(out.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_and_context() {
        assert_eq!(lookup("min", 1).unwrap().evaluation, Evaluation::Aggregate);
        assert_eq!(lookup("min", 2).unwrap().evaluation, Evaluation::Eager);
        assert!(!lookup("changes", 0).unwrap().deterministic);
        assert_eq!(lookup("iif", 3).unwrap().evaluation, Evaluation::Iif);
        struct C;
        impl FunctionContext for C {
            fn changes(&self) -> i64 {
                7
            }
        }
        assert_eq!(
            call_with_context("changes", &[], &C).unwrap(),
            Value::Integer(7)
        );
    }
    #[test]
    fn nul_and_empty_pattern() {
        assert_eq!(
            call("length", &[Value::text("a\0b")]).unwrap(),
            Value::Integer(1)
        );
        assert_eq!(
            call(
                "replace",
                &[Value::Integer(1), Value::text(""), Value::Null]
            )
            .unwrap(),
            Value::Integer(1)
        );
        assert_eq!(
            call("round", &[Value::Real(1.15), Value::Integer(1)]).unwrap(),
            Value::Real(1.1)
        );
    }
}
