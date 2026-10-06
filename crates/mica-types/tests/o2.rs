//! Differential tests use only the pinned external oracle, never a linked SQLite crate.
use mica_types::{Affinity, Collation, Value, aggregate::Aggregate, convert, functions, ops};
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

fn oracle(sql: String) -> String {
    let binary = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.oracles/build/sqlite3");
    let mut child = Command::new(binary)
        .args(["-batch", ":memory:"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("build the pinned O2 oracle first");
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(sql.as_bytes()).unwrap());
    let result = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
fn literal(v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Integer(i) => i.to_string(),
        Value::Real(r) => format!("ieee754_from_blob(X'{:016X}')", r.to_bits()),
        Value::Text(b) => format!("CAST(X'{}' AS TEXT)", hex(b.as_bytes())),
        Value::Blob(b) => format!("X'{}'", hex(b.as_bytes())),
    }
}
fn values() -> Vec<Value> {
    let mut v = vec![Value::Null];
    v.extend(
        [
            i64::MIN,
            i64::MIN + 1,
            -9007199254740993,
            -129,
            -65,
            -1,
            0,
            1,
            2,
            7,
            31,
            63,
            64,
            65,
            127,
            9007199254740993,
            i64::MAX,
        ]
        .map(Value::Integer),
    );
    v.extend(
        [
            -0.0,
            0.5,
            -1.5,
            1.15,
            2.675,
            1.2345678901234567,
            1e-308,
            1e308,
            f64::from_bits(1),
            f64::MAX,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ]
        .map(Value::Real),
    );
    v.extend(
        [
            "",
            "a",
            "A",
            " abc ",
            "Æé中",
            "1e3",
            "48.00",
            "0x10",
            "  12abc",
            "123e+5",
            "1.2e",
            "+",
            "-0",
            "9223372036854775808",
            "a\0b",
            "'",
            "1.00000000000000011102230246251565404236316680908203125",
            "1.7976931348623158e308",
        ]
        .map(Value::text),
    );
    v.extend([b"".as_slice(), b"1e2", b"ab\0c", b"\xff\xc0\xaf\x80"].map(Value::blob));
    v.push(Value::Text(mica_types::Bytes::from(
        b"\xff\xc0\xaf\x80".as_slice(),
    )));
    v
}

fn check(cases: Vec<(String, Value)>) {
    let mut sql = String::from(".mode list\n");
    for (expression, _) in &cases {
        sql.push_str(&format!(
            "SELECT hex(CAST(quote({expression}) AS BLOB)),typeof({expression});\n"
        ));
    }
    let result = oracle(sql);
    let lines = result.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), cases.len());
    for ((expr, value), line) in cases.iter().zip(lines) {
        let expected = format!(
            "{}|{}",
            hex(functions::quote(value).as_bytes()),
            functions::type_name(value)
        );
        assert_eq!(line, expected, "{expr}; Mica={value:?}");
    }
    eprintln!("O2 matched {} expressions", cases.len());
}

#[test]
fn scalar_functions_generated() {
    let values = values();
    let mut cases = Vec::new();
    for name in [
        "abs", "hex", "length", "lower", "quote", "sign", "typeof", "unicode", "upper", "round",
        "trim", "ltrim", "rtrim", "char",
    ] {
        for value in &values {
            if let Ok(result) = functions::call(name, std::slice::from_ref(value)) {
                cases.push((format!("{name}({})", literal(value)), result));
            }
        }
    }
    for name in [
        "coalesce",
        "ifnull",
        "instr",
        "min",
        "max",
        "nullif",
        "substr",
        "substring",
        "trim",
        "ltrim",
        "rtrim",
        "round",
    ] {
        for a in &values {
            for b in &values {
                let args = [a.clone(), b.clone()];
                if let Ok(result) = functions::call(name, &args) {
                    cases.push((format!("{name}({},{})", literal(a), literal(b)), result));
                }
            }
        }
    }
    for name in ["iif", "replace", "substr", "substring"] {
        for (i, a) in values.iter().enumerate() {
            for (j, b) in values.iter().enumerate() {
                let c = &values[(i + j * 7) % values.len()];
                let args = [a.clone(), b.clone(), c.clone()];
                if let Ok(result) = functions::call(name, &args) {
                    cases.push((
                        format!("{name}({},{},{})", literal(a), literal(b), literal(c)),
                        result,
                    ));
                }
            }
        }
    }
    check(cases);
}

