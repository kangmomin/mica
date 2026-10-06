//! Byte tokenizer following sqlite3GetToken (sqlite3.c:177129–177425).
use crate::ast::{QuoteStyle, Span};
use mica_types::{Error, Result, ResultCode};

/// Token family. `text` retains the original spelling, including delimiters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Word,
    Identifier(QuoteStyle),
    String,
    Blob,
    Integer,
    Real,
    Parameter,
    Symbol,
    Eof,
}
/// Owned token with a half-open source range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub text: String,
    pub span: Span,
}
impl Token {
    /// Whether this is an unquoted keyword or punctuation with the given spelling.
    pub fn is(&self, s: &str) -> bool {
        matches!(self.kind, TokenKind::Word | TokenKind::Symbol)
            && (self.text.eq_ignore_ascii_case(s) || (s == "=" && self.text == "=="))
    }
    /// Decoded contents of a quoted token, otherwise its original spelling.
    pub fn dequoted(&self) -> String {
        match self.kind {
            TokenKind::String | TokenKind::Identifier(_) => {
                let b = self.text.as_bytes();
                let end = b.len().saturating_sub(1);
                let inner = self.text.get(1..end).unwrap_or_default();
                if b.first() == Some(&b'[') {
                    inner.into()
                } else {
                    let quote = b.first().copied().unwrap_or(b'"') as char;
                    inner.replace(&format!("{quote}{quote}"), &quote.to_string())
                }
            }
            _ => self.text.clone(),
        }
    }
}

