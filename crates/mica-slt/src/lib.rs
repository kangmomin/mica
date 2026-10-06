//! sqllogictest runner for Mica (plan task H1, the A1 corpus gate).
//!
//! The script reader and the record loop port the upstream runner's verify mode
//! (`.oracles/sqllogictest/src/sqllogictest.c`, `slt_sqlite.c`) line for line: comment and blank-line
//! rules, `skipif`/`onlyif` against the engine label `sqlite`, `hash-threshold`, `halt`, the three sort
//! modes, MD5 hashing of result values, labelled results that must agree, and value rendering (`T` =
//! column text with `(empty)` and `@` for bytes outside `' '..='~'`, `I` = the 32-bit `column_int`,
//! `R` = `%.3f` of `column_double`). Like upstream, a query whose `step` fails keeps the rows it had
//! produced; a statement record runs every statement of its text (`sqlite3_exec`).
#![forbid(unsafe_code)]

pub mod cli;
pub mod md5;
pub mod render;

use std::collections::HashMap;

use md5::Md5;

/// What the runner needs from a database engine.
pub trait SltEngine {
    /// Runs every statement in `sql`; `false` if one of them failed.
    fn statement(&mut self, sql: &str) -> bool;
    /// Runs the first statement of `sql` and renders its rows with `types` (one of `T`, `I`, `R` per
    /// column); `None` if it could not be prepared or has another number of columns.
    fn query(&mut self, sql: &str, types: &str) -> Option<Vec<String>>;
}

/// Outcome of one script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileResult {
    /// Records evaluated (`statement` and `query`).
    pub commands: usize,
    /// Records skipped by `skipif`/`onlyif`.
    pub skipped: usize,
    /// Errors, counted as upstream does (one per wrong line, one per failed record).
    pub errors: usize,
    /// Records with at least one error.
    pub failed_records: usize,
    /// The first error messages (`file:line: message`).
    pub messages: Vec<String>,
    /// Whether a `halt` record ended the script.
    pub halted: bool,
}

/// The script reader: `nextLine`, `nextIsBlank`, `findStartOfNextRecord` and `tokenizeLine` of upstream.
struct Script<'a> {
    raw: Vec<&'a str>,
    /// Whether each raw line ended with a newline.
    terminated: Vec<bool>,
    next: usize,
    line: String,
    nline: usize,
    eof: bool,
    started: bool,
    tokens: [String; 4],
    start_line: usize,
}

impl<'a> Script<'a> {
    fn new(text: &'a str) -> Self {
        let mut raw: Vec<&str> = text.split('\n').collect();
        let mut terminated = vec![true; raw.len()];
        if text.ends_with('\n') {
            raw.pop();
            terminated.pop();
        } else if let Some(t) = terminated.last_mut() {
            *t = false;
        }
        if text.is_empty() {
            raw.clear();
            terminated.clear();
        }
        Script {
            raw,
            terminated,
            next: 0,
            line: String::new(),
            nline: 0,
            eof: false,
            started: false,
            tokens: Default::default(),
            start_line: 0,
        }
    }

    fn next_line(&mut self) -> bool {
        loop {
            if self.next >= self.raw.len() {
                self.eof = true;
                self.line.clear();
                return false;
            }
            let mut l = self.raw[self.next];
            self.next += 1;
            self.nline += 1;
            if let Some(s) = l.strip_suffix('\r') {
                l = s;
            }
            self.line = if l.bytes().all(|b| b.is_ascii_whitespace() || b == 0x0b) {
                String::new()
            } else {
                l.to_string()
            };
            if !self.line.starts_with('#') {
                return true;
            }
        }
    }

    fn next_is_blank(&self) -> bool {
        if self.next >= self.raw.len() {
            return true;
        }
        let l = self.raw[self.next];
        l.bytes().all(|b| b.is_ascii_whitespace() || b == 0x0b) && self.terminated[self.next]
    }

    fn find_start_of_next_record(&mut self) -> bool {
        if self.started {
            while !self.line.is_empty() && !self.eof {
                self.next_line();
            }
        } else {
            self.started = true;
            self.next_line();
        }
        while self.line.is_empty() && !self.eof {
            self.next_line();
        }
        !self.eof
    }

    fn tokenize(&mut self) {
        self.start_line = self.nline;
        let mut it = self.line.split_ascii_whitespace();
        for t in self.tokens.iter_mut() {
            *t = it.next().unwrap_or("").to_string();
        }
    }
}

