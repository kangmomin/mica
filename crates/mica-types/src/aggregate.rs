//! Frozen aggregate states. DISTINCT, FILTER and input ordering belong to the
//! executor. Summation follows SQLite 3.45.1's Kahan–Babuska–Neumaier code
//! (sqlite3.c:129606–129779), including delayed/clearable integer overflow.
use crate::{
    Collation, Result, Value,
    cmp::raw_cmp,
    convert::*,
    functions::{self, Evaluation},
};
use std::cmp::Ordering;

#[derive(Clone, Debug, Default)]
struct Sum {
    integer: i64,
    real: f64,
    error: f64,
    count: u64,
    approximate: bool,
    overflow: bool,
}

impl Sum {
    fn init(&mut self) {
        let small = if self.integer <= -4503599627370496 || self.integer >= 4503599627370496 {
            self.integer % 16384
        } else {
            0
        };
        self.real = (self.integer - small) as f64;
        self.error = small as f64;
        self.approximate = true;
    }
    fn add(&mut self, v: f64) {
        let s = self.real;
        let t = s + v;
        self.error += if s.abs() > v.abs() {
            (s - t) + v
        } else {
            (v - t) + s
        };
        self.real = t;
    }
    fn add_integer(&mut self, v: i64) {
        if v <= -4503599627370496 || v >= 4503599627370496 {
            let small = v % 16384;
            self.add((v - small) as f64);
            self.add(small as f64);
        } else {
            self.add(v as f64);
        }
    }
    fn step(&mut self, v: &Value) {
        let v = numeric_type(v);
        if matches!(v, Value::Null) {
            return;
        }
        self.count = self.count.saturating_add(1);
        if !self.approximate {
            if let Value::Integer(i) = v {
                if let Some(sum) = self.integer.checked_add(i) {
                    self.integer = sum;
                } else {
                    self.overflow = true;
                    self.init();
                    self.add_integer(i);
                }
            } else {
                self.init();
                self.add(to_real(&v));
            }
        } else if let Value::Integer(i) = v {
            self.add_integer(i);
        } else {
            self.overflow = false;
            self.add(to_real(&v));
        }
    }
    fn real(&self) -> f64 {
        if self.approximate {
            if self.error.is_nan() {
                self.real
            } else {
                self.real + self.error
            }
        } else {
            self.integer as f64
        }
    }
}

/// One group of an aggregate invocation, with fixed name/arity/collation.
#[derive(Clone, Debug)]
pub struct Aggregate {
    name: &'static str,
    arity: usize,
    collation: Collation,
    sum: Sum,
    count: i64,
    best: Value,
    concatenated: Vec<u8>,
    seen: bool,
    max_length: usize,
}

impl Aggregate {
    /// Construct one group. count(*) uses arity 0, count(expr) uses arity 1.
    pub fn new(name: &str, arity: usize, collation: Collation) -> Result<Self> {
        let info = functions::lookup(name, arity)?;
        if info.evaluation != Evaluation::Aggregate {
            return Err(functions::error(format!(
                "not an aggregate function: {name}"
            )));
        }
        Ok(Self {
            name: info.name,
            arity,
            collation,
            sum: Sum::default(),
            count: 0,
            best: Value::Null,
            concatenated: Vec::new(),
            seen: false,
            max_length: 1_000_000_000,
        })
    }
    /// Set the connection's SQLITE_LIMIT_LENGTH for group_concat.
    pub fn set_max_length(&mut self, limit: usize) {
        self.max_length = limit;
    }

    /// Feed one row. Returns true when min/max selects this row, allowing the
    /// executor to preserve SQLite's associated bare-column row. Ties retain
    /// the first row. Other aggregates return false. SUM overflow is finalized later.
    pub fn step(&mut self, args: &[Value]) -> Result<bool> {
        if args.len() != self.arity {
            return Err(functions::arity_error(self.name));
        }
        let v = args.first().unwrap_or(&Value::Null);
        match self.name {
            "sum" | "avg" | "total" => self.sum.step(v),
            "count" => {
                if self.arity == 0 || !matches!(v, Value::Null) {
                    self.count = self
                        .count
                        .checked_add(1)
                        .ok_or_else(|| functions::error("integer overflow"))?;
                }
            }
            "min" | "max" => {
                if matches!(v, Value::Null) {
                    return Ok(false);
                }
                let cmp = raw_cmp(self.best.as_ref(), v.as_ref(), self.collation);
                if !self.seen
                    || (self.name == "min" && cmp == Ordering::Greater)
                    || (self.name == "max" && cmp == Ordering::Less)
                {
                    self.best = v.clone();
                    self.seen = true;
                    return Ok(true);
                }
            }
            "group_concat" => {
                if matches!(v, Value::Null) {
                    return Ok(false);
                }
                let bytes = text_bytes(v);
                let separator = args
                    .get(1)
                    .map_or_else(|| crate::Bytes::from(","), text_bytes);
                let extra = bytes
                    .len()
                    .saturating_add(if self.seen { separator.len() } else { 0 });
                if self.concatenated.len().saturating_add(extra) > self.max_length {
                    return Err(functions::too_big());
                }
                self.concatenated
                    .try_reserve(extra)
                    .map_err(|_| crate::Error::new(crate::ResultCode::NoMem, "out of memory"))?;
                if self.seen {
                    self.concatenated.extend_from_slice(separator.as_bytes());
                }
                self.concatenated.extend_from_slice(bytes.as_bytes());
                self.seen = true;
            }
            _ => {}
        }
        Ok(false)
    }

    /// Obtain the group result, without consuming the state.
    pub fn finalize(&self) -> Result<Value> {
        Ok(match self.name {
            "count" => Value::Integer(self.count),
            "min" | "max" => self.best.clone(),
            "group_concat" => {
                if self.seen {
                    Value::Text(crate::Bytes::from(self.concatenated.clone()))
                } else {
                    Value::Null
                }
            }
            "total" => Value::real(self.sum.real()),
            _ if self.sum.count == 0 => Value::Null,
            "avg" => Value::real(self.sum.real() / self.sum.count as f64),
            "sum" => {
                if self.sum.overflow {
                    return Err(functions::error("integer overflow"));
                }
                if self.sum.approximate {
                    Value::real(self.sum.real())
                } else {
                    Value::Integer(self.sum.integer)
                }
            }
            _ => Value::Null,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_cleared_and_empty_groups() {
        let mut s = Aggregate::new("sum", 1, Collation::Binary).unwrap();
        for v in [
            Value::Integer(i64::MAX),
            Value::Integer(1),
            Value::Real(0.0),
        ] {
            s.step(&[v]).unwrap();
        }
        assert!(matches!(s.finalize().unwrap(), Value::Real(_)));
        assert_eq!(
            Aggregate::new("sum", 1, Collation::Binary)
                .unwrap()
                .finalize()
                .unwrap(),
            Value::Null
        );
        assert_eq!(
            Aggregate::new("total", 1, Collation::Binary)
                .unwrap()
                .finalize()
                .unwrap(),
            Value::Real(0.0)
        );
    }
}