/// Lazy tokenizer. Not reading beyond a statement terminator is essential for
/// sqlite3_prepare_v2-compatible tail handling.
pub struct Lexer<'a> {
    sql: &'a str,
    position: usize,
}
impl<'a> Lexer<'a> {
    /// Tokenize from the beginning.
    pub fn new(sql: &'a str) -> Self {
        Self { sql, position: 0 }
    }
    pub(crate) fn at(sql: &'a str, position: usize) -> Self {
        Self { sql, position }
    }
    /// Next non-whitespace/comment token. EOF is stable, including at a NUL byte.
    pub fn next_token(&mut self) -> Result<Token> {
        let bytes = self.sql.as_bytes();
        let mut p = self.position;
        loop {
            let c = bytes.get(p).copied().unwrap_or(0);
            if c == 0 {
                self.position = p;
                return Ok(Token {
                    kind: TokenKind::Eof,
                    text: String::new(),
                    span: Span { start: p, end: p },
                });
            }
            if c.is_ascii_whitespace() {
                p += 1;
                continue;
            }
            if bytes.get(p..p.saturating_add(3)) == Some(&[0xef, 0xbb, 0xbf]) {
                p += 3;
                continue;
            }
            if c == b'-' && bytes.get(p + 1) == Some(&b'-') {
                p += 2;
                while bytes.get(p).is_some_and(|&b| b != 0 && b != b'\n') {
                    p += 1;
                }
                continue;
            }
            // A bare /* at EOF is slash, star; /*x is an unterminated comment.
            if c == b'/'
                && bytes.get(p + 1) == Some(&b'*')
                && bytes.get(p + 2).is_some_and(|&b| b != 0)
            {
                p += 2;
                while bytes.get(p).is_some_and(|&b| b != 0) {
                    if bytes.get(p..p + 2) == Some(b"*/") {
                        p += 2;
                        break;
                    }
                    p += 1;
                }
                continue;
            }
            break;
        }
        let start = p;
        let c = bytes[p];
        p += 1;
        let mut kind = TokenKind::Symbol;
        let mut valid = true;
        match c {
            b'\'' | b'"' | b'`' | b'[' => {
                let close = if c == b'[' { b']' } else { c };
                valid = false;
                while let Some(&b) = bytes.get(p) {
                    if b == 0 {
                        break;
                    }
                    p += 1;
                    if b == close {
                        if c != b'[' && bytes.get(p) == Some(&close) {
                            p += 1;
                        } else {
                            valid = true;
                            break;
                        }
                    }
                }
                kind = match c {
                    b'\'' => TokenKind::String,
                    b'"' => TokenKind::Identifier(QuoteStyle::Double),
                    b'`' => TokenKind::Identifier(QuoteStyle::Backtick),
                    _ => TokenKind::Identifier(QuoteStyle::Bracket),
                };
            }
            b'x' | b'X' if bytes.get(p) == Some(&b'\'') => {
                p += 1;
                let body = p;
                while bytes.get(p).is_some_and(u8::is_ascii_hexdigit) {
                    p += 1;
                }
                valid = bytes.get(p) == Some(&b'\'') && (p - body).is_multiple_of(2);
                while bytes.get(p).is_some_and(|&b| b != b'\'' && b != 0) {
                    p += 1;
                }
                if bytes.get(p) == Some(&b'\'') {
                    p += 1;
                }
                kind = TokenKind::Blob;
            }
            b'0'..=b'9' | b'.' if c != b'.' || bytes.get(p).is_some_and(u8::is_ascii_digit) => {
                kind = TokenKind::Integer;
                if c == b'0'
                    && matches!(bytes.get(p), Some(b'x' | b'X'))
                    && bytes.get(p + 1).is_some_and(u8::is_ascii_hexdigit)
                {
                    p += 2;
                    while bytes.get(p).is_some_and(u8::is_ascii_hexdigit) {
                        p += 1;
                    }
                } else {
                    p = start;
                    while bytes.get(p).is_some_and(u8::is_ascii_digit) {
                        p += 1;
                    }
                    if bytes.get(p) == Some(&b'.') {
                        kind = TokenKind::Real;
                        p += 1;
                        while bytes.get(p).is_some_and(u8::is_ascii_digit) {
                            p += 1;
                        }
                    }
                    if matches!(bytes.get(p), Some(b'e' | b'E'))
                        && (bytes.get(p + 1).is_some_and(u8::is_ascii_digit)
                            || (matches!(bytes.get(p + 1), Some(b'+' | b'-'))
                                && bytes.get(p + 2).is_some_and(u8::is_ascii_digit)))
                    {
                        kind = TokenKind::Real;
                        p += 1;
                        if matches!(bytes.get(p), Some(b'+' | b'-')) {
                            p += 1;
                        }
                        while bytes.get(p).is_some_and(u8::is_ascii_digit) {
                            p += 1;
                        }
                    }
                    while bytes.get(p).is_some_and(|&b| identifier_byte(b)) {
                        valid = false;
                        p += 1;
                    }
                }
            }
            b'?' => {
                kind = TokenKind::Parameter;
                while bytes.get(p).is_some_and(u8::is_ascii_digit) {
                    p += 1;
                }
            }
            b':' | b'@' | b'$' | b'#' => {
                kind = TokenKind::Parameter;
                let mut n = 0;
                while let Some(&b) = bytes.get(p) {
                    if identifier_byte(b) {
                        n += 1;
                        p += 1;
                    } else if b == b':' && bytes.get(p + 1) == Some(&b':') {
                        p += 2;
                    } else if b == b'(' && n > 0 {
                        p += 1;
                        while bytes
                            .get(p)
                            .is_some_and(|&b| b != 0 && !b.is_ascii_whitespace() && b != b')')
                        {
                            p += 1;
                        }
                        if bytes.get(p) == Some(&b')') {
                            p += 1;
                        } else {
                            valid = false;
                        }
                        break;
                    } else {
                        break;
                    }
                }
                valid &= n > 0;
            }
            b'=' | b'!' | b'<' | b'>' | b'|' | b'-' => {
                if (bytes.get(p) == Some(&b'=') && matches!(c, b'=' | b'!' | b'<' | b'>'))
                    || (c == b'<' && matches!(bytes.get(p), Some(b'<' | b'>')))
                    || (c == b'>' && bytes.get(p) == Some(&b'>'))
                    || (c == b'|' && bytes.get(p) == Some(&b'|'))
                {
                    p += 1;
                } else if c == b'-' && bytes.get(p) == Some(&b'>') {
                    p += 1;
                    if bytes.get(p) == Some(&b'>') {
                        p += 1;
                    }
                } else if c == b'!' {
                    valid = false;
                }
            }
            b'(' | b')' | b';' | b'+' | b'*' | b'/' | b'%' | b',' | b'&' | b'~' | b'.' => {}
            _ if identifier_byte(c) && !c.is_ascii_digit() => {
                kind = TokenKind::Word;
                while bytes.get(p).is_some_and(|&b| identifier_byte(b)) {
                    p += 1;
                }
            }
            _ => valid = false,
        }
        self.position = p;
        let text = self.sql.get(start..p).unwrap_or_default().to_owned();
        if !valid {
            return Err(Error::new(
                ResultCode::Error,
                format!("unrecognized token: \"{text}\""),
            ));
        }
        Ok(Token {
            kind,
            text,
            span: Span { start, end: p },
        })
    }
}

