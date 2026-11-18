use mica_types::{
    Affinity, Collation, Value, aggregate::Aggregate, convert, functions, ops, pattern,
};

#[test]
fn conversion_contract() {
    assert_eq!(
        convert::apply_affinity(&Value::text("1e3"), Affinity::Numeric),
        Value::Integer(1000)
    );
    assert_eq!(
        convert::apply_affinity(&Value::text("0x10"), Affinity::Numeric),
        Value::text("0x10")
    );
    assert_eq!(
        convert::cast(&Value::text("  12abc"), Affinity::Integer),
        Value::Integer(12)
    );
    assert_eq!(
        convert::cast(&Value::text("123e5"), Affinity::Integer),
        Value::Integer(123)
    );
    assert_eq!(convert::real_to_text(-0.0), "0.0");
    assert_eq!(convert::real_to_text(1e20), "1.0e+20");
    assert_eq!(
        convert::numeric_literal("9223372036854775808", true).unwrap(),
        Value::Integer(i64::MIN)
    );
    assert_eq!(
        convert::numeric_literal("0xffffffffffffffff", false).unwrap(),
        Value::Integer(-1)
    );
    assert!(convert::numeric_literal("0x8000000000000000", true).is_err());
    assert_eq!(
        convert::numeric_literal("1e3", false).unwrap(),
        Value::Real(1000.0)
    );
}

#[test]
fn operator_contract() {
    use ops::BinaryOp::*;
    assert_eq!(
        ops::binary(Add, &Value::Integer(i64::MAX), &Value::Integer(1)),
        Value::Real(9223372036854775808.0)
    );
    assert_eq!(
        ops::binary(Divide, &Value::Integer(7), &Value::Integer(2)),
        Value::Integer(3)
    );
    assert_eq!(
        ops::binary(Divide, &Value::Integer(7), &Value::Integer(0)),
        Value::Null
    );
    assert_eq!(
        ops::binary(ShiftLeft, &Value::Integer(-8), &Value::Integer(-2)),
        Value::Integer(-2)
    );
    assert_eq!(ops::truth(&Value::text("1abc")), Some(true));
    assert_eq!(
        ops::binary(And, &Value::Null, &Value::Integer(0)),
        Value::Integer(0)
    );
    assert_eq!(
        ops::comparison_affinity(Some(Affinity::Integer), Some(Affinity::Text)),
        Some(Affinity::Numeric)
    );
}

#[test]
fn functions_and_aggregates_contract() {
    assert_eq!(
        functions::call(
            "substr",
            &[Value::text("héllo"), Value::Integer(2), Value::Integer(2)]
        )
        .unwrap(),
        Value::text("él")
    );
    assert!(functions::call("abs", &[Value::Integer(i64::MIN)]).is_err());
    assert_eq!(
        functions::call("abs", &[]).unwrap_err().message,
        "wrong number of arguments to function abs()"
    );
    let mut sum = Aggregate::new("sum", 1, Collation::Binary).unwrap();
    for v in [1e16, 1.0, -1e16] {
        sum.step(&[Value::Real(v)]).unwrap();
    }
    assert_eq!(sum.finalize().unwrap(), Value::Real(1.0));
    let mut sum = Aggregate::new("sum", 1, Collation::Binary).unwrap();
    sum.step(&[Value::Integer(i64::MAX)]).unwrap();
    sum.step(&[Value::Integer(1)]).unwrap();
    assert_eq!(sum.finalize().unwrap_err().message, "integer overflow");
}

#[test]
fn patterns_contract() {
    assert!(pattern::like(b"H_%", "héllo".as_bytes(), None).unwrap());
    assert!(!pattern::like("Æ".as_bytes(), "æ".as_bytes(), None).unwrap());
    assert!(pattern::like(b"a!%", b"a%", Some(b"!")).unwrap());
    assert!(pattern::glob(b"[^a-c]?*", b"def"));
    assert!(!pattern::glob(b"[", b"["));
}

#[test]
fn sqlite_format_contract() {
    assert_eq!(
        functions::call(
            "format",
            &[
                Value::text("%04d %Q"),
                Value::Integer(12),
                Value::text("a'b")
            ]
        )
        .unwrap(),
        Value::text("0012 'a''b'")
    );
    assert_eq!(
        functions::call("printf", &[Value::text("%!.15g"), Value::Real(1.25)]).unwrap(),
        Value::text("1.25")
    );
    assert_eq!(functions::call("format", &[]).unwrap(), Value::Null);
}
