use super::*;

impl Parser<'_> {
    pub(super) fn expr(&mut self, min: u8) -> Result<Expr> {
        self.enter()?;
        let result = self.expr_inner(min, false);
        self.depth -= 1;
        result
    }
    fn expr_inner(&mut self, min: u8, between_low: bool) -> Result<Expr> {
        let mut left = self.prefix()?;
        loop {
            let token = self.peek()?;
            if between_low && token.is("AND") {
                break;
            }
            if token.is("COLLATE") && 11 >= min {
                self.bump()?;
                let collation = self.collation_name()?;
                let span = Span {
                    start: left.span.start,
                    end: collation.span.end,
                };
                left = make(
                    ExprKind::Collate {
                        expr: Box::new(left),
                        collation,
                    },
                    span,
                )?;
                continue;
            }
            if 4 >= min
                && (token.is("ISNULL")
                    || token.is("NOTNULL")
                    || (token.is("NOT") && self.token(1)?.is("NULL")))
            {
                self.bump()?;
                let negated = !token.is("ISNULL");
                if token.is("NOT") {
                    self.bump()?;
                }
                let span = Span {
                    start: left.span.start,
                    end: self.last_end,
                };
                left = make(
                    ExprKind::IsNull {
                        expr: Box::new(left),
                        negated,
                    },
                    span,
                )?;
                continue;
            }
            let (negated, op_token) = if token.is("NOT") {
                let t = self.peek_n(1)?;
                if ["IN", "BETWEEN", "LIKE", "GLOB", "MATCH", "REGEXP"]
                    .iter()
                    .any(|s| t.is(s))
                {
                    (true, t)
                } else {
                    (false, token.clone())
                }
            } else {
                (false, token.clone())
            };
            if 4 >= min
                && ["IN", "BETWEEN", "LIKE", "GLOB", "MATCH", "REGEXP"]
                    .iter()
                    .any(|s| op_token.is(s))
            {
                if negated {
                    self.bump()?;
                }
                self.bump()?;
                left = self.special_infix(left, &op_token, negated)?;
                continue;
            }
            let Some((mut op, precedence)) = binary(&token) else {
                break;
            };
            if precedence < min {
                break;
            }
            self.bump()?;
            if token.is("IS") {
                let not = self.eat("NOT")?;
                if self.eat("DISTINCT")? {
                    self.expect("FROM")?;
                    op = if not { BinaryOp::Is } else { BinaryOp::IsNot };
                } else {
                    op = if not { BinaryOp::IsNot } else { BinaryOp::Is };
                }
            }
            let right = self.expr(precedence + 1)?;
            let span = Span {
                start: left.span.start,
                end: right.span.end,
            };
            let kind = if op == BinaryOp::And && (known_false(&left) || known_false(&right)) {
                // sqlite3ExprAnd, sqlite3.c:109471: folding an empty IN's
                // false literal through AND produces an integer-zero expression.
                ExprKind::Literal(Literal::Number("0".into()))
            } else {
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                }
            };
            left = make(kind, span)?;
        }
        Ok(left)
    }
    fn special_infix(&mut self, left: Expr, op_token: &Token, negated: bool) -> Result<Expr> {
        let start = left.span.start;
        let kind = if op_token.is("BETWEEN") {
            // Lemon's first BETWEEN operand is an unrestricted expr;
            // the separating AND closes it. The final operand uses
            // BETWEEN's ordinary left-associative precedence.
            self.enter()?;
            let low = self.expr_inner(0, true);
            self.depth -= 1;
            let low = low?;
            self.expect("AND")?;
            let high = self.expr(5)?;
            ExprKind::Between {
                expr: Box::new(left),
                low: Box::new(low),
                high: Box::new(high),
                negated,
            }
        } else if op_token.is("IN") {
            let set = if self.eat("(")? {
                if self.at("SELECT")?
                    || self.at("VALUES")?
                    || (self.schema_loading && self.at("WITH")?)
                {
                    let select = self.select()?;
                    self.expect(")")?;
                    InSet::Select(Box::new(select))
                } else {
                    let mut list = self.expr_list(true)?;
                    self.expect(")")?;
                    if let [element] = list.as_mut_slice() {
                        // parse.y, sqlite3.c:175462-175471: one element that is constant before name
                        // resolution makes `left == +element`; a subquery makes IN (SELECT ...).
                        let span = Span {
                            start,
                            end: self.last_end,
                        };
                        if parse_constant(element, false) && !matches!(left.kind, ExprKind::Row(_)) {
                            let element = list.remove(0);
                            let plus = make(
                                ExprKind::Unary {
                                    op: UnaryOp::Plus,
                                    expr: Box::new(element),
                                },
                                span,
                            )?;
                            let equal = ExprKind::Binary {
                                op: BinaryOp::Eq,
                                left: Box::new(left),
                                right: Box::new(plus),
                            };
                            let kind = if negated {
                                ExprKind::Unary {
                                    op: UnaryOp::Not,
                                    expr: Box::new(make(equal, span)?),
                                }
                            } else {
                                equal
                            };
                            return make(kind, span);
                        }
                        let mut item = &list[0];
                        while let ExprKind::Parenthesized(inner) = &item.kind {
                            item = inner;
                        }
                        if matches!(item.kind, ExprKind::Subquery(_)) {
                            let mut item = list.remove(0);
                            while let ExprKind::Parenthesized(inner) = item.kind {
                                item = *inner;
                            }
                            let ExprKind::Subquery(select) = item.kind else {
                                unreachable!("checked above")
                            };
                            InSet::Select(select)
                        } else {
                            InSet::List(list)
                        }
                    } else {
                        InSet::List(list)
                    }
                }
            } else {
                let table = self.qualified_name()?;
                if self.at("(")? {
                    self.schema_extension("table-valued functions")?;
                    self.bump()?;
                    self.expr_list(true)?;
                    self.expect(")")?;
                }
                InSet::Table(table)
            };
            if matches!(&set, InSet::List(list) if list.is_empty()) {
                // parse.y, sqlite3.c:175446-175460: discard the operand and
                // produce TK_TRUEFALSE, which also controls IS truth tests.
                ExprKind::Literal(Literal::Boolean(negated))
            } else {
                ExprKind::In {
                    expr: Box::new(left),
                    set,
                    negated,
                }
            }
        } else {
            let op = if op_token.is("LIKE") {
                PatternOp::Like
            } else if op_token.is("GLOB") {
                PatternOp::Glob
            } else if op_token.is("MATCH") {
                PatternOp::Match
            } else {
                PatternOp::Regexp
            };
            let pattern = self.expr(5)?;
            let escape = if self.eat("ESCAPE")? {
                Some(Box::new(self.expr(7)?))
            } else {
                None
            };
            ExprKind::Pattern {
                op,
                expr: Box::new(left),
                pattern: Box::new(pattern),
                escape,
                negated,
            }
        };
        make(
            kind,
            Span {
                start,
                end: self.last_end,
            },
        )
    }
    fn prefix(&mut self) -> Result<Expr> {
        let token = self.bump()?;
        let start = token.span.start;
        let kind = if token.is("+") || token.is("-") || token.is("~") || token.is("NOT") {
            self.unary_expr(&token)?
        } else if token.is("(") {
            self.parenthesized_expr()?
        } else if token.is("CASE") {
            self.case_expr()?
        } else if token.is("CAST") {
            self.cast_expr()?
        } else if token.is("EXISTS") {
            self.exists_expr()?
        } else if token.is("RAISE") {
            self.raise_expr()?
        } else if token.is("NULL") {
            ExprKind::Literal(Literal::Null)
        } else if ["CURRENT_TIME", "CURRENT_DATE", "CURRENT_TIMESTAMP"]
            .iter()
            .any(|s| token.is(s))
        {
            ExprKind::Literal(Literal::CurrentTime(token.text.to_ascii_uppercase()))
        } else {
            self.atom(token)?
        };
        make(
            kind,
            Span {
                start,
                end: self.last_end,
            },
        )
    }
    fn unary_expr(&mut self, token: &Token) -> Result<ExprKind> {
        let op = if token.is("+") {
            UnaryOp::Plus
        } else if token.is("-") {
            UnaryOp::Minus
        } else if token.is("~") {
            UnaryOp::BitNot
        } else {
            UnaryOp::Not
        };
        Ok(ExprKind::Unary {
            op,
            expr: Box::new(self.expr(if op == UnaryOp::Not { 3 } else { 12 })?),
        })
    }
    fn parenthesized_expr(&mut self) -> Result<ExprKind> {
        if self.at("SELECT")? || self.at("VALUES")? || (self.schema_loading && self.at("WITH")?) {
            let select = self.select()?;
            self.expect(")")?;
            Ok(ExprKind::Subquery(Box::new(select)))
        } else {
            let mut list = self.expr_list(false)?;
            self.expect(")")?;
            Ok(if list.len() == 1 {
                ExprKind::Parenthesized(Box::new(list.remove(0)))
            } else {
                ExprKind::Row(list)
            })
        }
    }
    fn case_expr(&mut self) -> Result<ExprKind> {
        let operand = if self.at("WHEN")? {
            None
        } else {
            Some(Box::new(self.expr(0)?))
        };
        let mut branches = Vec::new();
        self.expect("WHEN")?;
        loop {
            let cond = self.expr(0)?;
            self.expect("THEN")?;
            let value = self.expr(0)?;
            branches.push((cond, value));
            if !self.eat("WHEN")? {
                break;
            }
        }
        let else_expr = self.optional_expr("ELSE")?.map(Box::new);
        self.expect("END")?;
        Ok(ExprKind::Case {
            operand,
            branches,
            else_expr,
        })
    }
    fn cast_expr(&mut self) -> Result<ExprKind> {
        self.expect("(")?;
        let expr = self.expr(0)?;
        self.expect("AS")?;
        let type_name = self.type_name()?;
        self.expect(")")?;
        Ok(ExprKind::Cast {
            expr: Box::new(expr),
            type_name,
        })
    }
    fn exists_expr(&mut self) -> Result<ExprKind> {
        self.expect("(")?;
        let select = self.select()?;
        self.expect(")")?;
        Ok(ExprKind::Exists(Box::new(select)))
    }
    fn raise_expr(&mut self) -> Result<ExprKind> {
        self.expect("(")?;
        let action = self.conflict()?;
        let message = if action == Conflict::Ignore {
            None
        } else {
            if action == Conflict::Replace {
                return Err(syntax(&self.tokens[self.pos - 1]));
            }
            self.expect(",")?;
            Some(self.name()?)
        };
        self.expect(")")?;
        Ok(ExprKind::Raise { action, message })
    }
    fn atom(&mut self, token: Token) -> Result<ExprKind> {
        Ok(match token.kind {
            TokenKind::String => ExprKind::Literal(Literal::String(token.dequoted())),
            TokenKind::Integer | TokenKind::Real => {
                if token.text.starts_with("0x") || token.text.starts_with("0X") {
                    let hex = token
                        .text
                        .get(2..)
                        .unwrap_or_default()
                        .trim_start_matches('0');
                    if hex.len() > 16 {
                        let message = format!("hex literal too big: {}", token.text);
                        if !self.schema_loading {
                            return Err(error(message));
                        }
                        // sqlite3ExprCodeTarget checks this only when generating bytecode,
                        // not while sqlite3InitCallback loads a stored program.
                        self.features.unsupported.get_or_insert(message);
                    }
                }
                ExprKind::Literal(Literal::Number(token.text.clone()))
            }
            TokenKind::Blob => {
                let mut bytes = Vec::new();
                for pair in token
                    .text
                    .as_bytes()
                    .get(2..token.text.len().saturating_sub(1))
                    .unwrap_or_default()
                    .chunks_exact(2)
                {
                    let hi = (pair[0] as char).to_digit(16).unwrap_or(0);
                    let lo = (pair[1] as char).to_digit(16).unwrap_or(0);
                    bytes.push((hi * 16 + lo) as u8);
                }
                ExprKind::Literal(Literal::Blob(bytes))
            }
            TokenKind::Parameter => {
                // parse.y expr ::= VARIABLE, sqlite3.c:175249-175262:
                // #digits denote VDBE registers only during SQLite's internal parse.
                if token.text.starts_with('#')
                    && token.text.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
                {
                    return Err(syntax(&token));
                }
                if token.text.starts_with('?') && token.text.len() > 1 {
                    let index = token
                        .text
                        .get(1..)
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(usize::MAX);
                    if !(1..=32766).contains(&index) {
                        return Err(error("variable number must be between ?1 and ?32766"));
                    }
                }
                ExprKind::Parameter(token.text.clone())
            }
            _ if Self::is_name(&token, false, true) => {
                let name = Self::token_name(token.clone());
                if self.eat("(")? {
                    let distinct = self.eat("DISTINCT")?;
                    let explicit_all = if distinct { false } else { self.eat("ALL")? };
                    let star = self.eat("*")?;
                    if star && (distinct || explicit_all) {
                        return Err(syntax(&self.tokens[self.pos - 1]));
                    }
                    let args = if star {
                        Vec::new()
                    } else {
                        self.expr_list(true)?
                    };
                    let order_by = if self.eat("ORDER")? {
                        self.expect("BY")?;
                        self.ordering_terms(true)?
                    } else {
                        Vec::new()
                    };
                    self.expect(")")?;
                    let filter = if self.at("FILTER")? && self.token(1)?.is("(") {
                        self.bump()?;
                        self.bump()?;
                        self.expect("WHERE")?;
                        let f = self.expr(0)?;
                        self.expect(")")?;
                        Some(Box::new(f))
                    } else {
                        None
                    };
                    if self.at("OVER")?
                        && (self.token(1)?.is("(") || Self::is_name(self.token(1)?, false, true))
                    {
                        self.schema_extension("window functions (OVER)")?;
                        self.bump()?;
                        if self.at("(")? {
                            self.window_spec()?;
                        } else {
                            self.name()?;
                        }
                    }
                    ExprKind::Function(FunctionCall {
                        name,
                        distinct,
                        explicit_all,
                        star,
                        args,
                        order_by,
                        filter,
                    })
                } else {
                    let mut names = vec![name];
                    while self.eat(".")? {
                        if names.len() >= 3 {
                            return Err(syntax(self.token(0)?));
                        }
                        names.push(self.name()?);
                    }
                    if names.len() == 1 && (token.is("TRUE") || token.is("FALSE")) {
                        ExprKind::BooleanName {
                            name: names.remove(0),
                            value: token.is("TRUE"),
                        }
                    } else {
                        ExprKind::Identifier(names)
                    }
                }
            }
            _ => return Err(syntax(&token)),
        })
    }
    pub(super) fn expr_list(&mut self, empty: bool) -> Result<Vec<Expr>> {
        if empty && (self.at(")")? || self.at("ORDER")?) {
            return Ok(Vec::new());
        }
        let mut list = vec![self.expr(0)?];
        while self.eat(",")? {
            list.push(self.expr(0)?);
        }
        Ok(list)
    }
    pub(super) fn type_name(&mut self) -> Result<Option<TypeName>> {
        let first = self.peek()?;
        let start = first.span.start;
        let mut words = 0;
        loop {
            let token = self.peek()?;
            if !Self::is_name(&token, true, false) || token.is("INDEXED") {
                break;
            }
            if [
                "CONSTRAINT",
                "PRIMARY",
                "NOT",
                "NULL",
                "UNIQUE",
                "DEFAULT",
                "CHECK",
                "COLLATE",
                "REFERENCES",
                "DEFERRABLE",
                "AS",
            ]
            .iter()
            .any(|s| token.is(s))
            {
                break;
            }
            self.bump()?;
            words += 1;
        }
        if words == 0 {
            return Ok(None);
        }
        if self.eat("(")? {
            self.signed_type_number()?;
            if self.eat(",")? {
                self.signed_type_number()?;
            }
            self.expect(")")?;
        }
        let mut raw = self.sql.get(start..self.last_end).unwrap_or_default();
        // sqlite3AddColumn, sqlite3.c:122079: fallback can put GENERATED ALWAYS
        // in the type token. The catalog removes that suffix, even without AS.
        if raw.len() >= 16
            && raw
                .get(raw.len() - 6..)
                .is_some_and(|s| s.eq_ignore_ascii_case("always"))
        {
            raw = raw
                .get(..raw.len() - 6)
                .unwrap_or_default()
                .trim_end_matches(|c: char| c.is_ascii_whitespace());
            if raw.len() >= 9
                && raw
                    .get(raw.len() - 9..)
                    .is_some_and(|s| s.eq_ignore_ascii_case("generated"))
            {
                raw = raw
                    .get(..raw.len() - 9)
                    .unwrap_or_default()
                    .trim_end_matches(|c: char| c.is_ascii_whitespace());
            }
        }
        let quoted = matches!(first.kind, TokenKind::String | TokenKind::Identifier(_));
        let mut name = if quoted {
            first.dequoted()
        } else {
            raw.to_owned()
        };
        // Built-in column type names are stored in canonical uppercase; custom
        // types keep their original spaces/comments. Dequote only once: e.g.
        // "double" INT is REAL affinity, not INTEGER (sqlite3.c:122105,122155).
        if (!quoted || raw.len() == first.text.len())
            && ["ANY", "BLOB", "INT", "INTEGER", "REAL", "TEXT"]
                .iter()
                .any(|s| name.eq_ignore_ascii_case(s))
        {
            name.make_ascii_uppercase();
        }
        Ok(Some(TypeName {
            name,
            span: Span {
                start,
                end: self.last_end,
            },
        }))
    }
    fn signed_type_number(&mut self) -> Result<()> {
        if !self.eat("+")? {
            self.eat("-")?;
        }
        let t = self.bump()?;
        if matches!(t.kind, TokenKind::Integer | TokenKind::Real) {
            Ok(())
        } else {
            Err(syntax(&t))
        }
    }
}

