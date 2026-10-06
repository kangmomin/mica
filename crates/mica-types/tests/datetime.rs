use mica_types::{Value, functions};

fn call(name: &str, args: &[&str]) -> Value {
    functions::call(
        name,
        &args.iter().map(|s| Value::text(s)).collect::<Vec<_>>(),
    )
    .unwrap()
}

#[test]
fn calendar_normalization_and_julian_boundaries() {
    // SQLite 3.45.1 O2: isDate only normalizes a sole date argument.
    assert_eq!(call("date", &["2023-02-31"]), Value::text("2023-03-03"));
    assert_eq!(
        call("date", &["2023-02-31", "auto"]),
        Value::text("2023-02-31")
    );
    assert_eq!(
        call("datetime", &["0"]),
        Value::text("-4713-11-24 12:00:00")
    );
    assert_eq!(call("datetime", &["5373484.5"]), Value::Null);
    assert_eq!(
        call("date", &["9999-12-31", "+1 day", "-1 day"]),
        Value::text("9999-12-31")
    );
    assert_eq!(
        call("date", &["2000-02-29", "+1 year"]),
        Value::text("2001-03-01")
    );
    assert_eq!(call("date", &["1900-02-29"]), Value::text("1900-03-01"));
}

#[test]
fn rounding_epoch_and_directional_difference() {
    assert_eq!(
        call("unixepoch", &["1969-12-31 23:59:59.999"]),
        Value::Integer(-1)
    );
    assert_eq!(
        call("time", &["00:00:00.0005", "subsec"]),
        Value::text("00:00:00.001")
    );
    assert_eq!(
        call("datetime", &["2000-01-01", "01:00"]),
        Value::text("2000-01-01 01:00:00")
    );
    assert_eq!(
        call("timediff", &["2024-03-01", "2024-01-31"]),
        Value::text("+0000-00-30 00:00:00.000")
    );
    assert_eq!(
        call("timediff", &["2024-01-31", "2024-03-01"]),
        Value::text("-0000-01-01 00:00:00.000")
    );
    assert_eq!(
        call("time", &[&format!("00:00:00.{}", "9".repeat(309))]),
        Value::Null
    );
}

#[test]
fn byte_formats_and_missing_services() {
    assert_eq!(
        functions::call(
            "strftime",
            &[
                Value::Blob(vec![255, b'%', b'Y'].into()),
                Value::text("2000-01-01")
            ]
        )
        .unwrap(),
        Value::Text(vec![255, b'2', b'0', b'0', b'0'].into())
    );
    assert_eq!(call("strftime", &["", "2000-01-01"]), Value::text(""));
    assert_eq!(call("date", &["now"]), Value::Null);
    assert_eq!(
        functions::call("datetime", &[Value::Null, Value::text("localtime")]).unwrap(),
        Value::Null
    );
    let error = functions::call(
        "datetime",
        &[
            Value::text("2000-01-01"),
            Value::text("localtime"),
            Value::Null,
        ],
    )
    .unwrap_err();
    assert_eq!(error.message, "local time unavailable");
}

#[test]
fn accumulated_shifts_do_not_panic_on_integer_overflow() {
    // O2 returns NULL for both signs; the permitted modifiers can cumulatively
    // exceed i64 even though each individual float32 limit is satisfied.
    for shift in ["+100000000000000 seconds", "-100000000000000 seconds"] {
        let mut args = vec![Value::text("2000-01-01")];
        args.extend(std::iter::repeat_n(Value::text(shift), 126));
        assert_eq!(functions::call("datetime", &args).unwrap(), Value::Null);
    }
}

#[test]
fn strftime_preserves_bytes_and_enforces_length_limit() {
    struct Limit;
    impl functions::FunctionContext for Limit {
        fn max_length(&self) -> usize {
            3
        }
    }
    assert_eq!(
        functions::call_with_context(
            "strftime",
            &[Value::text("%Y"), Value::text("2000-01-01")],
            &Limit
        )
        .unwrap_err()
        .message,
        "string or blob too big"
    );
    assert_eq!(
        functions::call_with_context(
            "strftime",
            &[Value::text("%Y%G"), Value::text("2000-01-01")],
            &Limit
        )
        .unwrap(),
        Value::Null
    );
}

#[test]
fn nonfinite_fractional_time_modifiers_keep_signed_remainders() {
    // O2 command for each generated sign/length:
    // TZ=UTC sqlite3 :memory: "SELECT datetime('2000-01-01',
    // '<sign>00:00:00.<digits>', 'subsec');"
    // sqlite3.c:24383,25044-25053: the nonfinite cast becomes INT64_MIN,
    // then the time modifier takes its signed remainder before range checking.
    for n in 15..=400 {
        for (sign, finite, nonfinite) in [
            ('+', "2000-01-01 00:00:01.000", "1999-12-31 16:47:04.192"),
            ('-', "1999-12-31 23:59:59.000", "2000-01-01 07:12:55.808"),
        ] {
            let modifier = format!("{sign}00:00:00.{}", "9".repeat(n));
            assert_eq!(
                call("datetime", &["2000-01-01", &modifier, "subsec"]),
                Value::text(if n <= 308 { finite } else { nonfinite }),
                "{sign}, {n} digits"
            );
        }
    }
}