#[test]
fn arithmetic_and_casts_generated() {
    use ops::BinaryOp::*;
    let values = values();
    let mut cases = Vec::new();
    for (name, aff) in [
        ("BLOB", Affinity::Blob),
        ("TEXT", Affinity::Text),
        ("NUMERIC", Affinity::Numeric),
        ("INTEGER", Affinity::Integer),
        ("REAL", Affinity::Real),
    ] {
        for value in &values {
            cases.push((
                format!("CAST({} AS {name})", literal(value)),
                convert::cast(value, aff),
            ));
        }
    }
    for (spelling, op) in [
        ("+", Add),
        ("-", Subtract),
        ("*", Multiply),
        ("/", Divide),
        ("%", Remainder),
        ("<<", ShiftLeft),
        (">>", ShiftRight),
        ("&", BitAnd),
        ("|", BitOr),
        ("||", Concat),
        ("AND", And),
        ("OR", Or),
    ] {
        for a in &values {
            for b in &values {
                cases.push((
                    format!("({}) {spelling} ({})", literal(a), literal(b)),
                    ops::binary(op, a, b),
                ));
            }
        }
    }
    for (spelling, op) in [
        ("+", ops::UnaryOp::Plus),
        ("-", ops::UnaryOp::Minus),
        ("~", ops::UnaryOp::BitNot),
        ("NOT ", ops::UnaryOp::Not),
    ] {
        for a in &values {
            cases.push((format!("{spelling}({})", literal(a)), ops::unary(op, a)));
        }
    }
    check(cases);
}

#[test]
fn numeric_bits_and_rendering() {
    let mut input = vec![
        "1.00000000000000011102230246251565404236316680908203125".to_owned(),
        "1.7976931348623158e308".to_owned(),
    ];
    let mut rng = 49_u64;
    for _ in 0..4000 {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        input.push(format!(
            "{}.{}e{}",
            rng,
            rng.rotate_left(19),
            (rng % 700) as i32 - 350
        ));
    }
    let mut sql = String::new();
    for s in &input {
        sql.push_str(&format!(
            "SELECT hex(ieee754_to_blob(CAST('{s}' AS REAL)));\n"
        ));
    }
    let result = oracle(sql);
    for (s, line) in input.iter().zip(result.lines()) {
        assert_eq!(
            line,
            format!("{:016X}", convert::parse_real(s.as_bytes()).value.to_bits()),
            "{s}"
        );
    }
    let mut cases = Vec::new();
    for _ in 0..4000 {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let r = f64::from_bits(rng);
        if r.is_finite() {
            let v = Value::Real(r);
            cases.push((literal(&v), v.clone()));
            cases.push((
                format!("CAST({} AS TEXT)", literal(&v)),
                convert::cast(&v, Affinity::Text),
            ));
        }
    }
    check(cases);
}

#[test]
fn aggregate_sequences() {
    let mut groups = vec![
        vec![],
        vec![Value::Null],
        vec![
            Value::Integer(i64::MAX),
            Value::Integer(1),
            Value::Real(0.0),
        ],
        vec![Value::Real(1e16), Value::Real(1.0), Value::Real(-1e16)],
        vec![
            Value::Integer(9007199254740993),
            Value::Real(0.0),
            Value::Integer(-9007199254740992),
        ],
    ];
    let values = values();
    for i in 0..values.len() {
        groups.push(
            (0..8)
                .map(|j| values[(i + j * 7) % values.len()].clone())
                .collect(),
        );
    }
    let mut cases = Vec::new();
    for name in ["avg", "count", "group_concat", "max", "min", "sum", "total"] {
        for group in &groups {
            let mut state = Aggregate::new(name, 1, Collation::Binary).unwrap();
            for v in group {
                state.step(std::slice::from_ref(v)).unwrap();
            }
            if let Ok(v) = state.finalize() {
                let rows = if group.is_empty() {
                    "SELECT NULL AS x WHERE 0".to_owned()
                } else {
                    group
                        .iter()
                        .map(|v| format!("SELECT {} AS x", literal(v)))
                        .collect::<Vec<_>>()
                        .join(" UNION ALL ")
                };
                cases.push((format!("(SELECT {name}(x) FROM ({rows}))"), v));
            }
        }
    }
    check(cases);
}

