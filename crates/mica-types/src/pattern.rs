//! LIKE and GLOB without recursive wildcard backtracking.
//! Character/range/escape semantics follow patternCompare (sqlite3.c:128574).
use crate::{Error, Result, ResultCode, utf8};

enum Atom {
    Any,
    One,
    Literal(u32),
    Set {
        ranges: Vec<(u32, u32)>,
        invert: bool,
    },
    Never,
}

/// SQLite LIKE with ASCII-only case folding. ESCAPE, when supplied, must
/// contain exactly one SQLite UTF-8 character. Strings stop at their first NUL.
pub fn like(pattern: &[u8], text: &[u8], escape: Option<&[u8]>) -> Result<bool> {
    if pattern.len() > 50000 {
        return Err(Error::new(
            ResultCode::Error,
            "LIKE or GLOB pattern too complex",
        ));
    }
    let escape = if let Some(bytes) = escape {
        let cs = utf8::chars(bytes);
        if cs.len() != 1 {
            return Err(Error::new(
                ResultCode::Error,
                "ESCAPE expression must be a single character",
            ));
        }
        cs.first().copied()
    } else {
        None
    };
    Ok(matches(
        &compile(pattern, false, escape),
        &utf8::chars(text),
        true,
    ))
}

/// SQLite GLOB (case-sensitive). An unterminated bracket set never matches.
/// The scalar wrapper enforces SQLite's 50,000-byte pattern limit.
pub fn glob(pattern: &[u8], text: &[u8]) -> bool {
    matches(&compile(pattern, true, None), &utf8::chars(text), false)
}

fn compile(pattern: &[u8], glob: bool, escape: Option<u32>) -> Vec<Atom> {
    let chars = utf8::chars(pattern);
    let mut p = 0;
    let mut out = Vec::new();
    while let Some(&c) = chars.get(p) {
        p += 1;
        if Some(c) == escape {
            out.push(chars.get(p).copied().map_or(Atom::Never, Atom::Literal));
            p += 1;
        } else if c == u32::from(if glob { b'*' } else { b'%' }) {
            if !matches!(out.last(), Some(Atom::Any)) {
                out.push(Atom::Any);
            }
        } else if c == u32::from(if glob { b'?' } else { b'_' }) {
            out.push(Atom::One);
        } else if glob && c == u32::from(b'[') {
            let invert = chars.get(p) == Some(&u32::from(b'^'));
            if invert {
                p += 1;
            }
            let mut ranges = Vec::new();
            let mut prior = 0;
            if chars.get(p) == Some(&u32::from(b']')) {
                ranges.push((93, 93));
                p += 1;
            }
            while let Some(&v) = chars.get(p) {
                if v == 93 {
                    break;
                }
                p += 1;
                if v == 45 && prior > 0 && chars.get(p).is_some_and(|&next| next != 93) {
                    if let Some(&end) = chars.get(p) {
                        ranges.push((prior, end));
                        p += 1;
                        prior = 0;
                    }
                } else {
                    ranges.push((v, v));
                    prior = v;
                }
            }
            if chars.get(p) == Some(&93) {
                p += 1;
                out.push(Atom::Set { ranges, invert });
            } else {
                out.push(Atom::Never);
            }
        } else {
            out.push(Atom::Literal(c));
        }
    }
    out
}

fn matches(atoms: &[Atom], text: &[u32], nocase: bool) -> bool {
    // One row of the wildcard automaton, O(pattern*text) time, O(pattern) memory.
    let mut row = vec![false; atoms.len() + 1];
    row[0] = true;
    for (i, a) in atoms.iter().enumerate() {
        if matches!(a, Atom::Any) {
            row[i + 1] = row[i];
        }
    }
    for &c in text {
        let mut prev = row[0];
        row[0] = false;
        for (i, a) in atoms.iter().enumerate() {
            let old = row[i + 1];
            row[i + 1] = match a {
                Atom::Any => old || row[i],
                Atom::One => prev,
                Atom::Literal(v) => {
                    prev && (*v == c
                        || (nocase
                            && *v < 128
                            && c < 128
                            && (*v as u8).eq_ignore_ascii_case(&(c as u8))))
                }
                Atom::Set { ranges, invert } => {
                    prev && (ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi) != *invert)
                }
                Atom::Never => false,
            };
            prev = old;
        }
    }
    row.last().copied().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escape_and_sets() {
        assert!(like(b"%%", b"%", Some(b"%")).unwrap());
        assert!(glob(b"[]a-]", b"]"));
        assert!(glob(b"[^]a-c]", b"d"));
        assert!(glob(b"*a*b", b"aaab"));
        assert!(!glob(b"*a", b"ab"));
    }
}
