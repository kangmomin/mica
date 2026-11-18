//! Byte-oriented import (shell.c:25554-25848,22653-22762,24542-24716).
use crate::{
    db::{self, with_db},
    help,
    meta::option,
    state::{Mode, ShellState, diagnostic},
    text,
};
use mica_engine::{Connection, Step, Value};
use mica_storage::vfs::Vfs;
use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
};

struct Reader {
    input: BufReader<File>,
    file: Vec<u8>,
    col: u8,
    row: u8,
    csv: bool,
    first: bool,
    term: Option<u8>,
    line: usize,
}
impl Reader {
    fn byte(&mut self) -> Option<u8> {
        let mut byte = [0];
        // fgetc treats read failures as EOF, just as shell.c does.
        (self.input.read(&mut byte).ok() == Some(1)).then_some(byte[0])
    }
    fn warning(&self, line: usize, message: &[u8]) -> io::Result<()> {
        diagnostic(&[&self.file, format!(":{line}: ").as_bytes(), message, b"\n"])
    }
    /// csv_read_one_field and ascii_read_one_field, shell.c:22653-22762.
    fn field(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut value = Vec::new();
        let Some(mut c) = self.byte() else {
            self.term = None;
            return Ok(None);
        };
        if self.csv && c == b'"' {
            let start = self.line;
            let (mut pc, mut ppc) = (None, None);
            loop {
                let c = self.byte();
                if c == Some(self.row) {
                    self.line = self.line.saturating_add(1);
                }
                if c == Some(b'"') && pc == Some(b'"') {
                    pc = None;
                    continue;
                }
                if (pc == Some(b'"') && (c == Some(self.col) || c == Some(self.row) || c.is_none()))
                    || (c == Some(self.row) && pc == Some(b'\r') && ppc == Some(b'"'))
                {
                    while value.pop().is_some_and(|b| b != b'"') {}
                    self.term = c;
                    break;
                }
                if pc == Some(b'"') && c != Some(b'\r') {
                    self.warning(self.line, b"unescaped \" character")?;
                }
                let Some(c) = c else {
                    self.warning(start, b"unterminated \"-quoted field")?;
                    self.term = None;
                    break;
                };
                value.push(c);
                ppc = pc;
                pc = Some(c);
            }
        } else {
            if self.csv && self.first && c == 239 {
                value.push(c);
                match self.byte() {
                    Some(187) => {
                        value.push(187);
                        match self.byte() {
                            Some(191) => {
                                self.first = false;
                                return self.field();
                            }
                            Some(next) => c = next,
                            None => {
                                self.first = false;
                                self.term = None;
                                return Ok(Some(value));
                            }
                        }
                    }
                    Some(next) => c = next,
                    None => {
                        self.first = false;
                        self.term = None;
                        return Ok(Some(value));
                    }
                }
            }
            loop {
                if c == self.col || c == self.row {
                    self.term = Some(c);
                    break;
                }
                value.push(c);
                let Some(next) = self.byte() else {
                    self.term = None;
                    break;
                };
                c = next;
            }
            if self.term == Some(self.row) {
                self.line = self.line.saturating_add(1);
                if self.csv && value.last() == Some(&b'\r') {
                    value.pop();
                }
            }
        }
        self.first = false;
        Ok(Some(value))
    }
    fn record(&mut self) -> io::Result<Vec<Vec<u8>>> {
        let mut result = Vec::new();
        while let Some(field) = self.field()? {
            result.push(field);
            if self.term != Some(self.col) {
                break;
            }
        }
        Ok(result)
    }
}
/// zAutoColumn's NOCASE duplicates and least collision-free zero padding.
/// This pinned O2 build's zColDigits SQL lacks END, so nDigits is zero.
fn auto_columns(fields: &[Vec<u8>]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let names: Vec<Vec<u8>> = fields
        .iter()
        .map(|s| {
            let s = text::cstr(s);
            if s.is_empty() {
                b"?".to_vec()
            } else {
                s.to_vec()
            }
        })
        .collect();
    let repeated: Vec<bool> = names
        .iter()
        .enumerate()
        .map(|(i, s)| {
            names
                .iter()
                .enumerate()
                .any(|(j, t)| i != j && s.eq_ignore_ascii_case(t))
        })
        .collect();
    let mut zeros = 0;
    loop {
        let candidates: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut name = s.clone();
                if repeated[i] {
                    name.push(b'_');
                    name.extend(std::iter::repeat_n(b'0', zeros));
                    name.extend_from_slice((i + 1).to_string().as_bytes());
                }
                name
            })
            .collect();
        if !candidates.iter().enumerate().any(|(i, s)| {
            candidates
                .iter()
                .skip(i + 1)
                .any(|t| s.eq_ignore_ascii_case(t))
        }) {
            return (names, candidates);
        }
        zeros += 1;
    }
}
fn quoted_name(name: &[u8]) -> Option<String> {
    std::str::from_utf8(text::cstr(name))
        .ok()
        .map(|s| format!("\"{}\"", s.replace('"', "\"\"")))
}
fn identifier_error() -> io::Result<i32> {
    diagnostic(&[b"Error: non-UTF-8 import identifier is not supported by mica\n"])?;
    Ok(1)
}
pub(crate) fn import(shell: &mut ShellState, args: &[Vec<u8>]) -> io::Result<i32> {
    let (mut file, mut table, mut schema) = (None, None, None);
    let mut verbose = 0;
    let mut skip = 0_i32;
    let mut csv = shell.settings.mode != Mode::Ascii;
    let mut separators = None;
    let mut i = 1;
    while let Some(arg) = args.get(i) {
        if !arg.starts_with(b"-") {
            if file.is_none() {
                file = Some(arg.as_slice());
            } else if table.is_none() {
                table = Some(arg.as_slice());
            } else {
                shell.output.write_all(b"ERROR: extra argument: \"")?;
                shell.output.write_all(arg)?;
                shell.output.write_all(b"\".  Usage:\n")?;
                help::show(shell.output.direct(), Some(b"import"))?;
                return Ok(1);
            }
        } else if option(arg, b"v") {
            verbose += 1;
        } else if option(arg, b"schema") && i + 1 < args.len() {
            i += 1;
            schema = args.get(i).map(Vec::as_slice);
        } else if option(arg, b"skip") && i + 1 < args.len() {
            i += 1;
            skip = text::integer(&args[i]) as i32;
        } else if option(arg, b"csv") {
            csv = true;
            separators = Some((b',', b'\n'));
        } else if option(arg, b"ascii") {
            csv = false;
            separators = Some((31, 30));
        } else {
            shell.output.write_all(b"ERROR: unknown option: \"")?;
            shell.output.write_all(if arg.starts_with(b"--") {
                &arg[1..]
            } else {
                arg.as_slice()
            })?;
            shell.output.write_all(b"\".  Usage:\n")?;
            help::show(shell.output.direct(), Some(b"import"))?;
            return Ok(1);
        }
        i += 1;
    }
    let (Some(file), Some(table)) = (file, table) else {
        shell.output.write_all(if file.is_none() {
            b"ERROR: missing FILE argument. Usage:\n"
        } else {
            b"ERROR: missing TABLE argument. Usage:\n"
        })?;
        help::show(shell.output.direct(), Some(b"import"))?;
        return Ok(1);
    };
    if !shell.open_db(false)? {
        return Ok(1);
    }
    let explicit = separators.is_some();
    let (col, row) = if let Some(pair) = separators {
        pair
    } else {
        {
            let (kind, sep) = ("column", &shell.settings.col_sep);
            if sep.is_empty() {
                diagnostic(&[
                    format!("Error: non-null {kind} separator required for import\n").as_bytes(),
                ])?;
                return Ok(1);
            }
            if sep.len() > 1 {
                diagnostic(&[format!(
                    "Error: multi-character {kind} separators not allowed for import\n"
                )
                .as_bytes()])?;
                return Ok(1);
            }
        }
        if shell.settings.row_sep.is_empty() {
            diagnostic(&[b"Error: non-null row separator required for import\n"])?;
            return Ok(1);
        }
        if shell.settings.mode == Mode::Csv && shell.settings.row_sep == b"\r\n" {
            shell.settings.row_sep = b"\n".to_vec();
        }
        if shell.settings.row_sep.len() > 1 {
            diagnostic(&[b"Error: multi-character row separators not allowed for import\n"])?;
            return Ok(1);
        }
        (shell.settings.col_sep[0], shell.settings.row_sep[0])
    };
    if file.starts_with(b"|") {
        diagnostic(&[b"Error: pipes are not supported in this OS\n"])?;
        return Ok(1);
    }
    let Ok(input) = File::open(db::path(file)) else {
        diagnostic(&[b"Error: cannot open \"", file, b"\"\n"])?;
        return Ok(1);
    };
    if verbose >= 2 || (verbose >= 1 && !explicit) {
        shell.output.write_all(b"Column separator ")?;
        text::c_string(&mut shell.output, &[col])?;
        shell.output.write_all(b", row separator ")?;
        text::c_string(&mut shell.output, &[row])?;
        shell.output.write_all(b"\n")?;
    }
    let mut reader = Reader {
        input: BufReader::new(input),
        file: file.to_vec(),
        col,
        row,
        csv,
        first: true,
        term: Some(0),
        line: 1,
    };
    for _ in 0..skip.max(0) {
        reader.record()?;
    }
    let Some(mut full) = quoted_name(table) else {
        return identifier_error();
    };
    if let Some(schema) = schema {
        let Some(schema) = quoted_name(schema) else {
            return identifier_error();
        };
        full = format!("{schema}.{full}");
    }
    let Some(db) = &shell.db else {
        return Ok(1);
    };
    with_db!(
        db,
        c,
        import_rows(
            c,
            &mut reader,
            &full,
            verbose,
            shell.settings.mode == Mode::Ascii,
            &mut shell.output
        )
    )
}
fn import_rows<V: Vfs>(
    db: &Connection<V>,
    reader: &mut Reader,
    full: &str,
    verbose: i32,
    ascii_mode: bool,
    output: &mut crate::state::Output,
) -> io::Result<i32> {
    let select = format!("SELECT * FROM {full}");
    let mut prepared = db.prepare(&select);
    if prepared
        .as_ref()
        .is_err_and(|e| e.message.starts_with("no such table: "))
    {
        let header = reader.record()?;
        let (original, names) = auto_columns(&header);
        if original != names {
            diagnostic(&[
                b"Columns renamed during .import ",
                &reader.file,
                b" due to duplicates:\n",
            ])?;
            let changed: Vec<_> = original
                .iter()
                .zip(&names)
                .filter(|(a, b)| a != b)
                .collect();
            for (i, (a, b)) in changed.iter().enumerate() {
                let mut line = Vec::new();
                text::quoted(&mut line, a, b'"')?;
                line.extend_from_slice(b" to ");
                text::quoted(&mut line, b, b'"')?;
                line.extend_from_slice(if i + 1 < changed.len() { b",\n" } else { b"\n" });
                diagnostic(&[&line])?;
            }
        }
        if names.is_empty() {
            diagnostic(&[&reader.file, b": empty file\n"])?;
            return Ok(1);
        }
        let mut create = format!("CREATE TABLE {full}(\n");
        for (i, name) in names.iter().enumerate() {
            let Some(name) = quoted_name(name) else {
                return identifier_error();
            };
            if i > 0 {
                create.push_str(if i % 4 == 0 { ",\n " } else { ", " });
            }
            create.push_str(&name);
            create.push_str(" TEXT");
        }
        create.push_str(")\n");
        if verbose > 0 {
            writeln!(output, "{create}")?;
        }
        match db.prepare(&create).and_then(|p| {
            if let Some((mut s, _)) = p {
                s.step().map(|_| ())
            } else {
                Ok(())
            }
        }) {
            Ok(()) => {}
            Err(e) => {
                diagnostic(&[
                    create.as_bytes(),
                    b" failed:\n",
                    e.message.as_bytes(),
                    b"\n",
                ])?;
                return Ok(1);
            }
        }
        prepared = db.prepare(&select);
    }
    let cols = match prepared {
        Ok(Some((s, _))) => s.column_count(),
        Ok(None) => return Ok(0),
        Err(e) => {
            diagnostic(&[b"Error: ", e.message.as_bytes(), b"\n"])?;
            return Ok(1);
        }
    };
    if cols == 0 {
        return Ok(0);
    }
    let insert = format!(
        "INSERT INTO {full} VALUES({})",
        std::iter::repeat_n("?", cols).collect::<Vec<_>>().join(",")
    );
    if verbose >= 2 {
        writeln!(output, "Insert using: {insert}")?;
    }
    let mut stmt = match db.prepare(&insert) {
        Ok(Some((stmt, _))) => stmt,
        Ok(None) => return Ok(0),
        Err(e) => {
            diagnostic(&[b"Error: ", e.message.as_bytes(), b"\n"])?;
            return Ok(1);
        }
    };
    let owned = db.is_autocommit();
    if owned {
        execute_ignore(db, "BEGIN");
    }
    let (mut added, mut errors, mut status) = (0_usize, 0_usize, 0);
    loop {
        let start = reader.line;
        let mut fields = Vec::new();
        for i in 0..cols {
            let mut field = reader.field()?;
            // shell.c:25802 tests z[0], including a leading NUL, in ASCII mode.
            if i == 0
                && (field.is_none()
                    || (ascii_mode && field.as_ref().is_some_and(|f| text::cstr(f).is_empty())))
            {
                break;
            }
            if field.is_none() && reader.csv && i + 1 == cols && i > 0 {
                field = Some(Vec::new());
            }
            fields.push(field);
            if i + 1 < cols && reader.term != Some(reader.col) {
                reader.warning(
                    start,
                    format!(
                        "expected {cols} columns but found {} - filling the rest with NULL",
                        i + 1
                    )
                    .as_bytes(),
                )?;
                fields.resize(cols, None);
                break;
            }
        }
        // shell.c:25820-25838 keeps the loop counter when the first field
        // stopped binding. Draining enough extras can still step INSERT with
        // its previous bindings (initially NULL); reset retains those bindings.
        let mut n = fields.len();
        if reader.term == Some(reader.col) {
            loop {
                reader.field()?;
                n += 1;
                if reader.term != Some(reader.col) {
                    break;
                }
            }
            reader.warning(
                start,
                format!("expected {cols} columns but found {n} - extras ignored").as_bytes(),
            )?;
        }
        if n < cols {
            if reader.term.is_none() {
                break;
            }
            continue;
        }
        let result = (|| {
            for (i, field) in fields.iter().enumerate() {
                stmt.bind(
                    i + 1,
                    field
                        .as_ref()
                        .map_or(Value::Null, |f| Value::Text(text::cstr(f).to_vec().into())),
                )?;
            }
            // Record step before reset: reset deliberately has no error result.
            while stmt.step()? == Step::Row {}
            Ok::<_, mica_engine::Error>(())
        })();
        stmt.reset();
        match result {
            Ok(()) => {
                status = 0;
                added += 1;
            }
            Err(e) => {
                status = e.code as i32;
                errors += 1;
                reader.warning(start, format!("INSERT failed: {}", e.message).as_bytes())?;
            }
        }
        if reader.term.is_none() {
            break;
        }
    }
    drop(stmt);
    if owned {
        execute_ignore(db, "COMMIT");
    }
    if verbose > 0 {
        writeln!(
            output,
            "Added {added} rows with {errors} errors using {} lines of input",
            reader.line.saturating_sub(1)
        )?;
    }
    Ok(status)
}
fn execute_ignore<V: Vfs>(db: &Connection<V>, sql: &str) {
    if let Ok(Some((mut s, _))) = db.prepare(sql) {
        let _ = s.step();
    }
}
#[cfg(test)]
mod tests {
    use super::auto_columns;
    #[test]
    fn auto_column_collision_padding_matches_pinned_o2() {
        for (input, want) in [
            ("a,A,,a", "a_1,A_2,?,a_4"),
            ("A,a,,A_1", "A_01,a_02,?,A_1"),
            ("a,A,a_1,a_01", "a_001,A_002,a_1,a_01"),
            ("a,a,a_1,A_1", "a_1,a_2,a_1_3,A_1_4"),
            (",,", "?_1,?_2,?_3"),
            (
                "a,A,c3,c4,c5,c6,c7,c8,c9,c10",
                "a_1,A_2,c3,c4,c5,c6,c7,c8,c9,c10",
            ),
        ] {
            let fields = input
                .split(',')
                .map(|s| s.as_bytes().to_vec())
                .collect::<Vec<_>>();
            let (_, names) = auto_columns(&fields);
            assert_eq!(
                names,
                want.split(',')
                    .map(|s| s.as_bytes().to_vec())
                    .collect::<Vec<_>>()
            );
        }
    }
}
