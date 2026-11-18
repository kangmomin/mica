//! SQL dump over public metadata (shell.c:25140-25251,21210-21474).
use crate::{
    db::{Db, Failure, with_db},
    meta::option,
    render,
    schema::{self, Object},
    state::{Mode, Settings, ShellState, diagnostic},
    text,
};
use mica_engine::{Connection, Error, ResultCode};
use mica_storage::vfs::Vfs;
use std::io::{self, Write};

#[derive(Default)]
struct Options {
    data: bool,
    nosys: bool,
    rowids: bool,
    newlines: bool,
}
fn matches(db: &Db, pattern: &[u8], name: &[u8]) -> Result<bool, Failure> {
    schema::predicate(db, pattern, name, false, true)
}
/// B5: each correlated EXISTS retains source order, even for nonvirtual rows.
fn shadow(db: &Db, pattern: &[u8], obj: &Object, all: &[Object]) -> Result<bool, Failure> {
    for virtual_table in all {
        if !matches(db, pattern, &virtual_table.name)? {
            continue;
        }
        if !virtual_table
            .sql
            .as_ref()
            .is_some_and(|s| text::strlike(b"CREATE VIRTUAL TABLE%", s, None))
        {
            continue;
        }
        let mut prefix = virtual_table.name.clone();
        prefix.push(b'_');
        if obj.name.starts_with(&prefix) {
            return Ok(true);
        }
    }
    Ok(false)
}
fn selected(db: &Db, obj: &Object, all: &[Object], patterns: &[&[u8]]) -> Result<bool, Failure> {
    if patterns.is_empty() {
        return Ok(true);
    }
    for pattern in patterns {
        if matches(db, pattern, &obj.name)? || shadow(db, pattern, obj, all)? {
            return Ok(true);
        }
    }
    Ok(false)
}
/// outputDumpWarning's unparenthesized OR deliberately has different precedence.
/// Stop at the first matching row, as one sqlite3_step does (shell.c:24726-24740).
fn warning(db: &Db, all: &[Object], patterns: &[&[u8]]) -> Result<bool, Failure> {
    for obj in all {
        let virtual_table = obj
            .sql
            .as_ref()
            .is_some_and(|s| text::strlike(b"CREATE VIRTUAL TABLE%", s, None));
        if patterns.is_empty() {
            if virtual_table {
                return Ok(true);
            }
        } else {
            for (i, pattern) in patterns.iter().enumerate() {
                if ((i != 0 || virtual_table) && matches(db, pattern, &obj.name)?)
                    || shadow(db, pattern, obj, all)?
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}
pub(crate) fn dump(shell: &mut ShellState, args: &[Vec<u8>]) -> io::Result<i32> {
    let saved_echo = shell.echo;
    let saved_newlines = shell.settings.newlines;
    shell.echo = false;
    shell.settings.newlines = false;
    let mut options = Options::default();
    let mut patterns = Vec::new();
    for arg in args.iter().skip(1) {
        if option(arg, b"data-only") {
            options.data = true;
        } else if option(arg, b"nosys") {
            options.nosys = true;
        } else if option(arg, b"preserve-rowids") {
            options.rowids = true;
        } else if option(arg, b"newlines") {
            options.newlines = true;
            shell.settings.newlines = true;
        } else if arg.starts_with(b"-") {
            diagnostic(&[b"Unknown option \"", arg, b"\" on \".dump\"\n"])?;
            return Ok(1);
        } else {
            patterns.push(arg.as_slice());
        }
    }
    if !shell.open_db(false)? {
        return Ok(1);
    }
    let Some(db) = &shell.db else {
        return Ok(1);
    };
    let rows = schema::objects(db).map(|objects| {
        objects
            .into_iter()
            .filter(|o| o.schema == "main")
            .collect::<Vec<_>>()
    });
    if let Ok(all) = &rows {
        match warning(db, all, &patterns) {
            Ok(true) => shell.output.write_all(
                b"/* WARNING: Script requires that SQLITE_DBCONFIG_DEFENSIVE be disabled */\n",
            )?,
            Err(e) => diagnostic(&[b"SQL error: ", e.error.message.as_bytes(), b"\n"])?,
            Ok(false) => {}
        }
    }
    if !options.data {
        shell
            .output
            .write_all(b"PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;\n")?;
    }
    // B15: a read snapshot only when we own the transaction. Never end a caller's transaction.
    let own = db.is_autocommit();
    if own {
        let _ = db.query("BEGIN", &[]);
    }
    let (mut errors, mut failed, mut writable) = (0_usize, false, false);
    match rows {
        Err(e) => {
            // run_schema_dump_query's corrupt retry emits both diagnostics.
            if e.error.code == ResultCode::Corrupt {
                shell
                    .output
                    .write_all(b"/****** CORRUPTION ERROR *******/\n")?;
                writeln!(shell.output, "/****** {} ******/", e.error.message)?;
                match schema::objects(db) {
                    Ok(_) => {}
                    Err(retry) => writeln!(
                        shell.output,
                        "/****** ERROR: {} ******/",
                        retry.error.message
                    )?,
                }
            }
            if !options.data {
                marker(&mut shell.output, &e)?;
                errors += usize::from(e.error.code != ResultCode::Corrupt);
            }
        }
        Ok(all) => {
            // B5: ordinary WHERE terms precede the correlated OR; ORDER BY
            // forces evaluation of every candidate before the first callback.
            let first = (|| -> Result<Vec<&Object>, Failure> {
                let mut tables = Vec::new();
                for obj in &all {
                    if obj.kind == b"table"
                        && obj.sql.is_some()
                        && selected(db, obj, &all, &patterns)?
                    {
                        tables.push(obj);
                    }
                }
                tables.sort_by_key(|o| o.table == b"sqlite_sequence");
                Ok(tables)
            })();
            if let Ok(tables) = first {
                for obj in tables {
                    let name = &obj.name;
                    let sql = obj.sql.as_deref().unwrap_or_default();
                    if name == b"sqlite_sequence" && !options.nosys {
                        if !options.data {
                            shell.output.write_all(b"DELETE FROM sqlite_sequence;\n")?;
                        }
                    } else if text::strglob(b"sqlite_stat?", name) && !options.nosys {
                        if !options.data {
                            shell.output.write_all(b"ANALYZE sqlite_schema;\n")?;
                        }
                    } else if name.starts_with(b"sqlite_") {
                        continue;
                    } else if !options.data && sql.starts_with(b"CREATE VIRTUAL TABLE") {
                        if !writable {
                            shell.output.write_all(b"PRAGMA writable_schema=ON;\n")?;
                            writable = true;
                        }
                        shell.output.write_all(b"INSERT INTO sqlite_schema(type,name,tbl_name,rootpage,sql)VALUES('table',")?;
                        for value in [name.as_slice(), name.as_slice()] {
                            text::quoted(&mut shell.output, value, b'\'')?;
                            shell.output.write_all(b",")?;
                        }
                        shell.output.write_all(b"0,")?;
                        text::quoted(&mut shell.output, sql, b'\'')?;
                        shell.output.write_all(b");\n")?;
                        continue;
                    } else if !options.data {
                        schema::schema_line(&mut shell.output, sql, b";\n")?;
                    }
                    let metadata = table_columns(db, obj, &options);
                    let (columns, rowid) = match metadata {
                        Ok(m) => m,
                        Err(message) => {
                            diagnostic(&[
                                b"Error: .dump cannot read table \"",
                                name,
                                b"\": ",
                                message.as_bytes(),
                                b"\n",
                            ])?;
                            errors += 1;
                            failed = true;
                            continue;
                        }
                    };
                    let mut dest = Vec::new();
                    text::identifier(&mut dest, name)?;
                    if let Some(alias) = &rowid {
                        dest.push(b'(');
                        dest.extend_from_slice(alias.as_bytes());
                        for col in &columns {
                            dest.push(b',');
                            text::identifier(&mut dest, col)?;
                        }
                        dest.push(b')');
                    }
                    let mut select = b"SELECT ".to_vec();
                    if let Some(alias) = rowid {
                        select.extend_from_slice(alias.as_bytes());
                        select.push(b',');
                    }
                    for (i, col) in columns.iter().enumerate() {
                        if i > 0 {
                            select.push(b',');
                        }
                        text::identifier(&mut select, col)?;
                    }
                    select.extend_from_slice(b" FROM ");
                    text::identifier(&mut select, name)?;
                    let select = match std::str::from_utf8(&select) {
                        Ok(s) => s,
                        Err(_) => continue,
                    };
                    let mut settings = Settings {
                        mode: Mode::Insert,
                        table: dest,
                        newlines: options.newlines,
                        ..Settings::default()
                    };
                    let error = with_db!(
                        db,
                        c,
                        dump_rows(c, select, &mut settings, &mut shell.output)
                    )?;
                    if let Some(error) = error {
                        if error.code == ResultCode::Corrupt {
                            shell
                                .output
                                .write_all(b"/****** CORRUPTION ERROR *******/\n")?;
                            // shell.c:21424: reverse_unordered_selects around the retry.
                            toggle_select_order(db);
                            let _ = with_db!(
                                db,
                                c,
                                dump_rows(c, select, &mut settings, &mut shell.output)
                            )?;
                            toggle_select_order(db);
                        }
                        errors += 1;
                    }
                }
            }
            // The second query has no sorter: emit each result before evaluating
            // the following row. On failure, run_table_dump_query adds nErr.
            if !options.data {
                for obj in &all {
                    if obj.sql.is_none()
                        || ![b"index".as_slice(), b"trigger", b"view"]
                            .contains(&obj.kind.as_slice())
                    {
                        continue;
                    }
                    match selected(db, obj, &all, &patterns) {
                        Ok(false) => continue,
                        Err(e) => {
                            marker(&mut shell.output, &e)?;
                            errors += 1;
                            break;
                        }
                        Ok(true) => {}
                    }
                    if let Some(sql) = &obj.sql {
                        shell.output.write_all(text::cstr(sql))?;
                        // run_table_dump_query uses a -- scan rather than printSchemaLine.
                        shell
                            .output
                            .write_all(if sql.windows(2).any(|w| w == b"--") {
                                b"\n;\n"
                            } else {
                                b";\n"
                            })?;
                    }
                }
            }
        }
    }
    if writable {
        shell.output.write_all(b"PRAGMA writable_schema=OFF;\n")?;
    }
    if own {
        let _ = db.query("COMMIT", &[]);
    }
    if !options.data {
        shell.output.write_all(if errors == 0 {
            b"COMMIT;\n"
        } else {
            b"ROLLBACK; -- due to errors\n"
        })?;
    }
    shell.echo = saved_echo;
    shell.settings.newlines = saved_newlines;
    Ok(i32::from(failed))
}
fn marker(out: &mut dyn Write, e: &Failure) -> io::Result<()> {
    writeln!(
        out,
        "/**** ERROR: ({}) {} *****/",
        e.error.code as i32, e.error.message
    )
}
/// tableColumnList, shell.c:21210-21299, via unqualified public PRAGMA.
fn table_columns(
    db: &Db,
    obj: &Object,
    opts: &Options,
) -> Result<(Vec<Vec<u8>>, Option<String>), String> {
    let name = std::str::from_utf8(&obj.name)
        .map_err(|_| "non-UTF-8 identifier is not supported by mica".to_string())?;
    if obj
        .sql
        .as_ref()
        .is_some_and(|s| std::str::from_utf8(s).is_err())
    {
        return Err("non-UTF-8 stored schema is not supported by mica".into());
    }
    let quoted = format!("'{}'", name.replace('\'', "''"));
    let rows = db
        .query(&format!("PRAGMA table_info={quoted}"), &[])
        .map_err(|e| e.error.message)?;
    if rows.is_empty() {
        return Err(format!("no such table: {name}"));
    }
    let columns: Vec<_> = rows
        .iter()
        .map(|r| {
            r.get(1)
                .map_or_else(Vec::new, |v| text::plain(v.as_ref(), b""))
        })
        .collect();
    let pks: Vec<_> = rows
        .iter()
        .filter(|r| {
            r.get(5)
                .is_some_and(|v| matches!(v,mica_engine::Value::Integer(n) if *n != 0))
        })
        .collect();
    let is_ipk = pks.len() == 1
        && pks[0]
            .get(2)
            .is_some_and(|v| text::plain(v.as_ref(), b"").eq_ignore_ascii_case(b"INTEGER"));
    let mut preserve = opts.rowids;
    if preserve && is_ipk {
        let indexes = db
            .query(&format!("PRAGMA index_list={quoted}"), &[])
            .map_err(|e| e.error.message)?;
        preserve = indexes.iter().any(|r| {
            r.get(3)
                .is_some_and(|v| text::plain(v.as_ref(), b"") == b"pk")
        });
    }
    let mut rowid = None;
    if preserve {
        for alias in ["rowid", "_rowid_", "oid"] {
            if columns
                .iter()
                .any(|c| c.eq_ignore_ascii_case(alias.as_bytes()))
            {
                continue;
            }
            let quoted_table = format!("\"{}\"", name.replace('"', "\"\""));
            if db
                .query(&format!("SELECT {alias} FROM {quoted_table} LIMIT 0"), &[])
                .is_ok()
            {
                rowid = Some(alias.into());
            }
            break;
        }
    }
    Ok((columns, rowid))
}
fn dump_rows<V: Vfs>(
    db: &Connection<V>,
    sql: &str,
    settings: &mut Settings,
    output: &mut crate::state::Output,
) -> io::Result<Option<Error>> {
    match db.prepare(sql) {
        Ok(Some((mut stmt, _))) => render::statement(&mut stmt, settings, output),
        Ok(None) => Ok(None),
        Err(e) => Ok(Some(e)),
    }
}

fn toggle_select_order(db: &Db) {
    let enabled = db
        .query("PRAGMA reverse_unordered_selects", &[])
        .ok()
        .and_then(|r| r.first().and_then(|r| r.first()).cloned())
        .is_some_and(|v| matches!(v,mica_engine::Value::Integer(i) if i != 0));
    let _ = db.query(
        if enabled {
            "PRAGMA reverse_unordered_selects=OFF"
        } else {
            "PRAGMA reverse_unordered_selects=ON"
        },
        &[],
    );
}
