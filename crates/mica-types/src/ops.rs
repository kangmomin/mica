//! SQL arithmetic and three-valued logic (sqlite3.c:94398–94588).
use crate::{Affinity, Collation, Value, cmp::raw_cmp, convert::*};
use std::cmp::Ordering;

/// Eager value operators. The executor handles short-circuit evaluation of AND/OR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    ShiftLeft,
    ShiftRight,
    BitAnd,
    BitOr,
    Concat,
    And,
    Or,
}

/// Unary value operators; unary plus preserves even TEXT/BLOB values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Plus,
    Minus,
    BitNot,
    Not,
}

/// SQL truth value. NULL (and noncanonical NaN inputs) returns None.
pub fn truth(v: &Value) -> Option<bool> {
    match v {
        Value::Null => None,
        Value::Real(r) if r.is_nan() => None,
        Value::Integer(i) => Some(*i != 0),
        _ => Some(to_real(v) != 0.0),
    }
}

fn boolean(v: Option<bool>) -> Value {
    v.map_or(Value::Null, |b| Value::Integer(i64::from(b)))
}

/// Apply one unary operator, with INTEGER overflow promoted to REAL.
pub fn unary(op: UnaryOp, v: &Value) -> Value {
    if matches!(v, Value::Null) {
        return Value::Null;
    }
    match op {
        UnaryOp::Plus => v.clone(),
        UnaryOp::Not => boolean(truth(v).map(|b| !b)),
        UnaryOp::BitNot => Value::Integer(!to_integer(v)),
        UnaryOp::Minus => match arithmetic_numeric(v) {
            Value::Integer(i) => i
                .checked_neg()
                .map_or_else(|| Value::Real(-(i as f64)), Value::Integer),
            // `-x` is `0 - x` (sqlite3.c:113067, OP_Subtract), so -(0.0) is +0.0, not -0.0.
            other => Value::real(0.0 - to_real(&other)),
        },
    }
}

/// Apply binary arithmetic, concatenation or SQL boolean logic.
pub fn binary(op: BinaryOp, left: &Value, right: &Value) -> Value {
    use BinaryOp::*;
    if matches!(op, And | Or) {
        let (l, r) = (truth(left), truth(right));
        return boolean(match op {
            And => {
                if l == Some(false) || r == Some(false) {
                    Some(false)
                } else if l.is_none() || r.is_none() {
                    None
                } else {
                    Some(true)
                }
            }
            _ => {
                if l == Some(true) || r == Some(true) {
                    Some(true)
                } else if l.is_none() || r.is_none() {
                    None
                } else {
                    Some(false)
                }
            }
        });
    }
    if truth(left).is_none() || truth(right).is_none() {
        return Value::Null;
    }
    if op == Concat {
        let mut bytes = text_bytes(left).as_bytes().to_vec();
        bytes.extend_from_slice(text_bytes(right).as_bytes());
        return Value::Text(bytes.into());
    }
    if matches!(op, BitAnd | BitOr | ShiftLeft | ShiftRight) {
        let (l, r) = (to_integer(left), to_integer(right));
        return Value::Integer(match op {
            BitAnd => l & r,
            BitOr => l | r,
            _ => {
                let leftward = (op == ShiftLeft) != (r < 0);
                let amount = r.unsigned_abs();
                if amount >= 64 {
                    if !leftward && l < 0 { -1 } else { 0 }
                } else if leftward {
                    l.wrapping_shl(amount as u32)
                } else {
                    l >> amount
                }
            }
        });
    }
    let (l, r) = (arithmetic_numeric(left), arithmetic_numeric(right));
    if let (Value::Integer(a), Value::Integer(b)) = (&l, &r) {
        let result = match op {
            Add => a.checked_add(*b),
            Subtract => a.checked_sub(*b),
            Multiply => a.checked_mul(*b),
            Divide => {
                if *b == 0 {
                    return Value::Null;
                }
                a.checked_div(*b)
            }
            Remainder => {
                if *b == 0 {
                    return Value::Null;
                }
                Some(if *b == -1 { 0 } else { a % b })
            }
            _ => None,
        };
        if let Some(n) = result {
            return Value::Integer(n);
        }
    }
    // fp_math reads each operand's REAL from the original value (sqlite3.c:94437, sqlite3VdbeRealValue):
    // TEXT '-0' is an INTEGER for the type check but -0.0 here.
    let (a, b) = (to_real(left), to_real(right));
    Value::real(match op {
        Add => a + b,
        Subtract => a - b,
        Multiply => a * b,
        Divide => {
            if b == 0.0 {
                return Value::Null;
            }
            a / b
        }
        Remainder => {
            // VDBE extracts integers from the original operands, not their REAL conversions.
            let (a, b) = (to_integer(left), to_integer(right));
            if b == 0 {
                return Value::Null;
            }
            if b == -1 { 0.0 } else { (a % b) as f64 }
        }
        _ => return Value::Null,
    })
}