/// sqlite3ExprIsConstant before name resolution (exprIsConst, sqlite3.c:110786-110800, walked in the
/// order of sqlite3WalkExprNN, 105935-105966): whether `expr` is constant, stopping at the first node
/// that is not. Unquoted TRUE and FALSE visited on the way become truth values even if a column has
/// that name (sqlite3ExprIdToTrueFalse, 110634-110645), and stay converted when a later node fails.
fn parse_constant(expr: &mut Expr, under_and: bool) -> bool {
    match &mut expr.kind {
        ExprKind::BooleanName { value, .. } => {
            let value = *value;
            expr.kind = ExprKind::Literal(if value {
                Literal::Boolean(true)
            } else if under_and {
                // The AND above was built before this conversion, so SQLite never folds it
                // (sqlite3ExprAnd, 109471-109488). A REAL zero is false to the AND but is not
                // the integer zero or FALSE literal that known_false and constant_false fold.
                Literal::Number("0.0".into())
            } else {
                Literal::Boolean(false)
            });
            true
        }
        ExprKind::Identifier(_)
        | ExprKind::Function(_)
        | ExprKind::Pattern { .. }
        | ExprKind::Binary {
            op: BinaryOp::JsonExtract | BinaryOp::JsonExtractText,
            ..
        }
        | ExprKind::Literal(Literal::CurrentTime(_))
        | ExprKind::Subquery(_)
        | ExprKind::Exists(_) => false,
        ExprKind::Literal(_) | ExprKind::Parameter(_) | ExprKind::Raise { .. } => true,
        ExprKind::Parenthesized(e) => parse_constant(e, under_and),
        ExprKind::Binary { op, left, right } => {
            let and = *op == BinaryOp::And;
            parse_constant(left, and) && parse_constant(right, and)
        }
        ExprKind::Unary { expr: e, .. }
        | ExprKind::Collate { expr: e, .. }
        | ExprKind::Cast { expr: e, .. }
        | ExprKind::IsNull { expr: e, .. } => parse_constant(e, false),
        ExprKind::Between {
            expr: e, low, high, ..
        } => parse_constant(e, false) && parse_constant(low, false) && parse_constant(high, false),
        ExprKind::Case {
            operand,
            branches,
            else_expr,
        } => {
            operand.as_deref_mut().is_none_or(|e| parse_constant(e, false))
                && branches
                    .iter_mut()
                    .all(|(when, then)| parse_constant(when, false) && parse_constant(then, false))
                && else_expr.as_deref_mut().is_none_or(|e| parse_constant(e, false))
        }
        ExprKind::Row(list) => list.iter_mut().all(|e| parse_constant(e, false)),
        ExprKind::In { expr: e, set, .. } => {
            parse_constant(e, false)
                && match set {
                    InSet::List(list) => list.iter_mut().all(|e| parse_constant(e, false)),
                    InSet::Select(_) | InSet::Table(_) => false,
                }
        }
    }
}

