//! The parse-time rewrite of one-element IN lists (parse.y, sqlite3.c:175462-175471), the
//! TRUE/FALSE conversion of the constant test that decides it, and expression depth.
use mica_sql::{ast::*, parse_one};

fn expression(sql: &str) -> (String, Expr) {
    let text = format!("SELECT {sql}");
    let statement = parse_one(&text).unwrap().unwrap().0;
    let StmtKind::Select(select) = statement.kind else {
        panic!()
    };
    let SelectCore::Select(q) = select.first else {
        panic!()
    };
    let ResultColumn::Expr { expr, .. } = q.columns.into_iter().next().unwrap() else {
        panic!()
    };
    (text, expr)
}

fn text<'a>(sql: &'a str, e: &Expr) -> &'a str {
    &sql[e.span.start..e.span.end]
}

/// The operand of `k = +X` for a rewritten `k IN (X)`, after checking the two synthesized nodes.
fn rewritten(sql: &str) -> Expr {
    let (text_, e) = expression(sql);
    assert_eq!(text(&text_, &e), sql);
    let ExprKind::Binary {
        op: BinaryOp::Eq,
        left,
        right,
    } = e.kind
    else {
        panic!("{sql}: {:?}", e.kind)
    };
    assert!(matches!(left.kind, ExprKind::Identifier(_)));
    assert_eq!(text(&text_, &right), sql);
    let ExprKind::Unary {
        op: UnaryOp::Plus,
        expr,
    } = right.kind
    else {
        panic!("{sql}")
    };
    *expr
}

/// The element of a `k IN (X)` that stays a list.
fn listed(sql: &str) -> Expr {
    let (_, e) = expression(sql);
    let ExprKind::In {
        set: InSet::List(mut list),
        ..
    } = e.kind
    else {
        panic!("{sql}: {:?}", e.kind)
    };
    assert_eq!(list.len(), 1);
    list.remove(0)
}

fn literal(e: &Expr) -> &Literal {
    let ExprKind::Literal(l) = &e.kind else {
        panic!("{:?}", e.kind)
    };
    l
}

fn operands(e: &Expr, op: BinaryOp) -> (&Expr, &Expr) {
    let ExprKind::Binary { op: o, left, right } = &e.kind else {
        panic!("{:?}", e.kind)
    };
    assert_eq!(*o, op);
    (left, right)
}

#[test]
fn constant_elements_become_equalities() {
    assert_eq!(literal(&rewritten("k IN (1)")), &Literal::Number("1".into()));
    let (sql, e) = expression("k NOT IN (1)");
    let ExprKind::Unary {
        op: UnaryOp::Not,
        expr,
    } = e.kind
    else {
        panic!()
    };
    assert_eq!(text(&sql, &expr), "k NOT IN (1)");
    assert!(matches!(
        expr.kind,
        ExprKind::Binary {
            op: BinaryOp::Eq,
            ..
        }
    ));
    // A parameter keeps its own span, which numbers and binds it.
    let (sql, e) = expression("k IN (?3)");
    let ExprKind::Binary { right, .. } = e.kind else {
        panic!()
    };
    let ExprKind::Unary { expr, .. } = right.kind else {
        panic!()
    };
    assert!(matches!(expr.kind, ExprKind::Parameter(_)));
    assert_eq!(text(&sql, &expr), "?3");
    // A vector on the left keeps the list.
    assert!(matches!(
        expression("(k, 1) IN (1)").1.kind,
        ExprKind::In { .. }
    ));
}

