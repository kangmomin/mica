//! Recursive-descent statements and a precedence-climbing expression parser.
use crate::{
    ast::*,
    lexer::{Lexer, Token, TokenKind, fallback, is_keyword},
};
use mica_types::{Error, Result, ResultCode};

mod ddl;
mod dml;
mod expr;
mod select;

const MAX_DEPTH: usize = 1000;
const MAX_NESTING: usize = 100;

/// Parse the first nonempty statement, returning the byte offset immediately
/// after its semicolon (or EOF). Leading empty statements/comments are skipped.
/// No token after that terminator is read. None means only comments/whitespace/
/// empty statements remain. As in SQLite, NUL terminates the SQL input.
pub fn parse_one(sql: &str) -> Result<Option<(Stmt, usize)>> {
    parse_at(sql, 0)
}

/// Parse all statements, retaining byte spans relative to this entire input.
pub fn parse_all(sql: &str) -> Result<Vec<Stmt>> {
    let mut statements = Vec::new();
    let mut offset = 0;
    while let Some((statement, end)) = parse_at(sql, offset)? {
        statements.push(statement);
        if end <= offset {
            return Err(error("parser made no progress"));
        }
        offset = end;
    }
    Ok(statements)
}

fn parse_at(sql: &str, start: usize) -> Result<Option<(Stmt, usize)>> {
    parse_internal(sql, start, false).map(|(stmt, _)| stmt)
}

fn parse_internal(
    sql: &str,
    start: usize,
    schema: bool,
) -> Result<(Option<(Stmt, usize)>, SchemaFeatures)> {
    let mut parser = Parser {
        sql,
        lexer: Lexer::at(sql, start),
        tokens: Vec::new(),
        pos: 0,
        last_end: start,
        depth: 0,
        in_trigger: false,
        schema_loading: schema,
        features: SchemaFeatures::default(),
        join_error: None,
    };
    while parser.eat(";")? {}
    if parser.peek()?.kind == TokenKind::Eof {
        return Ok((None, parser.features));
    }
    let mut statement = parser.statement()?;
    let terminal = parser.peek()?;
    let consumed = if terminal.is(";") {
        parser.bump()?.span.end
    } else if terminal.kind == TokenKind::Eof {
        parser.check_join_error()?;
        terminal.span.end
    } else {
        if !schema
            && [
                "RETURNING",
                "ON",
                "OVER",
                "WINDOW",
                "STRICT",
                "WITHOUT",
                "AUTOINCREMENT",
            ]
            .iter()
            .any(|s| terminal.is(s))
        {
            return Err(unsupported(&terminal.text));
        }
        return Err(syntax(&terminal));
    };
    // View/index schema text may include comments/space before the terminator,
    // unlike CREATE TABLE and TRIGGER whose endpoints are explicit grammar tokens.
    if matches!(
        statement.kind,
        StmtKind::CreateIndex(_) | StmtKind::CreateView(_)
    ) && let Some(span) = &mut statement.schema_span
    {
        span.end = terminal.span.start;
        if matches!(statement.kind, StmtKind::CreateView(_)) {
            while span.end > span.start
                && sql
                    .as_bytes()
                    .get(span.end - 1)
                    .is_some_and(u8::is_ascii_whitespace)
            {
                span.end -= 1;
            }
        }
    }
    Ok((Some((statement, consumed)), parser.features))
}

impl Stmt {
    /// Parse stored CREATE SQL without making unsupported features executable.
    /// SQLite builds schema objects without generating their programs (sqlite3InitCallback,
    /// sqlite3.c:140773-140799). The returned capability flags require opaque catalog entries.
    pub fn parse_schema(sql: &str) -> Result<Option<(Self, SchemaFeatures)>> {
        let (statement, features) = parse_internal(sql, 0, true)?;
        Ok(statement.map(|(statement, _)| (statement, features)))
    }
}