/// Tokenize the whole input, excluding its final EOF token.
pub fn tokenize(sql: &str) -> Result<Vec<Token>> {
    let mut lexer = Lexer::new(sql);
    let mut tokens = Vec::new();
    loop {
        let token = lexer.next_token()?;
        if token.kind == TokenKind::Eof {
            return Ok(tokens);
        }
        tokens.push(token);
    }
}

pub(crate) fn identifier_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// SQLite 3.45.1 keyword set, used for catalog identifier quoting as well as parsing.
pub fn is_keyword(s: &str) -> bool {
    contains(KEYWORDS, s)
}

pub(crate) fn fallback(s: &str) -> bool {
    // yyFallback, sqlite3.c:172130. OVER/FILTER/WINDOW become ID unless their
    // contextual syntax activates a window clause (sqlite3.c:177073).
    contains(FALLBACK, s)
}

// Both lists are sorted for binary search (checked by `keyword_lists_are_sorted`).
const KEYWORDS: &[&str] = &[
    "ABORT",
    "ACTION",
    "ADD",
    "AFTER",
    "ALL",
    "ALTER",
    "ALWAYS",
    "ANALYZE",
    "AND",
    "AS",
    "ASC",
    "ATTACH",
    "AUTOINCREMENT",
    "BEFORE",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CASCADE",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "COMMIT",
    "CONFLICT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "DATABASE",
    "DEFAULT",
    "DEFERRABLE",
    "DEFERRED",
    "DELETE",
    "DESC",
    "DETACH",
    "DISTINCT",
    "DO",
    "DROP",
    "EACH",
    "ELSE",
    "END",
    "ESCAPE",
    "EXCEPT",
    "EXCLUDE",
    "EXCLUSIVE",
    "EXISTS",
    "EXPLAIN",
    "FAIL",
    "FILTER",
    "FIRST",
    "FOLLOWING",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "GENERATED",
    "GLOB",
    "GROUP",
    "GROUPS",
    "HAVING",
    "IF",
    "IGNORE",
    "IMMEDIATE",
    "IN",
    "INDEX",
    "INDEXED",
    "INITIALLY",
    "INNER",
    "INSERT",
    "INSTEAD",
    "INTERSECT",
    "INTO",
    "IS",
    "ISNULL",
    "JOIN",
    "KEY",
    "LAST",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MATCH",
    "MATERIALIZED",
    "NATURAL",
    "NO",
    "NOT",
    "NOTHING",
    "NOTNULL",
    "NULL",
    "NULLS",
    "OF",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OTHERS",
    "OUTER",
    "OVER",
    "PARTITION",
    "PLAN",
    "PRAGMA",
    "PRECEDING",
    "PRIMARY",
    "QUERY",
    "RAISE",
    "RANGE",
    "RECURSIVE",
    "REFERENCES",
    "REGEXP",
    "REINDEX",
    "RELEASE",
    "RENAME",
    "REPLACE",
    "RESTRICT",
    "RETURNING",
    "RIGHT",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "SELECT",
    "SET",
    "TABLE",
    "TEMP",
    "TEMPORARY",
    "THEN",
    "TIES",
    "TO",
    "TRANSACTION",
    "TRIGGER",
    "UNBOUNDED",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VACUUM",
    "VALUES",
    "VIEW",
    "VIRTUAL",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
    "WITHOUT",
];
const FALLBACK: &[&str] = &[
    "ABORT",
    "ACTION",
    "AFTER",
    "ALWAYS",
    "ANALYZE",
    "ASC",
    "ATTACH",
    "BEFORE",
    "BEGIN",
    "BY",
    "CASCADE",
    "CAST",
    "COLUMN",
    "CONFLICT",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "DATABASE",
    "DEFERRED",
    "DESC",
    "DETACH",
    "DO",
    "EACH",
    "END",
    "EXCLUDE",
    "EXCLUSIVE",
    "EXPLAIN",
    "FAIL",
    "FILTER",
    "FIRST",
    "FOLLOWING",
    "FOR",
    "GENERATED",
    "GLOB",
    "GROUPS",
    "IF",
    "IGNORE",
    "IMMEDIATE",
    "INITIALLY",
    "INSTEAD",
    "KEY",
    "LAST",
    "LIKE",
    "MATCH",
    "MATERIALIZED",
    "NO",
    "NULLS",
    "OF",
    "OFFSET",
    "OTHERS",
    "OVER",
    "PARTITION",
    "PLAN",
    "PRAGMA",
    "PRECEDING",
    "QUERY",
    "RAISE",
    "RANGE",
    "RECURSIVE",
    "REGEXP",
    "REINDEX",
    "RELEASE",
    "RENAME",
    "REPLACE",
    "RESTRICT",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "TEMP",
    "TEMPORARY",
    "TIES",
    "TRIGGER",
    "UNBOUNDED",
    "VACUUM",
    "VIEW",
    "VIRTUAL",
    "WINDOW",
    "WITH",
    "WITHOUT",
];