/// Runs one script on `engine` in verify mode with the engine label `label` (`sqlite` for Mica).
pub fn run_script<E: SltEngine>(
    engine: &mut E,
    name: &str,
    text: &str,
    label: &str,
    max_messages: usize,
) -> FileResult {
    let mut s = Script::new(text);
    let mut r = FileResult::default();
    // sqllogictest.c:38 DEFAULT_HASH_THRESHOLD; a `hash-threshold` record changes it for the rest of the file.
    let mut hash_threshold = 8usize;
    let mut labels: HashMap<String, String> = HashMap::new();
    let note = |r: &mut FileResult, line: usize, msg: String| {
        r.errors += 1;
        if r.messages.len() < max_messages {
            r.messages.push(format!("{name}:{line}: {msg}"));
        }
    };
    while s.find_start_of_next_record() {
        s.tokenize();
        let mut skip = false;
        while s.tokens[0] == "skipif" || s.tokens[0] == "onlyif" {
            let matched = s.tokens[1].eq_ignore_ascii_case(label);
            if s.tokens[0] == "skipif" {
                skip |= matched;
            } else {
                skip |= !matched;
            }
            s.next_line();
            s.tokenize();
        }
        if skip {
            r.skipped += 1;
            if s.tokens[0] != "query" || s.tokens[3].is_empty() {
                continue;
            }
            // A skipped query with a label still records the label's hash (verify mode).
            while !s.next_is_blank() && s.next_line() && s.line != "----" {}
            if s.line == "----" {
                s.next_line();
            }
            if s.line.is_empty() {
                continue;
            }
            let hash = match parse_hash_line(&s.line) {
                Some(h) => h,
                None => {
                    let mut h = Md5::new();
                    h.update(s.line.as_bytes());
                    h.update(b"\n");
                    while !s.next_is_blank() && s.next_line() {
                        h.update(s.line.as_bytes());
                        h.update(b"\n");
                    }
                    h.hex()
                }
            };
            let key: String = s.tokens[3].chars().take(20).collect();
            if labels.get(&key).is_some_and(|prev| *prev != hash) {
                note(
                    &mut r,
                    s.start_line,
                    format!("labeled result [{key}] does not agree with previous values"),
                );
                r.failed_records += 1;
            } else {
                labels.entry(key).or_insert(hash);
            }
            continue;
        }
        let errors_before = r.errors;
        match s.tokens[0].as_str() {
            "statement" => {
                let mut sql = String::new();
                while s.next_line() && !s.line.is_empty() {
                    if !sql.is_empty() {
                        sql.push('\n');
                    }
                    sql.push_str(&s.line);
                }
                let ok = engine.statement(&sql);
                r.commands += 1;
                match s.tokens[1].as_str() {
                    "ok" if !ok => note(&mut r, s.start_line, "statement error".into()),
                    "error" if ok => note(&mut r, s.start_line, "statement error".into()),
                    "ok" | "error" => {}
                    _ => note(
                        &mut r,
                        s.start_line,
                        "statement argument should be 'ok' or 'error'".into(),
                    ),
                }
            }
            "query" => {
                let types = s.tokens[1].clone();
                if types.is_empty() || !types.bytes().all(|c| matches!(c, b'T' | b'I' | b'R')) {
                    note(&mut r, s.start_line, format!("bad type string '{types}'"));
                    r.failed_records += 1;
                    if types.is_empty() {
                        break;
                    }
                    continue;
                }
                let mut sql = String::new();
                while !s.next_is_blank() && s.next_line() && !s.line.is_empty() && s.line != "----"
                {
                    if !sql.is_empty() {
                        sql.push('\n');
                    }
                    sql.push_str(&s.line);
                }
                r.commands += 1;
                let Some(mut values) = engine.query(&sql, &types) else {
                    note(&mut r, s.start_line, "query failed".into());
                    r.failed_records += 1;
                    continue;
                };
                match s.tokens[2].as_str() {
                    "" | "nosort" => {}
                    "rowsort" => sort_rows(&mut values, types.len()),
                    "valuesort" => values.sort(),
                    other => note(
                        &mut r,
                        s.start_line,
                        format!("unknown sort method: '{other}'"),
                    ),
                }
                let label_key: String = s.tokens[3].chars().take(20).collect();
                let hashing =
                    !label_key.is_empty() || (hash_threshold > 0 && values.len() > hash_threshold);
                let mut hash_line = String::new();
                if hashing {
                    let mut h = Md5::new();
                    for v in &values {
                        h.update(v.as_bytes());
                        h.update(b"\n");
                    }
                    let digest = h.hex();
                    hash_line = format!("{} values hashing to {digest}", values.len());
                    if !label_key.is_empty() {
                        if labels.get(&label_key).is_some_and(|prev| *prev != digest) {
                            note(
                                &mut r,
                                s.start_line,
                                format!(
                                    "labeled result [{label_key}] does not agree with previous values"
                                ),
                            );
                        } else {
                            labels.entry(label_key).or_insert(digest);
                        }
                    }
                }
                if s.line == "----" {
                    s.next_line();
                }
                if hash_threshold == 0 || values.len() <= hash_threshold {
                    let mut i = 0;
                    while i < values.len() && !s.line.is_empty() {
                        if s.line != values[i] {
                            note(
                                &mut r,
                                s.nline,
                                format!("wrong result - expected [{}] got [{}]", s.line, values[i]),
                            );
                        }
                        s.next_line();
                        i += 1;
                    }
                    if i < values.len() {
                        note(
                            &mut r,
                            s.nline,
                            format!("too many result rows - expected {i} got {}", values.len()),
                        );
                    } else if !s.line.is_empty() {
                        loop {
                            s.next_line();
                            i += 1;
                            if s.line.is_empty() {
                                break;
                            }
                        }
                        note(
                            &mut r,
                            s.nline,
                            format!("too few result rows - expected {i} got {}", values.len()),
                        );
                    }
                } else if s.line != hash_line {
                    note(
                        &mut r,
                        s.nline,
                        format!(
                            "wrong result hash - expected [{}] got [{hash_line}]",
                            s.line
                        ),
                    );
                }
            }
            "hash-threshold" => {
                hash_threshold = s.tokens[1].parse().unwrap_or(0);
            }
            "halt" => {
                r.halted = true;
                break;
            }
            other => {
                note(
                    &mut r,
                    s.start_line,
                    format!("unknown record type: '{other}'"),
                );
                r.failed_records += 1;
                break;
            }
        }
        if r.errors > errors_before {
            r.failed_records += 1;
        }
    }
    r
}

