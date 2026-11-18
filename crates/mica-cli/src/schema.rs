//! Schema views using only public engine queries (shell.c:26733-26874,27492-27597).
use crate::{
    db::{Db, Failure},
    input::complete,
    meta::option,
    state::{ShellState, diagnostic},
    text,
};
use mica_types::Value;
use std::io::{self, Write};

pub(crate) struct Object {
    pub(crate) schema: &'static str,
    pub(crate) kind: Vec<u8>,
    pub(crate) name: Vec<u8>,
    pub(crate) table: Vec<u8>,
    pub(crate) sql: Option<Vec<u8>>,
}
fn bytes(v: Option<&Value>) -> Vec<u8> {
    v.map_or_else(Vec::new, |v| text::plain(v.as_ref(), b""))
}
pub(crate) fn objects(db: &Db) -> Result<Vec<Object>, Failure> {
    let mut out = Vec::new();
    for schema in ["main", "temp"] {
        for row in db.query(
            &format!("SELECT type,name,tbl_name,sql FROM {schema}.sqlite_schema ORDER BY rowid"),
            &[],
        )? {
            out.push(Object {
                schema,
                kind: bytes(row.first()),
                name: bytes(row.get(1)),
                table: bytes(row.get(2)),
                sql: row
                    .get(3)
                    .filter(|v| !matches!(v, Value::Null))
                    .map(|v| text::plain(v.as_ref(), b"")),
            });
        }
    }
    Ok(out)
}
/// B5: guarded SQL scalars (not the unguarded GLOB operator), with byte bindings.
pub(crate) fn predicate(
    db: &Db,
    pattern: &[u8],
    value: &[u8],
    glob: bool,
    escape: bool,
) -> Result<bool, Failure> {
    let mut bindings = vec![
        Value::Text(pattern.to_vec().into()),
        Value::Text(value.to_vec().into()),
    ];
    let sql = if glob {
        "SELECT glob(?1,?2)"
    } else if escape {
        bindings.push(Value::text("\\"));
        "SELECT like(?1,?2,?3)"
    } else {
        "SELECT like(?1,?2)"
    };
    let rows = db.query(sql, &bindings)?;
    Ok(rows
        .first()
        .and_then(|r| r.first())
        .is_some_and(|v| matches!(v,Value::Integer(i) if *i!=0)))
}
fn error(e: Failure) -> io::Result<()> {
    diagnostic(&[b"Error: ", e.error.message.as_bytes(), b"\n"])
}
/// Return (status, bypass common meta end). Only prepare failure bypasses it.
pub(crate) fn tables(
    shell: &mut ShellState,
    args: &[Vec<u8>],
    indexes: bool,
) -> io::Result<(i32, bool)> {
    if !shell.open_db(false)? {
        return Ok((1, false));
    }
    if indexes && args.len() > 2 {
        diagnostic(&[b"Usage: .indexes ?LIKE-PATTERN?\n"])?;
        return Ok((1, false));
    }
    let Some(db) = &shell.db else {
        return Ok((1, false));
    };
    let rows = match objects(db) {
        Ok(r) => r,
        Err(e) => {
            let early = e.prepare;
            error(e)?;
            return Ok((1, early));
        }
    };
    let pattern = args.get(1).map(Vec::as_slice).unwrap_or(b"%");
    let mut names = Vec::new();
    let selected = (|| -> Result<(), Failure> {
        for obj in rows {
            if indexes {
                if obj.kind != b"index" {
                    continue;
                }
                if !predicate(db, pattern, &obj.table, false, false)? {
                    continue;
                }
            } else {
                if obj.kind != b"table" && obj.kind != b"view" {
                    continue;
                }
                if predicate(db, b"sqlite_%", &obj.name, false, false)? {
                    continue;
                }
                if !predicate(db, pattern, &obj.name, false, false)? {
                    continue;
                }
            }
            let mut name = if obj.schema == "main" {
                Vec::new()
            } else {
                b"temp.".to_vec()
            };
            name.extend_from_slice(&obj.name);
            names.push(name);
        }
        Ok(())
    })();
    if let Err(e) = selected {
        error(e)?;
        return Ok((1, false));
    }
    names.sort_unstable();
    if let Some(width) = names.iter().map(Vec::len).max() {
        let cols = (80 / (width.saturating_add(2))).max(1);
        let rows = names.len().div_ceil(cols);
        for i in 0..rows {
            let mut j = i;
            while j < names.len() {
                if j >= rows {
                    shell.output.write_all(b"  ")?;
                }
                shell.output.write_all(&names[j])?;
                text::spaces(&mut shell.output, width.saturating_sub(names[j].len()))?;
                j += rows;
            }
            shell.output.write_all(b"\n")?;
        }
    }
    Ok((0, false))
}
fn fake_comment(db: &Db, schema: &str, name: &[u8]) -> Option<Vec<u8>> {
    // B9/X10 and X12: no SQL re-parser or metadata recovery when PRAGMA cannot describe it.
    let name_str = std::str::from_utf8(name).ok()?;
    let query = format!(
        "PRAGMA \"{schema}\".table_info='{}'",
        name_str.replace('\'', "''")
    );
    let rows = db.query(&query, &[]).ok()?;
    if rows.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    if schema != "main" {
        out.extend_from_slice(b"temp.");
    }
    text::identifier(&mut out, name).ok()?;
    out.push(b'(');
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        text::identifier(&mut out, &bytes(row.get(1))).ok()?;
    }
    out.push(b')');
    Some(out)
}
/// shellAddSchemaName, shell.c:2103-2155: only exact CREATE prefixes are transformed.
fn add_schema(db: &Db, obj: &Object, sql: &[u8]) -> Vec<u8> {
    let mut result = sql.to_vec();
    if !sql.starts_with(b"CREATE ") {
        return result;
    }
    for prefix in [
        b"TABLE".as_slice(),
        b"INDEX",
        b"UNIQUE INDEX",
        b"VIEW",
        b"TRIGGER",
        b"VIRTUAL TABLE",
    ] {
        let end = 7 + prefix.len();
        if sql.get(7..end) != Some(prefix) || sql.get(end) != Some(&b' ') {
            continue;
        }
        if obj.schema != "main" {
            result = sql[..end + 1].to_vec();
            result.extend_from_slice(b"temp.");
            result.extend_from_slice(&sql[end + 1..]);
        }
        if prefix.starts_with(b"V")
            && let Some(comment) = fake_comment(db, obj.schema, &obj.name)
        {
            result.extend_from_slice(b"\n/* ");
            result.extend_from_slice(&comment);
            result.extend_from_slice(b" */");
        }
        break;
    }
    result
}
/// printSchemaLine, shell.c:19033-19060.
pub(crate) fn schema_line(out: &mut dyn Write, sql: &[u8], tail: &[u8]) -> io::Result<()> {
    let mut value = text::cstr(sql).to_vec();
    if tail.starts_with(b";") && (value.windows(2).any(|w| w == b"/*" || w == b"--")) {
        for suffix in [b"".as_slice(), b"*/", b"\n"] {
            let mut candidate = value.clone();
            candidate.extend_from_slice(suffix);
            candidate.push(b';');
            if complete(&candidate).0 {
                candidate.pop();
                value = candidate;
                break;
            }
        }
    }
    if text::strglob(b"CREATE TABLE ['\"]*", &value) {
        out.write_all(b"CREATE TABLE IF NOT EXISTS ")?;
        out.write_all(&value[13..])?;
    } else {
        out.write_all(&value)?;
    }
    out.write_all(tail)
}
/// MODE_Pretty, shell.c:19330-19398: whitespace normalization also affects literals.
fn pretty(out: &mut dyn Write, sql: &[u8]) -> io::Result<()> {
    if text::strlike(b"CREATE VIEW%", sql, None) || text::strlike(b"CREATE TRIG%", sql, None) {
        out.write_all(sql)?;
        return out.write_all(b";\n");
    }
    let mut z: Vec<u8> = Vec::new();
    for &c in text::trim_start(sql) {
        if text::space(&c) {
            if z.last() == Some(&b'\r')
                && let Some(last) = z.last_mut()
            {
                *last = b'\n';
            }
            if z.last().is_some_and(|c| text::space(c) || *c == b'(') {
                continue;
            }
        } else if (c == b'(' || c == b')') && z.last().is_some_and(text::space) {
            z.pop();
        }
        z.push(c);
    }
    while z.last().is_some_and(text::space) {
        z.pop();
    }
    if z.len() < 79 {
        return schema_line(out, &z, b";\n");
    }
    let mut part = Vec::new();
    let mut parens = 0_i64;
    let mut end = 0;
    let mut line = 0;
    let mut i = 0;
    while let Some(&c) = z.get(i) {
        if c == end {
            end = 0;
        } else if matches!(c, b'"' | b'\'' | b'`') {
            end = c;
        } else if c == b'[' {
            end = b']';
        } else if c == b'-' && z.get(i + 1) == Some(&b'-') {
            end = b'\n';
        } else if c == b'(' {
            parens += 1;
        } else if c == b')' {
            parens -= 1;
            if line > 0 && parens == 0 && !part.is_empty() {
                schema_line(out, &part, b"\n")?;
                part.clear();
            }
        }
        part.push(c);
        let mut tail = &z[i + 1..];
        while tail.first().is_some_and(|c| text::space(c) && *c != b'\n') {
            tail = &tail[1..];
        }
        // wsToEol, shell.c:19072-19081: an inline -- comment counts as end of line.
        let ws_to_eol = tail.is_empty() || tail.starts_with(b"\n") || tail.starts_with(b"--");
        if parens == 1 && end == 0 && (c == b'(' || c == b'\n' || (c == b',' && !ws_to_eol)) {
            if c == b'\n' {
                part.pop();
            }
            schema_line(out, &part, b"\n  ")?;
            part.clear();
            line += 1;
            while z.get(i + 1).is_some_and(text::space) {
                i += 1;
            }
        }
        i += 1;
    }
    schema_line(out, &part, b";\n")
}
pub(crate) fn schema(shell: &mut ShellState, args: &[Vec<u8>]) -> io::Result<i32> {
    if !shell.open_db(false)? {
        return Ok(1);
    }
    let mut indent = false;
    let mut debug = false;
    let mut nosys = false;
    let mut pattern = None;
    for a in args.iter().skip(1) {
        if option(a, b"indent") {
            indent = true;
        } else if option(a, b"debug") {
            debug = true;
        } else if option(a, b"nosys") {
            nosys = true;
        } else if a.starts_with(b"-") {
            diagnostic(&[b"Unknown option: \"", a, b"\"\n"])?;
            return Ok(1);
        } else if pattern.is_none() {
            pattern = Some(a.as_slice());
        } else {
            diagnostic(&[b"Usage: .schema ?--indent? ?--nosys? ?LIKE-PATTERN?\n"])?;
            return Ok(1);
        }
    }
    if debug {
        diagnostic(&[b"Error: .schema --debug is not supported by mica\n"])?;
        return Ok(1);
    }
    if let Some(p) = pattern
        && [
            b"sqlite_master".as_slice(),
            b"sqlite_schema",
            b"sqlite_temp_master",
            b"sqlite_temp_schema",
        ]
        .iter()
        .any(|name| text::strlike(p, name, Some(b'\\')))
    {
        let mut fake = b"CREATE TABLE ".to_vec();
        fake.extend_from_slice(p);
        fake.extend_from_slice(
            b" (\n  type text,\n  name text,\n  tbl_name text,\n  rootpage integer,\n  sql text\n)",
        );
        if indent {
            pretty(&mut shell.output, &fake)?;
        } else {
            schema_line(&mut shell.output, &fake, b";\n")?;
        }
    }
    let Some(db) = &shell.db else {
        return Ok(1);
    };
    let objects = match objects(db) {
        Ok(o) => o,
        Err(e) => {
            error(e)?;
            return Ok(1);
        }
    };
    let mut selected = Vec::new();
    let result = (|| -> Result<(), Failure> {
        for obj in objects {
            if let Some(p) = pattern {
                let mut name = if p.contains(&b'.') {
                    format!("{}.", obj.schema).into_bytes()
                } else {
                    Vec::new()
                };
                name.extend(obj.table.iter().map(u8::to_ascii_lowercase));
                let glob = p.iter().any(|c| matches!(c, b'*' | b'?' | b'['));
                if !predicate(db, p, &name, glob, !glob)? {
                    continue;
                }
            }
            if nosys && predicate(db, b"sqlite_%%", &obj.name, false, false)? {
                continue;
            }
            if obj.sql.is_some() {
                selected.push(obj);
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        error(e)?;
        return Ok(1);
    }
    for obj in selected {
        if let Some(sql) = &obj.sql {
            let sql = add_schema(db, &obj, sql);
            if indent {
                pretty(&mut shell.output, &sql)?;
            } else {
                schema_line(&mut shell.output, &sql, b";\n")?;
            }
        }
    }
    Ok(0)
}