/// ASCII case-insensitive membership; keywords are ASCII and at most 17 bytes long.
fn contains(words: &[&str], s: &str) -> bool {
    let mut upper = [0u8; 17];
    let Some(upper) = upper.get_mut(..s.len()) else {
        return false;
    };
    for (u, b) in upper.iter_mut().zip(s.bytes()) {
        *u = b.to_ascii_uppercase();
    }
    words.binary_search_by(|w| w.as_bytes().cmp(upper)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyword_lists_are_sorted() {
        for words in [KEYWORDS, FALLBACK] {
            assert!(words.windows(2).all(|w| w[0] < w[1]));
            assert!(
                words.iter().all(
                    |w| w.len() <= 17 && w.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
                )
            );
        }
        assert!(is_keyword("select") && is_keyword("Current_Timestamp") && !is_keyword("selects"));
        assert!(
            !is_keyword("")
                && !is_keyword("s\u{e9}lect")
                && fallback("Window")
                && !fallback("SELECT")
        );
    }
    #[test]
    fn token_families_and_comments() {
        let tokens=tokenize("\u{feff}--a\n 'a''b' \"c\" [d] `e``f` x'ff00' 0xff 1. .5 1e-3 ? ?23 :a @b $a::b(c) /*unterminated").unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
            vec![
                "'a''b'", "\"c\"", "[d]", "`e``f`", "x'ff00'", "0xff", "1.", ".5", "1e-3", "?",
                "?23", ":a", "@b", "$a::b(c)"
            ]
        );
        assert_eq!(tokens[0].dequoted(), "a'b");
        assert_eq!(tokens[3].dequoted(), "e`f");
        assert_eq!(tokenize("/*").unwrap().len(), 2);
        for sql in [
            "X'1'", "X'xy'", "'abc", "[abc", "1e", "1.2foo", ":", "$a(x y)",
        ] {
            assert!(tokenize(sql).is_err(), "{sql}");
        }
    }
}