fn known_false(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::Boolean(false)) => true,
        ExprKind::Literal(Literal::Number(n)) => matches!(
            mica_types::convert::numeric_literal(n, false),
            Ok(mica_types::Value::Integer(0))
        ),
        ExprKind::Parenthesized(e) => known_false(e),
        _ => false,
    }
}

fn binary(t: &Token) -> Option<(BinaryOp, u8)> {
    for (s, op, p) in [
        ("OR", BinaryOp::Or, 1),
        ("AND", BinaryOp::And, 2),
        ("=", BinaryOp::Eq, 4),
        ("==", BinaryOp::Eq, 4),
        ("!=", BinaryOp::Ne, 4),
        ("<>", BinaryOp::Ne, 4),
        ("IS", BinaryOp::Is, 4),
        ("<", BinaryOp::Lt, 5),
        ("<=", BinaryOp::Le, 5),
        (">", BinaryOp::Gt, 5),
        (">=", BinaryOp::Ge, 5),
        ("&", BinaryOp::BitAnd, 7),
        ("|", BinaryOp::BitOr, 7),
        ("<<", BinaryOp::ShiftLeft, 7),
        (">>", BinaryOp::ShiftRight, 7),
        ("+", BinaryOp::Add, 8),
        ("-", BinaryOp::Subtract, 8),
        ("*", BinaryOp::Multiply, 9),
        ("/", BinaryOp::Divide, 9),
        ("%", BinaryOp::Remainder, 9),
        ("||", BinaryOp::Concat, 10),
        ("->", BinaryOp::JsonExtract, 10),
        ("->>", BinaryOp::JsonExtractText, 10),
    ] {
        if t.is(s) {
            return Some((op, p));
        }
    }
    None
}

