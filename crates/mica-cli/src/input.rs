//! Input frames and completion, ported from shell.c:28127-28556 and complete.c.
use crate::{
    db::Failure,
    state::{ShellState, diagnostic},
    text,
};
use mica_types::{Error, ResultCode};
use std::io::{self, BufRead, Write};
use std::time::Instant;

/// Only the buffered byte operations used by local_getline. Sharing this small
/// interface avoids pulling every Read convenience method into each input frame.
pub(crate) trait Input {
    fn fill_buf(&mut self) -> io::Result<&[u8]>;
    fn consume(&mut self, n: usize);
}
impl<R: BufRead> Input for R {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        BufRead::fill_buf(self)
    }
    fn consume(&mut self, n: usize) {
        BufRead::consume(self, n);
    }
}

/// local_getline, shell.c:1757-1786. fgets consumes bytes after an embedded
/// NUL, then strlen makes the next chunk overwrite them. Keep its 100-byte
/// growth boundaries: replacing this with read_until changes input grouping.
fn local_getline(input: &mut dyn Input, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    let mut capacity = 100_usize;
    loop {
        if line.len().saturating_add(100) > capacity {
            capacity = capacity
                .checked_mul(2)
                .and_then(|n| n.checked_add(100))
                .ok_or_else(|| io::Error::other("input line too long"))?;
        }
        let start = line.len();
        let mut left = capacity - start - 1;
        let mut read = false;
        while left > 0 {
            // Like fgets, an input-stream error ends this read without a diagnostic.
            let available = input.fill_buf().unwrap_or_default();
            if available.is_empty() {
                break;
            }
            let bytes = &available[..available.len().min(left)];
            let take = bytes
                .iter()
                .position(|&c| c == b'\n')
                .map_or(bytes.len(), |n| n + 1);
            let newline = bytes.get(take - 1) == Some(&b'\n');
            line.extend_from_slice(&bytes[..take]);
            input.consume(take);
            left -= take;
            read = true;
            if newline {
                break;
            }
        }
        line.truncate(start + text::cstr(&line[start..]).len());
        if !read {
            return Ok(!line.is_empty());
        }
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(true);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Source {
    Line(usize),
    Interactive,
    Argument,
}
#[derive(Default)]
struct Scan {
    wait: u8,
    dark: bool,
    semi: bool,
    parens: i64,
}
impl Scan {
    /// quickscan, shell.c:28148-28228; scan state continues between physical lines.
    fn line(&mut self, b: &[u8]) {
        let b = text::cstr(b);
        let mut i = 0;
        while let Some(&c) = b.get(i) {
            i += 1;
            if self.wait != 0 {
                if c == self.wait {
                    if c == b'*' {
                        if b.get(i) != Some(&b'/') {
                            continue;
                        }
                        i += 1;
                    } else if c != b']' && b.get(i) == Some(&c) {
                        i += 1;
                        continue;
                    }
                    self.wait = 0;
                }
                continue;
            }
            if text::space(&c) {
                continue;
            }
            match c {
                b'-' if b.get(i) == Some(&b'-') => {
                    while b.get(i).is_some_and(|c| *c != b'\n') {
                        i += 1;
                    }
                }
                b';' => {
                    self.semi = true;
                }
                b'/' if b.get(i) == Some(&b'*') => {
                    i += 1;
                    self.wait = b'*';
                }
                b'[' | b'`' | b'\'' | b'"' => {
                    self.wait = if c == b'[' { b']' } else { c };
                    self.dark = true;
                    self.semi = false;
                }
                _ => {
                    if c == b'(' {
                        self.parens = self.parens.saturating_add(1);
                    }
                    if c == b')' {
                        self.parens = self.parens.saturating_sub(1);
                    }
                    self.dark = true;
                    self.semi = false;
                }
            }
        }
    }
    fn white(&self) -> bool {
        self.wait == 0 && !self.dark
    }
    fn terminated(&self) -> bool {
        self.wait == 0 && self.semi
    }
    fn prompt(&self, base: &[u8]) -> Vec<u8> {
        // dynamicContinuePrompt, shell.c:1566-1593. Mica default is X4.
        let n = text::cstr(base).len();
        if n == 0 || (self.wait == 0 && self.parens == 0) {
            return text::cstr(base).to_vec();
        }
        let mut p = if self.wait != 0 {
            let awaiting = if self.wait == b'*' {
                b"/*".as_slice()
            } else {
                std::slice::from_ref(&self.wait)
            };
            if awaiting.len() > n.wrapping_sub(3) {
                return text::cstr(base).to_vec();
            }
            let mut p = awaiting.to_vec();
            p.resize(3, b' ');
            p
        } else if self.parens > 9 {
            b"(..".to_vec()
        } else if self.parens < 0 {
            b")x!".to_vec()
        } else {
            vec![b'(', b'x', b'0' + self.parens as u8]
        };
        p.extend_from_slice(text::cstr(base.get(3..).unwrap_or_default()));
        p.truncate(18);
        p
    }
}
fn terminator(b: &[u8]) -> bool {
    let b = text::trim_start(b);
    let rest = if let Some(r) = b.strip_prefix(b"/") {
        r
    } else if b.get(..2).is_some_and(|p| p.eq_ignore_ascii_case(b"go")) {
        &b[2..]
    } else {
        return false;
    };
    let mut s = Scan::default();
    s.line(rest);
    s.white() && !s.semi
}
/// sqlite3_complete, sqlite3.c:177817-178000. Also returns the first complete
/// statement boundary for X1, which rejects invalid UTF-8 without losing neighbors.
pub(crate) fn complete(bytes: &[u8]) -> (bool, Option<usize>) {
    const TRANS: [[usize; 8]; 8] = [
        [1, 0, 2, 3, 4, 2, 2, 2],
        [1, 1, 2, 3, 4, 2, 2, 2],
        [1, 2, 2, 2, 2, 2, 2, 2],
        [1, 3, 3, 2, 4, 2, 2, 2],
        [1, 4, 2, 2, 2, 4, 5, 2],
        [6, 5, 5, 5, 5, 5, 5, 5],
        [6, 6, 5, 5, 5, 5, 5, 7],
        [1, 7, 5, 5, 5, 5, 5, 5],
    ];
    let b = text::cstr(bytes);
    let mut i = 0;
    let mut state = 0;
    let mut first = None;
    let id = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    while let Some(&c) = b.get(i) {
        let token = match c {
            b';' => 0,
            b' ' | b'\r' | b'\t' | b'\n' | 12 => 1,
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                if i == b.len() {
                    return (false, first);
                }
                i += 1;
                1
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                if i == b.len() {
                    return (state == 1, first);
                }
                1
            }
            b'[' | b'`' | b'"' | b'\'' => {
                let q = if c == b'[' { b']' } else { c };
                i += 1;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                if i == b.len() {
                    return (false, first);
                }
                2
            }
            _ if id(c) => {
                let start = i;
                i += 1;
                while b.get(i).is_some_and(|c| id(*c)) {
                    i += 1;
                }
                let word = &b[start..i];
                i -= 1;
                if word.eq_ignore_ascii_case(b"create") {
                    4
                } else if word.eq_ignore_ascii_case(b"trigger") {
                    6
                } else if word.eq_ignore_ascii_case(b"temp")
                    || word.eq_ignore_ascii_case(b"temporary")
                {
                    5
                } else if word.eq_ignore_ascii_case(b"end") {
                    7
                } else if word.eq_ignore_ascii_case(b"explain") {
                    3
                } else {
                    2
                }
            }
            _ => 2,
        };
        state = TRANS[state][token];
        i += 1;
        if c == b';' && state == 1 && first.is_none() {
            first = Some(i);
        }
    }
    (state == 1, first)
}
struct SqlOutcome {
    code: i32,
    invalid: bool,
}
impl ShellState {
    pub(crate) fn echo_input(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.echo {
            self.output.write_all(text::cstr(bytes))?;
            self.output.write_all(b"\n")?;
        }
        Ok(())
    }
    fn report_sql(
        &self,
        source: Source,
        err: &Error,
        prepare: bool,
        context: Option<&str>,
    ) -> io::Result<()> {
        let kind = if prepare {
            "Parse error"
        } else {
            "Runtime error"
        };
        let head = match source {
            Source::Line(n) => format!("{kind} near line {n}: "),
            Source::Interactive => format!("{kind}: "),
            Source::Argument => format!(
                "Error: {}, ",
                if prepare { "in prepare" } else { "stepping" }
            ),
        };
        diagnostic(&[head.as_bytes(), err.message.as_bytes()])?;
        if err.code.code() > 1 {
            diagnostic(&[format!(" ({})", err.code.code()).as_bytes()])?;
        }
        diagnostic(&[b"\n"])?;
        if prepare
            && err.code == ResultCode::Error
            && let Some(sql) = context
        {
            diagnostic(&[
                b"  ",
                sql.trim().lines().next().unwrap_or("").as_bytes(),
                b"\n  ^--- error here\n",
            ])?;
        }
        Ok(())
    }
    fn utf8_sql(&mut self, sql: &str, source: Source) -> io::Result<i32> {
        let result = if let Some(db) = &self.db {
            db.execute(sql, &mut self.settings, &mut self.output)?
        } else {
            return Ok(1);
        };
        if let Some(Failure {
            error,
            prepare,
            tail,
        }) = result
        {
            self.report_sql(source, &error, prepare, Some(&tail))?;
            Ok(error.code.code())
        } else {
            Ok(0)
        }
    }
    fn sql_bytes(&mut self, bytes: &[u8], mut source: Source) -> io::Result<SqlOutcome> {
        if !self.open_db(false)? {
            return Ok(SqlOutcome {
                code: 1,
                invalid: false,
            });
        }
        let bytes = text::cstr(bytes);
        if let Ok(sql) = std::str::from_utf8(bytes) {
            return Ok(SqlOutcome {
                code: self.utf8_sql(sql, source)?,
                invalid: false,
            });
        }
        let mut tail = bytes;
        let mut invalid = false;
        let mut code = 0;
        while !tail.is_empty() {
            let end = complete(tail).1.unwrap_or(tail.len());
            let (statement, rest) = tail.split_at(end);
            match std::str::from_utf8(statement) {
                Ok(sql) => {
                    code = self.utf8_sql(sql, source)?;
                    if code != 0 {
                        break;
                    }
                }
                Err(_) => {
                    invalid = true;
                    self.invalid_input = true;
                    self.report_sql(
                        source,
                        &Error::new(ResultCode::Error, "non-UTF-8 input"),
                        true,
                        None,
                    )?;
                }
            }
            if self.bail && !matches!(source, Source::Interactive) && invalid {
                break;
            }
            if let Source::Line(n) = &mut source {
                *n = n.saturating_add(statement.iter().filter(|&&c| c == b'\n').count());
            }
            tail = rest;
        }
        Ok(SqlOutcome { code, invalid })
    }
    /// Argument SQL never consumes .once or reports timer/changes.
    pub(crate) fn argument_sql(&mut self, bytes: &[u8], echo: bool) -> io::Result<i32> {
        if echo {
            if !self.open_db(false)? {
                return Ok(1);
            }
            self.echo_input(bytes)?;
        }
        let outcome = self.sql_bytes(bytes, Source::Argument)?;
        Ok(if outcome.invalid && self.bail {
            1
        } else {
            outcome.code
        })
    }
    fn group(&mut self, bytes: &[u8], source: Source) -> io::Result<bool> {
        // open_db precedes BEGIN_TIMER, shell.c:28358.
        if !self.open_db(false)? {
            return Ok(true);
        }
        let started = Instant::now();
        let cpu = if self.timer { cpu_time() } else { (0, 0) };
        let outcome = self.sql_bytes(bytes, source)?;
        if self.timer {
            let elapsed = started.elapsed().as_millis();
            let now = cpu_time();
            let user = now.0.saturating_sub(cpu.0);
            let sys = now.1.saturating_sub(cpu.1);
            writeln!(
                io::stdout(),
                "Run Time: real {}.{:03} user {}.{:06} sys {}.{:06}",
                elapsed / 1000,
                elapsed % 1000,
                user / 1_000_000,
                user % 1_000_000,
                sys / 1_000_000,
                sys % 1_000_000
            )?;
        }
        let failed = outcome.code != 0 || outcome.invalid;
        if !failed
            && self.changes
            && let Some(db) = &self.db
        {
            let (c, t) = db.changes();
            writeln!(self.output, "changes: {c}   total_changes: {t}")?;
        }
        Ok(failed)
    }
    /// process_input owns its line numbers, SQL group, error count and quit state.
    pub(crate) fn process_input(
        &mut self,
        input: &mut dyn Input,
        interactive: bool,
        parent_line: usize,
    ) -> io::Result<i32> {
        if self.depth == 25 {
            diagnostic(&[format!(
                "Input nesting limit (25) reached at line {parent_line}. Check recursion.\n"
            )
            .as_bytes()])?;
            return Ok(1);
        }
        self.depth += 1;
        let result = self.frame(input, interactive);
        self.depth -= 1;
        result
    }
    fn frame(&mut self, input: &mut dyn Input, interactive: bool) -> io::Result<i32> {
        let mut line = Vec::new();
        let mut sql = Vec::new();
        let mut lineno = 0_usize;
        let mut start = 0;
        let mut scan = Scan::default();
        let mut failed = false;
        while (!failed || !self.bail || interactive) && self.exit.is_none() {
            self.output.flush()?;
            if interactive {
                let p = if sql.is_empty() {
                    text::cstr(&self.prompt).to_vec()
                } else {
                    scan.prompt(&self.continue_prompt)
                };
                io::stdout().write_all(&p)?;
                io::stdout().flush()?;
            }
            if !local_getline(input, &mut line)? {
                if interactive {
                    self.output.write_all(b"\n")?;
                }
                break;
            }
            lineno = lineno.saturating_add(1);
            if scan.wait == 0 && terminator(&line) {
                let mut with_semi = sql.clone();
                with_semi.push(b';');
                if sql.is_empty() || complete(&with_semi).0 {
                    line = b";".to_vec();
                }
            }
            scan.line(&line);
            if scan.white() && sql.is_empty() {
                self.echo_input(&line)?;
                scan = Scan::default();
                continue;
            }
            if sql.is_empty() && matches!(line.first(), Some(b'.' | b'#')) {
                self.echo_input(&line)?;
                if line.starts_with(b".") {
                    let code = self.meta(&line, lineno)?;
                    if code == 2 {
                        break;
                    }
                    failed |= code != 0;
                }
                scan = Scan::default();
                continue;
            }
            if sql.is_empty() {
                sql.extend_from_slice(text::trim_start(&line));
                start = lineno;
            } else {
                sql.push(b'\n');
                sql.extend_from_slice(&line);
            }
            if !sql.is_empty() && scan.terminated() && complete(&sql).0 {
                self.echo_input(&sql)?;
                failed |= self.group(
                    &sql,
                    if interactive {
                        Source::Interactive
                    } else {
                        Source::Line(start)
                    },
                )?;
                sql.clear();
                scan = Scan::default();
                self.group_end()?;
            } else if !sql.is_empty() && scan.white() {
                self.echo_input(&sql)?;
                sql.clear();
                scan = Scan::default();
            }
        }
        if !sql.is_empty() && self.exit.is_none() {
            self.echo_input(&sql)?;
            failed |= self.group(
                &sql,
                if interactive {
                    Source::Interactive
                } else {
                    Source::Line(start)
                },
            )?;
        }
        Ok(i32::from(failed))
    }
}
/// Safe std-only Linux CPU accounting. AT_CLKTCK supplies the kernel tick scale;
/// /proc is read directly, never via a subprocess. The plan normalizes timer values.
fn cpu_time() -> (u128, u128) {
    fn read() -> Option<(u128, u128)> {
        let aux = std::fs::read("/proc/self/auxv").ok()?;
        let word = std::mem::size_of::<usize>();
        let mut hz = 0;
        for pair in aux.chunks_exact(word * 2) {
            let key = usize::from_ne_bytes(pair[..word].try_into().ok()?);
            if key == 17 {
                hz = usize::from_ne_bytes(pair[word..].try_into().ok()?);
                break;
            }
        }
        if hz == 0 {
            return None;
        }
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        let (_, rest) = stat.rsplit_once(')')?;
        let mut fields = rest.split_ascii_whitespace().skip(11);
        Some((
            u128::from(fields.next()?.parse::<u64>().ok()?) * 1_000_000 / hz as u128,
            u128::from(fields.next()?.parse::<u64>().ok()?) * 1_000_000 / hz as u128,
        ))
    }
    read().unwrap_or((0, 0))
}
