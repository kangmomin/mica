//! Ask O2 to evaluate both original syntax and a fully parenthesized rendering
//! of Mica's tree. This checks grouping without introducing a test SQL executor.
use mica_sql::{ast::*, parse_one};
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

fn render(e: &Expr, sql: &str) -> String {
    match &e.kind {
        ExprKind::Literal(_)
        | ExprKind::Identifier(_)
        | ExprKind::BooleanName { .. }
        | ExprKind::Parameter(_) => e.span.text(sql).unwrap().into(),
        ExprKind::Unary { op, expr } => format!(
            "({} {})",
            match op {
                UnaryOp::Plus => "+",
                UnaryOp::Minus => "-",
                UnaryOp::BitNot => "~",
                UnaryOp::Not => "NOT",
            },
            render(expr, sql)
        ),
        ExprKind::Binary { op, left, right } => format!(
            "({} {} {})",
            render(left, sql),
            match op {
                BinaryOp::Or => "OR",
                BinaryOp::And => "AND",
                BinaryOp::Eq => "=",
                BinaryOp::Ne => "!=",
                BinaryOp::Is => "IS",
                BinaryOp::IsNot => "IS NOT",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                BinaryOp::BitAnd => "&",
                BinaryOp::BitOr => "|",
                BinaryOp::ShiftLeft => "<<",
                BinaryOp::ShiftRight => ">>",
                BinaryOp::Add => "+",
                BinaryOp::Subtract => "-",
                BinaryOp::Multiply => "*",
                BinaryOp::Divide => "/",
                BinaryOp::Remainder => "%",
                BinaryOp::Concat => "||",
                BinaryOp::JsonExtract => "->",
                BinaryOp::JsonExtractText => "->>",
            },
            render(right, sql)
        ),
        ExprKind::Collate { expr, collation } => format!(
            "({} COLLATE {})",
            render(expr, sql),
            collation.span.text(sql).unwrap()
        ),
        ExprKind::Parenthesized(expr) => format!("({})", render(expr, sql)),
        ExprKind::IsNull { expr, negated } => format!(
            "({} IS {}NULL)",
            render(expr, sql),
            if *negated { "NOT " } else { "" }
        ),
        ExprKind::Between {
            expr,
            low,
            high,
            negated,
        } => format!(
            "({} {}BETWEEN {} AND {})",
            render(expr, sql),
            if *negated { "NOT " } else { "" },
            render(low, sql),
            render(high, sql)
        ),
        ExprKind::In {
            expr,
            set: InSet::List(list),
            negated,
        } => format!(
            "({} {}IN ({}))",
            render(expr, sql),
            if *negated { "NOT " } else { "" },
            list.iter()
                .map(|x| render(x, sql))
                .collect::<Vec<_>>()
                .join(",")
        ),
        ExprKind::Pattern {
            op,
            expr,
            pattern,
            escape,
            negated,
        } => format!(
            "({} {}{} {}{})",
            render(expr, sql),
            if *negated { "NOT " } else { "" },
            match op {
                PatternOp::Like => "LIKE",
                PatternOp::Glob => "GLOB",
                PatternOp::Match => "MATCH",
                PatternOp::Regexp => "REGEXP",
            },
            render(pattern, sql),
            escape
                .as_ref()
                .map_or(String::new(), |x| format!(" ESCAPE {}", render(x, sql)))
        ),
        _ => panic!("unhandled generated expression: {e:?}"),
    }
}

#[test]
fn precedence_matches_o2() {
    let ops = [
        "OR",
        "AND",
        "=",
        "==",
        "!=",
        "<>",
        "IS",
        "IS NOT",
        "IS DISTINCT FROM",
        "IS NOT DISTINCT FROM",
        "<",
        "<=",
        ">",
        ">=",
        "&",
        "|",
        "<<",
        ">>",
        "+",
        "-",
        "*",
        "/",
        "%",
        "||",
        "LIKE",
        "NOT LIKE",
        "GLOB",
        "NOT GLOB",
    ];
    let mut expressions = Vec::new();
    for a in ops {
        for b in ops {
            for (x, y, z) in [
                ("1", "2", "3"),
                ("0", "1", "0"),
                ("NULL", "0", "1"),
                ("'a'", "'a'", "'A'"),
            ] {
                expressions.push(format!("{x} {a} {y} {b} {z}"));
            }
        }
    }
    for op in ops {
        for unary in ["+", "-", "~", "NOT"] {
            expressions.push(format!("{unary} 1 {op} 2"));
            expressions.push(format!("1 {op} {unary} 2"));
        }
    }
    for op in ops {
        if op != "OR" && op != "AND" {
            expressions.push(format!("1 BETWEEN 0 {op} 1 AND 2"));
        }
        expressions.push(format!("1 BETWEEN 0 AND 1 {op} 2"));
        expressions.push(format!("1 {op} 2 BETWEEN 0 AND 3"));
        expressions.push(format!("1 IN (0,1) {op} 2"));
        expressions.push(format!("1 {op} 2 IN (0,1)"));
        expressions.push(format!("1 {op} 2 ISNULL"));
    }
    expressions.extend(
        [
            "NOT 1 BETWEEN 0 AND 2",
            "1 BETWEEN 1=1 AND 2=2",
            "2 BETWEEN 1 AND 2=1",
            "'A' COLLATE nocase = 'a'",
            "'A' = 'a' COLLATE nocase",
            "'a%' LIKE 'a!%' ESCAPE '!' || ''",
            "1 = 2 LIKE 0",
            "1 BETWEEN 0 BETWEEN 0 AND 1 AND 2",
            "1 NOT IN ()",
            "NULL IN ()",
            "NULL NOT IN ()",
        ]
        .map(str::to_owned),
    );
    let mut cases = Vec::new();
    let mut script = String::new();
    for expression in expressions {
        let sql = format!("SELECT {expression}");
        let parsed = parse_one(&sql);
        let stmt = parsed.unwrap_or_else(|e| panic!("{sql}: {e}")).unwrap().0;
        let StmtKind::Select(select) = stmt.kind else {
            panic!()
        };
        let SelectCore::Select(q) = select.first else {
            panic!()
        };
        let ResultColumn::Expr { expr, .. } = &q.columns[0] else {
            panic!()
        };
        let rendered = render(expr, &sql);
        script.push_str(&format!(
            "SELECT hex(quote({expression})),hex(quote({rendered}));\n"
        ));
        cases.push((expression, rendered));
    }
    let oracle = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.oracles/build/sqlite3");
    let mut child = Command::new(oracle)
        .args(["-batch", ":memory:"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(script.as_bytes()).unwrap());
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = String::from_utf8(output.stdout).unwrap();
    assert_eq!(result.lines().count(), cases.len());
    for ((original, rendered), line) in cases.iter().zip(result.lines()) {
        let (a, b) = line.split_once('|').unwrap();
        assert_eq!(a, b, "{original} parsed as {rendered}");
    }
    eprintln!("O2 precedence: {} expressions", cases.len());
}