fn error(s: impl Into<String>) -> Error {
    Error::new(ResultCode::Error, s)
}
fn unsupported(s: &str) -> Error {
    error(format!("unsupported syntax: {s}"))
}
fn syntax(token: &Token) -> Error {
    if token.kind == TokenKind::Eof {
        error("incomplete input")
    } else {
        error(format!("near \"{}\": syntax error", token.text))
    }
}

struct Parser<'a> {
    sql: &'a str,
    lexer: Lexer<'a>,
    tokens: Vec<Token>,
    pos: usize,
    last_end: usize,
    depth: usize,
    in_trigger: bool,
    schema_loading: bool,
    features: SchemaFeatures,
    /// A lone ON/USING and the position of the token after its FROM term (see `check_join_error`).
    join_error: Option<(usize, Error)>,
}
impl Parser<'_> {
    fn schema_extension(&mut self, feature: &str) -> Result<()> {
        if !self.schema_loading {
            return Err(unsupported(feature));
        }
        self.features
            .unsupported
            .get_or_insert_with(|| unsupported(feature).message);
        Ok(())
    }
    /// Borrows a lookahead token; keyword tests use it to avoid copying the token's text.
    fn token(&mut self, n: usize) -> Result<&Token> {
        while self.tokens.len() <= self.pos + n {
            self.tokens.push(self.lexer.next_token()?);
        }
        self.tokens
            .get(self.pos + n)
            .ok_or_else(|| error("incomplete input"))
    }
    fn peek_n(&mut self, n: usize) -> Result<Token> {
        self.token(n).cloned()
    }
    fn peek(&mut self) -> Result<Token> {
        self.peek_n(0)
    }
    fn at(&mut self, s: &str) -> Result<bool> {
        Ok(self.token(0)?.is(s))
    }
    fn bump(&mut self) -> Result<Token> {
        let token = self.peek()?;
        self.check_join_error()?;
        self.pos += 1;
        self.last_end = token.span.end;
        Ok(token)
    }
    fn eat(&mut self, s: &str) -> Result<bool> {
        let token = self.token(0)?;
        let (found, end) = (token.is(s), token.span.end);
        if found {
            self.check_join_error()?;
            self.pos += 1;
            self.last_end = end;
        }
        Ok(found)
    }
    /// sqlite3SrcListAppendFromTerm (sqlite3.c:125539-125543) rejects ON/USING on the first FROM
    /// term when SQLite's grammar reduces that term, which happens once the next token is one the
    /// grammar accepts after it; the error then ends the parse. Any other next token is a syntax
    /// error first, so the error waits until the parser accepts that token (or the end of input).
    fn check_join_error(&mut self) -> Result<()> {
        if self
            .join_error
            .as_ref()
            .is_some_and(|(pos, _)| *pos == self.pos)
            && let Some((_, error)) = self.join_error.take()
        {
            return Err(error);
        }
        Ok(())
    }
    fn expect(&mut self, s: &str) -> Result<Token> {
        if self.at(s)? {
            self.bump()
        } else {
            Err(syntax(self.token(0)?))
        }
    }
    fn enter(&mut self) -> Result<()> {
        if self.depth >= MAX_NESTING {
            return Err(error("parser stack overflow"));
        }
        self.depth += 1;
        Ok(())
    }
    fn is_name(token: &Token, strings: bool, joins: bool) -> bool {
        match token.kind {
            TokenKind::Identifier(_) => true,
            TokenKind::String => strings,
            TokenKind::Word => {
                !is_keyword(&token.text)
                    || fallback(&token.text)
                    || token.is("INDEXED")
                    || (joins
                        && [
                            "LEFT", "RIGHT", "FULL", "INNER", "OUTER", "CROSS", "NATURAL",
                        ]
                        .iter()
                        .any(|s| token.is(s)))
            }
            _ => false,
        }
    }
    fn name(&mut self) -> Result<Name> {
        let token = self.peek()?;
        if !Self::is_name(&token, true, true) {
            return Err(syntax(&token));
        }
        self.bump()?;
        Ok(Self::token_name(token))
    }
    fn token_name(token: Token) -> Name {
        Name {
            value: token.dequoted(),
            quote: match token.kind {
                TokenKind::Identifier(q) => q,
                TokenKind::String => QuoteStyle::Single,
                _ => QuoteStyle::Bare,
            },
            span: token.span,
        }
    }
    fn collation_name(&mut self) -> Result<Name> {
        let token = self.peek()?;
        // COLLATE takes ID|STRING, whereas object names also admit INDEXED/JOIN_KW.
        if !Self::is_name(&token, true, false) || token.is("INDEXED") {
            return Err(syntax(&token));
        }
        self.name()
    }
    fn qualified_name(&mut self) -> Result<QualifiedName> {
        let first = self.name()?;
        let start = first.span.start;
        let (schema, name) = if self.eat(".")? {
            (Some(first), self.name()?)
        } else {
            (None, first)
        };
        let span = Span {
            start,
            end: name.span.end,
        };
        Ok(QualifiedName { schema, name, span })
    }
    fn name_list(&mut self) -> Result<Vec<Name>> {
        let mut names = vec![self.name()?];
        while self.eat(",")? {
            names.push(self.name()?);
        }
        Ok(names)
    }
    fn optional_names(&mut self) -> Result<Vec<Name>> {
        if !self.eat("(")? {
            return Ok(Vec::new());
        }
        let names = self.name_list()?;
        self.expect(")")?;
        Ok(names)
    }
    fn if_not_exists(&mut self) -> Result<bool> {
        if self.eat("IF")? {
            self.expect("NOT")?;
            self.expect("EXISTS")?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn conflict(&mut self) -> Result<Conflict> {
        let token = self.bump()?;
        for (s, c) in [
            ("ROLLBACK", Conflict::Rollback),
            ("ABORT", Conflict::Abort),
            ("FAIL", Conflict::Fail),
            ("IGNORE", Conflict::Ignore),
            ("REPLACE", Conflict::Replace),
        ] {
            if token.is(s) {
                return Ok(c);
            }
        }
        Err(syntax(&token))
    }
    fn on_conflict(&mut self) -> Result<Option<Conflict>> {
        if self.eat("ON")? {
            self.expect("CONFLICT")?;
            Ok(Some(self.conflict()?))
        } else {
            Ok(None)
        }
    }
    fn or_conflict(&mut self) -> Result<Option<Conflict>> {
        if self.eat("OR")? {
            Ok(Some(self.conflict()?))
        } else {
            Ok(None)
        }
    }
    fn sort_order(&mut self) -> Result<Option<SortOrder>> {
        if self.eat("ASC")? {
            Ok(Some(SortOrder::Asc))
        } else if self.eat("DESC")? {
            Ok(Some(SortOrder::Desc))
        } else {
            Ok(None)
        }
    }
    fn optional_expr(&mut self, keyword: &str) -> Result<Option<Expr>> {
        if self.eat(keyword)? {
            Ok(Some(self.expr(0)?))
        } else {
            Ok(None)
        }
    }
    fn alias(&mut self, implicit: bool) -> Result<Option<Name>> {
        if self.in_trigger && !implicit && self.at("AS")? {
            return Err(syntax(self.token(0)?));
        }
        if self.eat("AS")? {
            return Ok(Some(self.name()?));
        }
        let t = self.peek()?;
        // JOIN_KW and INDEXED are not implicit aliases in Lemon's "as ::= ids".
        let window_clause =
            t.is("WINDOW") && Self::is_name(self.token(1)?, false, true) && self.token(2)?.is("AS");
        if implicit && Self::is_name(&t, true, false) && !t.is("INDEXED") && !window_clause {
            Ok(Some(self.name()?))
        } else {
            Ok(None)
        }
    }
    fn indexed(&mut self) -> Result<Option<Indexed>> {
        if self.eat("INDEXED")? {
            self.expect("BY")?;
            Ok(Some(Indexed::By(self.name()?)))
        } else if self.at("NOT")? && self.token(1)?.is("INDEXED") {
            self.bump()?;
            self.bump()?;
            Ok(Some(Indexed::NotIndexed))
        } else {
            Ok(None)
        }
    }
    fn statement(&mut self) -> Result<Stmt> {
        let start = self.token(0)?.span.start;
        let explain = if self.eat("EXPLAIN")? {
            if self.eat("QUERY")? {
                self.expect("PLAN")?;
                Some(Explain::QueryPlan)
            } else {
                Some(Explain::Bytecode)
            }
        } else {
            None
        };
        let mut schema_span = None;
        let token = self.peek()?;
        let kind = if token.is("SELECT") || token.is("VALUES") {
            StmtKind::Select(Box::new(self.select()?))
        } else if self.eat("CREATE")? {
            let (kind, span) = self.create()?;
            schema_span = Some(span);
            kind
        } else if self.eat("DROP")? {
            let t = self.bump()?;
            let object = if t.is("TABLE") {
                ObjectKind::Table
            } else if t.is("INDEX") {
                ObjectKind::Index
            } else if t.is("VIEW") {
                ObjectKind::View
            } else if t.is("TRIGGER") {
                ObjectKind::Trigger
            } else {
                return Err(syntax(&t));
            };
            let if_exists = if self.eat("IF")? {
                self.expect("EXISTS")?;
                true
            } else {
                false
            };
            StmtKind::Drop {
                object,
                name: self.qualified_name()?,
                if_exists,
            }
        } else if self.eat("REINDEX")? {
            let t = self.peek()?;
            StmtKind::Reindex(if Self::is_name(&t, true, true) {
                Some(self.qualified_name()?)
            } else {
                None
            })
        } else if token.is("INSERT") || token.is("REPLACE") {
            StmtKind::Insert(self.insert()?)
        } else if self.eat("UPDATE")? {
            StmtKind::Update(self.update()?)
        } else if self.eat("DELETE")? {
            StmtKind::Delete(self.delete()?)
        } else if self.eat("BEGIN")? {
            let mode = if self.eat("IMMEDIATE")? {
                TransactionMode::Immediate
            } else if self.eat("EXCLUSIVE")? {
                TransactionMode::Exclusive
            } else {
                self.eat("DEFERRED")?;
                TransactionMode::Deferred
            };
            self.transaction_tail()?;
            StmtKind::Begin(mode)
        } else if self.eat("COMMIT")? || self.eat("END")? {
            self.transaction_tail()?;
            StmtKind::Commit
        } else if self.eat("ROLLBACK")? {
            self.transaction_tail()?;
            if self.at("TO")? {
                return Err(unsupported("ROLLBACK TO"));
            }
            StmtKind::Rollback
        } else if self.eat("PRAGMA")? {
            StmtKind::Pragma(self.pragma()?)
        } else if [
            "WITH",
            "SAVEPOINT",
            "RELEASE",
            "ALTER",
            "ATTACH",
            "DETACH",
            "VACUUM",
            "ANALYZE",
        ]
        .iter()
        .any(|s| token.is(s))
        {
            return Err(unsupported(&token.text));
        } else {
            return Err(syntax(&token));
        };
        Ok(Stmt {
            kind,
            explain,
            span: Span {
                start,
                end: self.last_end,
            },
            schema_span,
        })
    }
    fn transaction_tail(&mut self) -> Result<()> {
        if self.eat("TRANSACTION")? {
            let token = self.peek()?;
            if Self::is_name(&token, true, true) && !token.is("TO") {
                self.name()?;
            }
        }
        Ok(())
    }
}