#[test]
fn visited_truth_names_are_converted_even_when_the_walk_fails() {
    let e = listed("k IN (true + k - k)");
    let (sum, _) = operands(&e, BinaryOp::Subtract);
    let (first, _) = operands(sum, BinaryOp::Add);
    assert_eq!(literal(first), &Literal::Boolean(true));
    let e = listed("k IN (k - k + true)");
    let (_, last) = operands(&e, BinaryOp::Add);
    assert!(matches!(last.kind, ExprKind::BooleanName { .. }));
    let e = listed("k IN (true AND abs(1))");
    assert_eq!(literal(operands(&e, BinaryOp::And).0), &Literal::Boolean(true));
    for sql in ["k IN (\"true\")", "k IN (t.true)", "k IN ([true])"] {
        assert!(matches!(listed(sql).kind, ExprKind::Identifier(_)), "{sql}");
    }
    let ExprKind::Function(f) = listed("k IN (abs(true))").kind else {
        panic!()
    };
    assert!(matches!(f.args[0].kind, ExprKind::BooleanName { .. }));
    assert!(matches!(
        listed("k IN (x LIKE 'a')").kind,
        ExprKind::Pattern { .. }
    ));
}

#[test]
fn a_false_under_and_cannot_fold_it() {
    let (sql, e) = expression("k IN (false AND abs(1))");
    let ExprKind::In {
        set: InSet::List(list),
        ..
    } = e.kind
    else {
        panic!()
    };
    let (first, _) = operands(&list[0], BinaryOp::And);
    assert_eq!(literal(first), &Literal::Number("0.0".into()));
    assert_eq!(text(&sql, first), "false");
    let e = rewritten("k IN ((false) AND 1)");
    let (first, _) = operands(&e, BinaryOp::And);
    let ExprKind::Parenthesized(inner) = &first.kind else {
        panic!()
    };
    assert_eq!(literal(inner), &Literal::Number("0.0".into()));
    // Elsewhere FALSE is the truth literal.
    let ExprKind::Unary { expr, .. } = rewritten("k IN (NOT false)").kind else {
        panic!()
    };
    assert_eq!(literal(&expr), &Literal::Boolean(false));
    let e = rewritten("k IN (false OR 1)");
    assert_eq!(
        literal(operands(&e, BinaryOp::Or).0),
        &Literal::Boolean(false)
    );
}

#[test]
fn subquery_elements() {
    for sql in ["k IN ((SELECT 1))", "k IN (((SELECT 1)))", "k NOT IN ((SELECT 1))"] {
        assert!(
            matches!(
                expression(sql).1.kind,
                ExprKind::In {
                    set: InSet::Select(_),
                    ..
                }
            ),
            "{sql}"
        );
    }
    assert!(matches!(
        listed("k IN ((SELECT 1) COLLATE nocase)").kind,
        ExprKind::Collate { .. }
    ));
    assert!(matches!(
        listed("k IN (+(SELECT 1))").kind,
        ExprKind::Unary { .. }
    ));
}

#[test]
fn parentheses_add_no_depth() {
    let chain = |n: usize| format!("{}1", "1+".repeat(n));
    let ok = |sql: String| parse_one(&sql).map(|_| ()).map_err(|e| e.to_string());
    let deep = Err("Expression tree is too large (maximum depth 1000) (Error)".to_string());
    assert_eq!(ok(format!("SELECT (({})) > 0", chain(997))), Ok(()));
    assert_eq!(ok(format!("SELECT ({}) > 0", chain(998))), Ok(()));
    assert_eq!(ok(format!("SELECT {} > 0", chain(999))), deep);
    // The rewrite adds UPLUS and EQ (sqlite3.c:175462-175466).
    assert_eq!(ok(format!("SELECT 1 IN (({}))", chain(997))), Ok(()));
    assert_eq!(ok(format!("SELECT 1 IN ({})", chain(998))), deep);
    // NOT IN wraps the equality in TK_NOT (sqlite3.c:175488): one more level.
    assert_eq!(ok(format!("SELECT 1 NOT IN ({})", chain(996))), Ok(()));
    assert_eq!(ok(format!("SELECT 1 NOT IN ({})", chain(997))), deep);
    assert_eq!(ok(format!("SELECT 1 IN (({}), 2)", chain(998))), Ok(()));
}