fn parse_hash_line(line: &str) -> Option<String> {
    let mut it = line.split_ascii_whitespace();
    it.next()?.parse::<u64>().ok()?;
    (it.next()? == "values" && it.next()? == "hashing" && it.next()? == "to").then_some(())?;
    Some(it.next()?.chars().take(32).collect())
}

fn sort_rows(values: &mut Vec<String>, ncol: usize) {
    if ncol == 0 {
        return;
    }
    let mut rows: Vec<Vec<String>> = values.chunks(ncol).map(<[String]>::to_vec).collect();
    rows.sort();
    *values = rows.into_iter().flatten().collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake engine: `statement` fails on SQL containing "bad"; `query` returns fixed values.
    struct Fake(Vec<String>);

    impl SltEngine for Fake {
        fn statement(&mut self, sql: &str) -> bool {
            !sql.contains("bad")
        }
        fn query(&mut self, _sql: &str, _types: &str) -> Option<Vec<String>> {
            Some(self.0.clone())
        }
    }

    #[test]
    fn statements_queries_and_sorting() {
        let script = "# comment\nstatement ok\nCREATE TABLE t(x)\n\nstatement error\nbad sql\n\nquery I rowsort\nSELECT x FROM t\n----\n1\n2\n\nskipif sqlite\nquery I nosort\nSELECT 1\n----\n9\n";
        let r = run_script(
            &mut Fake(vec!["2".into(), "1".into()]),
            "t",
            script,
            "sqlite",
            10,
        );
        assert_eq!(
            (r.commands, r.skipped, r.errors),
            (3, 1, 0),
            "{:?}",
            r.messages
        );
    }

    #[test]
    fn wrong_values_and_hashes() {
        let script = "query I nosort\nSELECT 1\n----\n1\n2\n\nhash-threshold 1\n\nquery I nosort\nSELECT 1\n----\n2 values hashing to 0\n";
        let r = run_script(
            &mut Fake(vec!["1".into(), "3".into()]),
            "t",
            script,
            "sqlite",
            10,
        );
        assert_eq!(r.errors, 2, "{:?}", r.messages);
        assert_eq!(r.failed_records, 2);
    }

    #[test]
    fn hash_of_values_matches_upstream_format() {
        // md5("1\n2\n") as sqllogictest computes it.
        let mut h = Md5::new();
        h.update(b"1\n2\n");
        let digest = h.hex();
        let script = format!(
            "hash-threshold 1\n\nquery I nosort\nSELECT 1\n----\n2 values hashing to {digest}\n"
        );
        let r = run_script(
            &mut Fake(vec!["1".into(), "2".into()]),
            "t",
            &script,
            "sqlite",
            10,
        );
        assert_eq!(r.errors, 0, "{:?}", r.messages);
    }

    #[test]
    fn default_hash_threshold_is_eight() {
        // Nine values are hashed without a `hash-threshold` record (sqllogictest.c:38), eight are not.
        let values: Vec<String> = (1..=9).map(|i| i.to_string()).collect();
        let mut h = Md5::new();
        for v in &values {
            h.update(v.as_bytes());
            h.update(b"\n");
        }
        let script = format!(
            "query I nosort\nSELECT 1\n----\n9 values hashing to {}\n",
            h.hex()
        );
        let r = run_script(&mut Fake(values.clone()), "t", &script, "sqlite", 10);
        assert_eq!(r.errors, 0, "{:?}", r.messages);
        let script = format!(
            "query I nosort\nSELECT 1\n----\n{}\n",
            values[..8].join("\n")
        );
        let r = run_script(&mut Fake(values[..8].to_vec()), "t", &script, "sqlite", 10);
        assert_eq!(r.errors, 0, "{:?}", r.messages);
    }

    #[test]
    fn halt_and_onlyif() {
        let script = "onlyif mssql\nhalt\n\nonlyif sqlite\nhalt\n\nstatement ok\nSELECT 1\n";
        let r = run_script(&mut Fake(vec![]), "t", script, "sqlite", 10);
        assert!(r.halted);
        assert_eq!((r.commands, r.skipped), (0, 1));
    }
}