#[test]
fn pattern_combinations() {
    let patterns = [
        "", "%", "_", "a%", "%a%b", "%_a_", "A%", "Æ%", "a!%", "*", "?", "*a*b", "[a-z]", "[^a-z]",
        "[]a-]", "[", "[a-b-c]", "[^]a-c]", "**?*",
    ];
    let strings = [
        "", "a", "A", "ab", "aab", "abc", "abcd", "baaab", "a%", "Æ", "æ", "é", "中", "d", "]",
        "-", "%", "_", "a\0b",
    ];
    let mut cases = Vec::new();
    for name in ["like", "glob"] {
        for p in patterns {
            for s in strings {
                let args = [Value::text(p), Value::text(s)];
                cases.push((
                    format!("{name}({},{})", literal(&args[0]), literal(&args[1])),
                    functions::call(name, &args).unwrap(),
                ));
                if name == "like" {
                    for e in ["!", "%", "_", "é"] {
                        let a = [args[0].clone(), args[1].clone(), Value::text(e)];
                        cases.push((
                            format!(
                                "like({},{},{})",
                                literal(&a[0]),
                                literal(&a[1]),
                                literal(&a[2])
                            ),
                            functions::call("like", &a).unwrap(),
                        ));
                    }
                }
            }
        }
    }
    check(cases);
}

#[test]
fn affinity_and_comparison_rules() {
    use std::cmp::Ordering;
    let values = values();
    let types = [
        ("BLOB", Affinity::Blob),
        ("TEXT", Affinity::Text),
        ("NUMERIC", Affinity::Numeric),
        ("INTEGER", Affinity::Integer),
        ("REAL", Affinity::Real),
    ];
    let mut sql = String::new();
    let mut expected = Vec::new();
    for (name, aff) in types {
        sql.push_str(&format!("CREATE TABLE t(a {name});\n"));
        for v in &values {
            sql.push_str(&format!("DELETE FROM t; INSERT INTO t VALUES({});SELECT hex(CAST(quote(a) AS BLOB)),typeof(a) FROM t;\n",literal(v)));
            let result = convert::apply_affinity(v, aff);
            expected.push((
                format!("{name} {v:?}"),
                format!(
                    "{}|{}",
                    hex(functions::quote(&result).as_bytes()),
                    functions::type_name(&result)
                ),
            ));
        }
        sql.push_str("DROP TABLE t;\n");
    }
    let out = oracle(sql);
    assert_eq!(out.lines().count(), expected.len());
    for ((label, expected), line) in expected.iter().zip(out.lines()) {
        assert_eq!(line, expected, "{label}");
    }
    let affinity_count = expected.len();
    let values = values.iter().step_by(3).collect::<Vec<_>>();
    let mut sql = String::new();
    let mut expected = Vec::new();
    for (ln, la) in types {
        for (rn, ra) in types {
            sql.push_str(&format!("CREATE TABLE t(a {ln},b {rn});\n"));
            for a in &values {
                for b in &values {
                    sql.push_str(&format!("DELETE FROM t;INSERT INTO t VALUES({},{});SELECT quote(a=b),quote(a<b),quote(a>{}) FROM t;\n",literal(a),literal(b),literal(b)));
                    let av = convert::apply_affinity(a, la);
                    let bv = convert::apply_affinity(b, ra);
                    let cmp = ops::compare(&av, Some(la), &bv, Some(ra), Collation::Binary);
                    let literal_cmp = ops::compare(&av, Some(la), b, None, Collation::Binary);
                    let label = format!("{ln} {a:?} versus {rn} {b:?}");
                    let show =
                        |v: Option<bool>| v.map_or("NULL".to_owned(), |b| i32::from(b).to_string());
                    expected.push((
                        label,
                        format!(
                            "{}|{}|{}",
                            show(cmp.map(|c| c == Ordering::Equal)),
                            show(cmp.map(|c| c == Ordering::Less)),
                            show(literal_cmp.map(|c| c == Ordering::Greater))
                        ),
                    ));
                }
            }
            sql.push_str("DROP TABLE t;\n");
        }
    }
    let out = oracle(sql);
    assert_eq!(out.lines().count(), expected.len());
    for ((label, expected), line) in expected.iter().zip(out.lines()) {
        assert_eq!(line, expected, "{label}");
    }
    eprintln!(
        "O2 affinities: {affinity_count}; comparison triples: {}",
        expected.len()
    );
}

