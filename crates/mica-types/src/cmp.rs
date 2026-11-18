//! Raw value order used by indexes, ORDER BY, DISTINCT and MIN/MAX.
//!
//! Reproduces `sqlite3MemCompare` (sqlite3.c:88844): NULL sorts first, then numbers (INTEGER and
//! REAL compared exactly by value), then TEXT under a collating sequence, then BLOB by `memcmp`.
//! SQL comparison operators add affinity conversion and three-valued logic on top of this; that
//! layer lives in the engine.

use std::cmp::Ordering;

use crate::{Collation, ValueRef};

/// Exact comparison of an INTEGER with a REAL (`sqlite3IntFloatCompare`, sqlite3.c:88807).
///
/// SQLite treats NaN as NULL, so every integer is greater than NaN. Both SQLite code paths (x87
/// long double and the portable fallback) compute the exact mathematical order; so does this.
pub fn int_real_cmp(i: i64, r: f64) -> Ordering {
    if r.is_nan() {
        return Ordering::Greater;
    }
    if r < -9_223_372_036_854_775_808.0 {
        return Ordering::Greater;
    }
    if r >= 9_223_372_036_854_775_808.0 {
        return Ordering::Less;
    }
    // |r| < 2^63, so truncation toward zero is exact and in range.
    let y = r as i64;
    match i.cmp(&y) {
        Ordering::Equal => {
            // If |i| > 2^53 then r is integral and equal to i, which is then exactly representable.
            let s = i as f64;
            s.partial_cmp(&r).unwrap_or(Ordering::Equal)
        }
        other => other,
    }
}

fn class_rank(v: ValueRef<'_>) -> u8 {
    match v {
        ValueRef::Null => 0,
        ValueRef::Integer(_) | ValueRef::Real(_) => 1,
        ValueRef::Text(_) => 2,
        ValueRef::Blob(_) => 3,
    }
}

/// Compares two values in SQLite's raw sort order, using `collation` for TEXT/TEXT pairs.
///
/// A `Real` NaN compares as NULL: SQLite never holds a NaN value (`sqlite3VdbeMemSetDouble`,
/// sqlite3.c:83264, and record decoding, sqlite3.c:88379, turn it into NULL), so treating it as
/// NULL keeps this order total and transitive for every input.
pub fn raw_cmp(a: ValueRef<'_>, b: ValueRef<'_>, collation: Collation) -> Ordering {
    fn nan_as_null(v: ValueRef<'_>) -> ValueRef<'_> {
        match v {
            ValueRef::Real(r) if r.is_nan() => ValueRef::Null,
            _ => v,
        }
    }
    let (a, b) = (nan_as_null(a), nan_as_null(b));
    match (a, b) {
        (ValueRef::Null, ValueRef::Null) => Ordering::Equal,
        (ValueRef::Integer(x), ValueRef::Integer(y)) => x.cmp(&y),
        (ValueRef::Real(x), ValueRef::Real(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (ValueRef::Integer(i), ValueRef::Real(r)) => int_real_cmp(i, r),
        (ValueRef::Real(r), ValueRef::Integer(i)) => int_real_cmp(i, r).reverse(),
        (ValueRef::Text(x), ValueRef::Text(y)) => collation.compare(x, y),
        (ValueRef::Blob(x), ValueRef::Blob(y)) => x.cmp(y),
        _ => class_rank(a).cmp(&class_rank(b)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;

    #[test]
    fn class_order() {
        let order = [
            Value::Null,
            Value::Integer(-5),
            Value::Real(0.5),
            Value::Integer(1),
            Value::text(""),
            Value::text("a"),
            Value::blob(b""),
            Value::blob(b"\x00"),
        ];
        for (i, a) in order.iter().enumerate() {
            for (j, b) in order.iter().enumerate() {
                assert_eq!(
                    raw_cmp(a.as_ref(), b.as_ref(), Collation::Binary),
                    i.cmp(&j),
                    "{a:?} vs {b:?}"
                );
            }
        }
    }

    #[test]
    fn exact_int_real() {
        let big = 9_007_199_254_740_993_i64; // 2^53 + 1, not representable as f64
        assert_eq!(
            int_real_cmp(big, 9_007_199_254_740_992.0),
            Ordering::Greater
        );
        assert_eq!(
            int_real_cmp(big - 1, 9_007_199_254_740_992.0),
            Ordering::Equal
        );
        assert_eq!(
            int_real_cmp(i64::MAX, 9_223_372_036_854_775_808.0),
            Ordering::Less
        );
        assert_eq!(
            int_real_cmp(i64::MIN, -9_223_372_036_854_775_808.0),
            Ordering::Equal
        );
        assert_eq!(int_real_cmp(-1, -1.5), Ordering::Greater);
        assert_eq!(int_real_cmp(-2, -1.5), Ordering::Less);
        assert_eq!(int_real_cmp(0, -0.0), Ordering::Equal);
        assert_eq!(int_real_cmp(0, f64::NAN), Ordering::Greater);
        assert_eq!(int_real_cmp(0, f64::INFINITY), Ordering::Less);
        assert_eq!(int_real_cmp(0, f64::NEG_INFINITY), Ordering::Greater);
    }

    #[test]
    fn nan_orders_as_null_and_stays_transitive() {
        let vals = [
            Value::Null,
            Value::Real(f64::NAN),
            Value::Real(-f64::NAN),
            Value::Real(0.0),
            Value::Real(-0.0),
            Value::Integer(0),
            Value::Integer(-1),
            Value::Real(f64::INFINITY),
            Value::text("x"),
            Value::blob(b"x"),
        ];
        let c = |a: &Value, b: &Value| raw_cmp(a.as_ref(), b.as_ref(), Collation::Binary);
        assert_eq!(c(&vals[1], &vals[0]), Ordering::Equal);
        assert_eq!(c(&vals[1], &vals[5]), Ordering::Less);
        for a in &vals {
            for b in &vals {
                assert_eq!(c(a, b), c(b, a).reverse(), "antisymmetry {a:?} {b:?}");
                for d in &vals {
                    if c(a, b) != Ordering::Greater && c(b, d) != Ordering::Greater {
                        assert_ne!(c(a, d), Ordering::Greater, "transitivity {a:?} {b:?} {d:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn text_uses_collation_blob_does_not() {
        let a = Value::text("ABC");
        let b = Value::text("abc");
        assert_eq!(
            raw_cmp(a.as_ref(), b.as_ref(), Collation::NoCase),
            Ordering::Equal
        );
        assert_eq!(
            raw_cmp(a.as_ref(), b.as_ref(), Collation::Binary),
            Ordering::Less
        );
        let x = Value::blob(b"ABC");
        let y = Value::blob(b"abc");
        assert_eq!(
            raw_cmp(x.as_ref(), y.as_ref(), Collation::NoCase),
            Ordering::Less
        );
    }
}