fn make(kind: ExprKind, span: Span) -> Result<Expr> {
    let expression = Expr { kind, span };
    if height(&expression) > MAX_DEPTH {
        return Err(error(format!(
            "Expression tree is too large (maximum depth {MAX_DEPTH})"
        )));
    }
    Ok(expression)
}

fn height(expr: &Expr) -> usize {
    let child = match &expr.kind {
        // parse.y rule 177, sqlite3.c:175209-175210: parentheses make no node.
        ExprKind::Parenthesized(expr) => return height(expr),
        ExprKind::Unary { expr, .. }
        | ExprKind::Collate { expr, .. }
        | ExprKind::IsNull { expr, .. }
        | ExprKind::Cast { expr, .. } => height(expr),
        ExprKind::Binary { left, right, .. } => height(left).max(height(right)),
        ExprKind::Between {
            expr, low, high, ..
        } => height(expr).max(height(low)).max(height(high)),
        ExprKind::In { expr, set, .. } => height(expr).max(if let InSet::List(list) = set {
            list.iter().map(height).max().unwrap_or(0)
        } else {
            0
        }),
        ExprKind::Pattern {
            expr,
            pattern,
            escape,
            ..
        } => height(expr)
            .max(height(pattern))
            .max(escape.as_ref().map_or(0, |e| height(e))),
        ExprKind::Case {
            operand,
            branches,
            else_expr,
        } => operand
            .as_ref()
            .map_or(0, |e| height(e))
            .max(
                branches
                    .iter()
                    .map(|(a, b)| height(a).max(height(b)))
                    .max()
                    .unwrap_or(0),
            )
            .max(else_expr.as_ref().map_or(0, |e| height(e))),
        ExprKind::Function(f) => f
            .args
            .iter()
            .map(height)
            .chain(f.order_by.iter().map(|t| height(&t.expr)))
            .chain(f.filter.iter().map(|e| height(e)))
            .max()
            .unwrap_or(0),
        ExprKind::Row(list) => list.iter().map(height).max().unwrap_or(0),
        _ => 0,
    };
    child + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    fn expression(sql: &str) -> Expr {
        let statement = parse_one(&format!("SELECT {sql}")).unwrap().unwrap().0;
        let StmtKind::Select(select) = statement.kind else {
            panic!()
        };
        let SelectCore::Select(q) = select.first else {
            panic!()
        };
        let ResultColumn::Expr { expr, .. } = q.columns.into_iter().next().unwrap() else {
            panic!()
        };
        expr
    }
    #[test]
    fn sqlite_precedence() {
        let e = expression("NOT 1 BETWEEN 0 AND 2 OR 3 + 4 * 5");
        assert!(matches!(
            e.kind,
            ExprKind::Binary {
                op: BinaryOp::Or,
                ..
            }
        ));
        let e = expression("-x COLLATE nocase");
        assert!(matches!(e.kind, ExprKind::Collate { .. }));
        let e = expression("1+2||3");
        let ExprKind::Binary {
            op: BinaryOp::Add,
            right,
            ..
        } = e.kind
        else {
            panic!()
        };
        assert!(matches!(
            right.kind,
            ExprKind::Binary {
                op: BinaryOp::Concat,
                ..
            }
        ));
        assert!(matches!(expression("\"a\"").kind, ExprKind::Identifier(_)));
    }
}