#[test]
fn byte_text_patterns_and_function_errors() {
    let mut all = values();
    for bytes in [
        b"\xc0\xaf".as_slice(),
        b"\x80",
        b"\xff",
        b"%\xc0\xaf",
        b"%/",
        b"a\0%",
        b"\xed\xa0\x80",
    ] {
        all.push(Value::Text(bytes.into()));
    }
    let mut cases = Vec::new();
    for name in ["like", "glob"] {
        for a in &all {
            for b in &all {
                let args = [a.clone(), b.clone()];
                cases.push((
                    format!("{name}({},{})", literal(a), literal(b)),
                    functions::call(name, &args).unwrap(),
                ));
            }
        }
    }
    for i in [
        0, 127, 128, 255, 2047, 2048, 0xd7ff, 0xd800, 0xdfff, 0xffff, 0x10000, 0x10ffff, 0x110000,
    ] {
        let args = [Value::Integer(i)];
        cases.push((
            format!("char({i})"),
            functions::call("char", &args).unwrap(),
        ));
    }
    for n in [-1, 0, 1, 20] {
        cases.push((
            format!("zeroblob({n})"),
            functions::call("zeroblob", &[Value::Integer(n)]).unwrap(),
        ));
    }
    check(cases);
    for (name, args) in [
        ("abs", vec![]),
        ("ABS", vec![Value::Integer(1), Value::Integer(2)]),
        ("round", vec![]),
        ("iif", vec![Value::Integer(1), Value::Integer(2)]),
        ("coalesce", vec![Value::Null]),
        ("abs", vec![Value::Integer(i64::MIN)]),
        (
            "like",
            vec![Value::text("%"), Value::Null, Value::text("xx")],
        ),
        ("zeroblob", vec![Value::Integer(i64::MAX)]),
    ] {
        let sql = format!(
            "SELECT {name}({})",
            args.iter().map(literal).collect::<Vec<_>>().join(",")
        );
        let output = Command::new(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.oracles/build/sqlite3"),
        )
        .args([":memory:", &sql])
        .output()
        .unwrap();
        let error = functions::call(name, &args).unwrap_err();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains(&error.message),
            "{sql}: {stderr}, Mica {error}"
        );
    }
}

#[test]
fn sqlite_printf_formats() {
    let formats = [
        "", "%", "abc%%def", "%d", "%i", "%u", "%x", "%X", "%o", "%p", "%r", "%s", "%z", "%q",
        "%Q", "%w", "%c", "%f", "%e", "%E", "%g", "%G", "%!.15g", "%!.20e", "%.0f", "%.0g", "%08d",
        "%-08d", "%+8d", "% 8d", "%#x", "%#08x", "%#o", "%.8d", "%,d", "%012,d", "%10.3s",
        "%!10.3s", "%!.3Q", "%10.3q", "%.3c", "%8.3c", "%#g", "%#.0f", "%+012.3f", "%010g", "%n%d",
        "%k", "x%k", "%llx",
    ];
    let mut cases = Vec::new();
    for fmt in formats {
        for v in values() {
            let args = [Value::text(fmt), v];
            let result = functions::call("format", &args).unwrap();
            cases.push((
                format!("format({},{})", literal(&args[0]), literal(&args[1])),
                result,
            ));
        }
    }
    for width in [-12, -1, 0, 1, 12] {
        for precision in [-5, 0, 1, 5] {
            for fmt in ["%*.*s", "%*.*f", "%0*.*x"] {
                let args = [
                    Value::text(fmt),
                    Value::Integer(width),
                    Value::Integer(precision),
                    Value::Real(123.456),
                ];
                cases.push((
                    format!(
                        "printf({})",
                        args.iter().map(literal).collect::<Vec<_>>().join(",")
                    ),
                    functions::call("printf", &args).unwrap(),
                ));
            }
        }
    }
    check(cases);
}
