use std::cmp::Ordering;

/// Built-in collating sequences (SQLite datatype3 §7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Collation {
    /// memcmp() order.
    #[default]
    Binary,
    /// Like BINARY, but the 26 upper-case ASCII letters fold to lower case. Non-ASCII bytes are
    /// compared unchanged (SQLite does not case-fold Unicode). As in SQLite's
    /// `sqlite3StrNICmp` (sqlite3.c:34965), folding stops at the first position where both values
    /// hold a NUL byte; the shorter value then sorts first.
    NoCase,
    /// Like BINARY, but trailing U+0020 spaces are ignored (only spaces, not other whitespace).
    RTrim,
}

impl Collation {
    /// Collation by name, ASCII case-insensitive; `None` for unknown names.
    pub fn from_name(name: &str) -> Option<Collation> {
        match name.to_ascii_uppercase().as_str() {
            "BINARY" => Some(Collation::Binary),
            "NOCASE" => Some(Collation::NoCase),
            "RTRIM" => Some(Collation::RTrim),
            _ => None,
        }
    }

    /// Compares two TEXT values under this collating sequence.
    pub fn compare(self, a: &[u8], b: &[u8]) -> Ordering {
        match self {
            Collation::Binary => a.cmp(b),
            Collation::NoCase => nocase(a, b),
            Collation::RTrim => trim_trailing_spaces(a).cmp(trim_trailing_spaces(b)),
        }
    }
}

/// `nocaseCollatingFunc`: case-folded comparison of the common prefix that stops at a NUL in the
/// first value, then the length difference.
fn nocase(a: &[u8], b: &[u8]) -> Ordering {
    for (&x, &y) in a.iter().zip(b) {
        if x == 0 {
            // SQLite returns UpperToLower[0] - UpperToLower[y]; a shared NUL ends the comparison.
            if y != 0 {
                return Ordering::Less;
            }
            break;
        }
        match x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase()) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    a.len().cmp(&b.len())
}

fn trim_trailing_spaces(s: &[u8]) -> &[u8] {
    let end = s.iter().rposition(|&c| c != b' ').map_or(0, |i| i + 1);
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::Collation;
    use std::cmp::Ordering;

    #[test]
    fn nocase_folds_ascii_only() {
        assert_eq!(Collation::NoCase.compare(b"ABC", b"abc"), Ordering::Equal);
        assert_ne!(
            Collation::NoCase.compare("Æ".as_bytes(), "æ".as_bytes()),
            Ordering::Equal
        );
    }

    #[test]
    fn nocase_stops_at_shared_nul() {
        // Values checked against O2 (`SELECT x'61006100' = ... COLLATE NOCASE` style probes).
        assert_eq!(Collation::NoCase.compare(b"a\0a", b"a\0b"), Ordering::Equal);
        assert_eq!(Collation::NoCase.compare(b"A\0z", b"a\0b"), Ordering::Equal);
        assert_eq!(Collation::NoCase.compare(b"a\0b", b"a\0zz"), Ordering::Less);
        assert_eq!(Collation::NoCase.compare(b"a\0", b"aa"), Ordering::Less);
        assert_eq!(Collation::NoCase.compare(b"aa", b"a\0"), Ordering::Greater);
        assert_eq!(Collation::NoCase.compare(b"ab", b"AB\0"), Ordering::Less);
        assert_eq!(Collation::Binary.compare(b"a\0a", b"a\0b"), Ordering::Less);
    }

    #[test]
    fn rtrim_ignores_only_trailing_spaces() {
        assert_eq!(Collation::RTrim.compare(b"a  ", b"a"), Ordering::Equal);
        assert_ne!(Collation::RTrim.compare(b"a\t", b"a"), Ordering::Equal);
        assert_ne!(Collation::RTrim.compare(b" a", b"a"), Ordering::Equal);
    }
}