fn numeric(a: Option<Affinity>) -> bool {
    matches!(
        a,
        Some(Affinity::Integer | Affinity::Real | Affinity::Numeric)
    )
}

/// VDBE comparison affinity (`sqlite3CompareAffinity`, sqlite3.c:108675).
/// `None` denotes an expression with no affinity, distinct from a BLOB column.
pub fn comparison_affinity(left: Option<Affinity>, right: Option<Affinity>) -> Option<Affinity> {
    match (left, right) {
        (Some(_), Some(_)) => Some(if numeric(left) || numeric(right) {
            Affinity::Numeric
        } else {
            Affinity::Blob
        }),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }
}

/// Convert comparison operands according to datatype3 §4.2. Text affinity
/// only converts numbers; blobs are retained. The binder supplies expression affinities.
pub fn comparison_values(
    left: &Value,
    left_affinity: Option<Affinity>,
    right: &Value,
    right_affinity: Option<Affinity>,
) -> (Value, Value) {
    let mut l = left.clone();
    let mut r = right.clone();
    if numeric(left_affinity) && !numeric(right_affinity) {
        r = apply_affinity(&r, Affinity::Numeric);
    } else if numeric(right_affinity) && !numeric(left_affinity) {
        l = apply_affinity(&l, Affinity::Numeric);
    } else if left_affinity == Some(Affinity::Text) && right_affinity.is_none() {
        r = apply_affinity(&r, Affinity::Text);
    } else if right_affinity == Some(Affinity::Text) && left_affinity.is_none() {
        l = apply_affinity(&l, Affinity::Text);
    }
    (l, r)
}

/// SQL ordered comparison; None means UNKNOWN due to NULL. IS/IS NOT callers
/// handle NULL equality separately, then use this or raw_cmp for non-NULL values.
pub fn compare(
    left: &Value,
    left_affinity: Option<Affinity>,
    right: &Value,
    right_affinity: Option<Affinity>,
    collation: Collation,
) -> Option<Ordering> {
    if truth(left).is_none() || truth(right).is_none() {
        return None;
    }
    let (l, r) = comparison_values(left, left_affinity, right, right_affinity);
    Some(raw_cmp(l.as_ref(), r.as_ref(), collation))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modulo_and_shift_prefixes() {
        assert_eq!(
            binary(BinaryOp::Remainder, &Value::text("1e2"), &Value::Integer(7)),
            Value::Real(1.0)
        );
        assert_eq!(
            binary(
                BinaryOp::ShiftRight,
                &Value::text("123e5"),
                &Value::Integer(1)
            ),
            Value::Integer(61)
        );
        assert_eq!(
            binary(
                BinaryOp::ShiftLeft,
                &Value::Integer(-1),
                &Value::Integer(i64::MIN)
            ),
            Value::Integer(-1)
        );
    }
}
