//! `o2-valuediff [SEED] [COUNT]`: differential test of Mica's value semantics (`mica-types`: operators,
//! comparisons, CAST, LIKE/GLOB and the scalar functions) against O2. It generates random constant
//! expressions over a pool of edge-case literals, evaluates each with `mica-types` directly (no parser or
//! engine involved) and as `SELECT <expr>` on O2, and compares the typed results or error messages. The
//! generator is deterministic for a seed. Prints the mismatches grouped by the operator at the root of
//! the smallest failing expression, and exits 1 if there are any.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::process::ExitCode;

use mica_oracle::{O2, Step};
use mica_types::ops::{BinaryOp, UnaryOp};
use mica_types::{Affinity, Collation, Value, ValueRef, convert, functions, ops, pattern};

/// xorshift64* -- deterministic, no dependencies.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[derive(Clone, Debug)]
enum E {
    Lit(Value),
    Bin(BinaryOp, Box<E>, Box<E>),
    Un(UnaryOp, Box<E>),
    Fun(&'static str, Vec<E>),
    Cast(Box<E>, Affinity),
    Cmp(&'static str, Box<E>, Box<E>),
    Like(Box<E>, Box<E>),
    Glob(Box<E>, Box<E>),
}

const INTS: &[i64] = &[
    0,
    1,
    -1,
    2,
    3,
    7,
    -7,
    10,
    100,
    255,
    4_294_967_296,
    i64::MAX,
    i64::MIN,
    i64::MAX - 1,
    1 << 53,
    (1 << 53) + 1,
];
const REALS: &[f64] = &[
    0.0,
    0.5,
    1.5,
    -2.5,
    2.0,
    0.1,
    1.234_5,
    1e-5,
    123_456.789,
    1e308,
    -1e308,
    1e15,
    1e16,
    9.223_372_036_854_776e18,
    4.5e-320,
];
const TEXTS: &[&str] = &[
    "",
    "abc",
    "ABC",
    "12",
    " 12 ",
    "1e3",
    "-5",
    "x1",
    "0x10",
    "3.5abc",
    "ÄÖü",
    "a b",
    "%",
    "_",
    "12.0",
    "+7",
    "9223372036854775808",
    "-9223372036854775809",
    "1e400",
    ".5",
    "5.",
    "a%c",
    "[a]*",
    "  ",
    "\t3",
    "-0",
    "1_000",
];
const BLOBS: &[&[u8]] = &[b"", b"\x00", b"A", b"12", b"\xff\x00", b"abc"];
const FORMATS: &[&str] = &[
    "%d", "%5.2f", "%s", "%x", "%.3s", "%c", "%q", "%Q", "%e", "%g", "%i", "%5s", "%-5d|", "%+d",
    "%05.1f", "%%", "%.0f", "%10.3e", "%!.20g", "%,d", "%o", "%X", "%.2g", "%w", "%z", "%lld",
    "%n", "% d", "%#x", "%.*d",
];

fn literal(r: &mut Rng) -> Value {
    match r.below(10) {
        0 => Value::Null,
        1..=3 => Value::Integer(INTS[r.below(INTS.len())]),
        4..=5 => Value::Real(REALS[r.below(REALS.len())]),
        6..=8 => Value::text(TEXTS[r.below(TEXTS.len())]),
        _ => Value::blob(BLOBS[r.below(BLOBS.len())]),
    }
}

const BINS: &[(BinaryOp, &str)] = &[
    (BinaryOp::Add, "+"),
    (BinaryOp::Subtract, "-"),
    (BinaryOp::Multiply, "*"),
    (BinaryOp::Divide, "/"),
    (BinaryOp::Remainder, "%"),
    (BinaryOp::ShiftLeft, "<<"),
    (BinaryOp::ShiftRight, ">>"),
    (BinaryOp::BitAnd, "&"),
    (BinaryOp::BitOr, "|"),
    (BinaryOp::Concat, "||"),
    (BinaryOp::And, "AND"),
    (BinaryOp::Or, "OR"),
];
const UNS: &[(UnaryOp, &str)] = &[
    (UnaryOp::Minus, "-"),
    (UnaryOp::Plus, "+"),
    (UnaryOp::BitNot, "~"),
    (UnaryOp::Not, "NOT"),
];
/// (name, minimum and maximum arity) of the generated scalar functions.
const FUNS: &[(&str, usize, usize)] = &[
    ("abs", 1, 1),
    ("round", 1, 2),
    ("substr", 2, 3),
    ("length", 1, 1),
    ("upper", 1, 1),
    ("lower", 1, 1),
    ("hex", 1, 1),
    ("quote", 1, 1),
    ("typeof", 1, 1),
    ("replace", 3, 3),
    ("trim", 1, 2),
    ("ltrim", 1, 2),
    ("rtrim", 1, 2),
    ("instr", 2, 2),
    ("coalesce", 2, 3),
    ("ifnull", 2, 2),
    ("nullif", 2, 2),
    ("max", 2, 3),
    ("min", 2, 3),
    ("sign", 1, 1),
    ("char", 1, 3),
    ("unicode", 1, 1),
    ("iif", 3, 3),
    ("printf", 1, 3),
    ("like", 2, 2),
    ("glob", 2, 2),
];
const CMPS: &[&str] = &["=", "<>", "<", "<=", ">", ">=", "IS", "IS NOT"];
const CASTS: &[Affinity] = &[
    Affinity::Integer,
    Affinity::Real,
    Affinity::Text,
    Affinity::Numeric,
    Affinity::Blob,
];

fn gen_expr(r: &mut Rng, depth: usize) -> E {
    if depth == 0 || r.below(3) == 0 {
        return E::Lit(literal(r));
    }
    let sub = |r: &mut Rng| Box::new(gen_expr(r, depth - 1));
    match r.below(8) {
        0 | 1 => {
            let (op, _) = BINS[r.below(BINS.len())];
            E::Bin(op, sub(r), sub(r))
        }
        2 => E::Un(UNS[r.below(UNS.len())].0, sub(r)),
        3 | 4 => {
            let (name, lo, hi) = FUNS[r.below(FUNS.len())];
            let n = lo + r.below(hi - lo + 1);
            let mut args: Vec<E> = (0..n).map(|_| gen_expr(r, depth - 1)).collect();
            if name == "printf" {
                args[0] = E::Lit(Value::text(FORMATS[r.below(FORMATS.len())]));
            }
            if name == "char" {
                // Small code points only (char() of a huge one is a valid but long string).
                for a in &mut args {
                    *a = E::Lit(Value::Integer(
                        [65, 0, 233, 9731, 128_512, -1, 1_114_112][r.below(7)],
                    ));
                }
            }
            E::Fun(name, args)
        }
        5 => E::Cast(sub(r), CASTS[r.below(CASTS.len())]),
        6 => E::Cmp(CMPS[r.below(CMPS.len())], sub(r), sub(r)),
        _ => {
            if r.below(2) == 0 {
                E::Like(sub(r), sub(r))
            } else {
                E::Glob(sub(r), sub(r))
            }
        }
    }
}

fn sql_literal(v: &Value) -> String {
    match v.as_ref() {
        ValueRef::Null => "NULL".into(),
        ValueRef::Integer(i) if i < 0 => format!("({i})"),
        ValueRef::Integer(i) => i.to_string(),
        ValueRef::Real(f) if f < 0.0 => format!("(-{:?})", -f),
        ValueRef::Real(f) => format!("{f:?}"),
        ValueRef::Text(t) => format!("'{}'", String::from_utf8_lossy(t).replace('\'', "''")),
        ValueRef::Blob(b) => format!(
            "x'{}'",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ),
    }
}

fn sql(e: &E) -> String {
    match e {
        E::Lit(v) => sql_literal(v),
        E::Bin(op, a, b) => {
            let s = BINS
                .iter()
                .find(|(o, _)| o == op)
                .map(|p| p.1)
                .unwrap_or("?");
            format!("({} {s} {})", sql(a), sql(b))
        }
        E::Un(op, a) => {
            let s = UNS
                .iter()
                .find(|(o, _)| o == op)
                .map(|p| p.1)
                .unwrap_or("?");
            format!("({s} {})", sql(a))
        }
        E::Fun(name, args) => format!(
            "{name}({})",
            args.iter().map(sql).collect::<Vec<_>>().join(", ")
        ),
        E::Cast(a, aff) => format!("CAST({} AS {})", sql(a), type_name(*aff)),
        E::Cmp(op, a, b) => format!("({} {op} {})", sql(a), sql(b)),
        E::Like(a, b) => format!("({} LIKE {})", sql(a), sql(b)),
        E::Glob(a, b) => format!("({} GLOB {})", sql(a), sql(b)),
    }
}

fn type_name(a: Affinity) -> &'static str {
    match a {
        Affinity::Integer => "INTEGER",
        Affinity::Real => "REAL",
        Affinity::Text => "TEXT",
        Affinity::Numeric => "NUMERIC",
        Affinity::Blob => "BLOB",
    }
}

/// The affinity an expression carries into a comparison: a CAST's target type (sqlite3ExprAffinity),
/// none for everything else here.
fn affinity(e: &E) -> Option<Affinity> {
    match e {
        E::Cast(_, a) => Some(*a),
        _ => None,
    }
}

type Outcome = Result<Value, String>;

fn bool_value(b: Option<bool>) -> Value {
    match b {
        None => Value::Null,
        Some(b) => Value::Integer(i64::from(b)),
    }
}

fn eval(e: &E) -> Outcome {
    Ok(match e {
        E::Lit(v) => v.clone(),
        E::Bin(op, a, b) => {
            let (x, y) = (eval(a)?, eval(b)?);
            ops::binary(*op, &x, &y)
        }
        // `-` directly on a bare numeric token is a negative literal (codeInteger/codeReal with negFlag,
        // sqlite3.c:113048): -0.0 stays -0.0, while `-x` of anything else is `0 - x`.
        E::Un(UnaryOp::Minus, a) if matches!(**a, E::Lit(Value::Integer(i)) if i >= 0) => match **a
        {
            E::Lit(Value::Integer(i)) => Value::Integer(-i),
            _ => unreachable!(),
        },
        E::Un(UnaryOp::Minus, a) if matches!(**a, E::Lit(Value::Real(r)) if r >= 0.0) => {
            match **a {
                E::Lit(Value::Real(r)) => Value::Real(-r),
                _ => unreachable!(),
            }
        }
        E::Un(op, a) => ops::unary(*op, &eval(a)?),
        // coalesce/ifnull and iif evaluate their arguments lazily (functions::Evaluation).
        E::Fun("coalesce" | "ifnull", args) => {
            for a in args {
                let v = eval(a)?;
                if !matches!(v, Value::Null) {
                    return Ok(v);
                }
            }
            Value::Null
        }
        E::Fun("iif", args) => {
            if ops::truth(&eval(&args[0])?) == Some(true) {
                eval(&args[1])?
            } else {
                eval(&args[2])?
            }
        }
        E::Fun(name, args) => {
            let vals = args.iter().map(eval).collect::<Result<Vec<_>, _>>()?;
            functions::call(name, &vals).map_err(|e| e.message)?
        }
        E::Cast(a, aff) => convert::cast(&eval(a)?, *aff),
        E::Cmp(op, a, b) => {
            let (x, y) = (eval(a)?, eval(b)?);
            let (xa, ya) = (affinity(a), affinity(b));
            let null = matches!(x, Value::Null) || matches!(y, Value::Null);
            match *op {
                "IS" | "IS NOT" => {
                    let same = if null {
                        matches!(x, Value::Null) && matches!(y, Value::Null)
                    } else {
                        ops::compare(&x, xa, &y, ya, Collation::Binary) == Some(Ordering::Equal)
                    };
                    bool_value(Some(same == (*op == "IS")))
                }
                _ => bool_value(ops::compare(&x, xa, &y, ya, Collation::Binary).map(
                    |o| match *op {
                        "=" => o == Ordering::Equal,
                        "<>" => o != Ordering::Equal,
                        "<" => o == Ordering::Less,
                        "<=" => o != Ordering::Greater,
                        ">" => o == Ordering::Greater,
                        _ => o != Ordering::Less,
                    },
                )),
            }
        }
        E::Like(a, b) => {
            let (x, y) = (eval(a)?, eval(b)?);
            if matches!(x, Value::Null) || matches!(y, Value::Null) {
                Value::Null
            } else {
                let (t, p) = (convert::text_bytes(&x), convert::text_bytes(&y));
                bool_value(Some(
                    pattern::like(p.as_bytes(), t.as_bytes(), None).map_err(|e| e.message)?,
                ))
            }
        }
        E::Glob(a, b) => {
            let (x, y) = (eval(a)?, eval(b)?);
            if matches!(x, Value::Null) || matches!(y, Value::Null) {
                Value::Null
            } else {
                let (t, p) = (convert::text_bytes(&x), convert::text_bytes(&y));
                bool_value(Some(pattern::glob(p.as_bytes(), t.as_bytes())))
            }
        }
    })
}

fn o2_eval(db: &O2, sql: &str) -> Outcome {
    let (mut st, _) = db
        .prepare(&format!("SELECT {sql}"))
        .map_err(|e| e.message)?
        .ok_or_else(|| "no statement".to_string())?;
    match st.step().map_err(|e| e.message)? {
        Step::Row => Ok(st.column(0).to_owned()),
        Step::Done => Err("no row".into()),
    }
}

fn same(a: &Outcome, b: &Outcome) -> bool {
    match (a, b) {
        (Ok(Value::Real(x)), Ok(Value::Real(y))) => {
            x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan())
        }
        (Ok(x), Ok(y)) => x == y,
        (Err(x), Err(y)) => x == y,
        _ => false,
    }
}

fn show(o: &Outcome) -> String {
    match o {
        Ok(v) => format!("{}:{}", type_name_of(v), sql_literal(v)),
        Err(e) => format!("error {e:?}"),
    }
}

fn type_name_of(v: &Value) -> &'static str {
    match v.as_ref() {
        ValueRef::Null => "null",
        ValueRef::Integer(_) => "integer",
        ValueRef::Real(_) => "real",
        ValueRef::Text(_) => "text",
        ValueRef::Blob(_) => "blob",
    }
}

fn root(e: &E) -> String {
    match e {
        E::Lit(_) => "literal".into(),
        E::Bin(op, ..) => format!(
            "binary {}",
            BINS.iter()
                .find(|(o, _)| o == op)
                .map(|p| p.1)
                .unwrap_or("?")
        ),
        E::Un(op, _) => format!(
            "unary {}",
            UNS.iter()
                .find(|(o, _)| o == op)
                .map(|p| p.1)
                .unwrap_or("?")
        ),
        E::Fun(name, args) => match (*name, args.first()) {
            ("printf", Some(E::Lit(f))) => format!("printf {}", sql_literal(f)),
            _ => format!("{name}()"),
        },
        E::Cast(_, a) => format!("CAST AS {}", type_name(*a)),
        E::Cmp(op, ..) => format!("compare {op}"),
        E::Like(..) => "LIKE".into(),
        E::Glob(..) => "GLOB".into(),
    }
}

/// The smallest failing subexpression: descends while a child also fails.
fn shrink<'a>(db: &O2, e: &'a E) -> &'a E {
    let children: Vec<&E> = match e {
        E::Lit(_) => vec![],
        E::Bin(_, a, b) | E::Cmp(_, a, b) | E::Like(a, b) | E::Glob(a, b) => vec![a, b],
        E::Un(_, a) | E::Cast(a, _) => vec![a],
        E::Fun(_, args) => args.iter().collect(),
    };
    for c in children {
        if !same(&eval(c), &o2_eval(db, &sql(c))) {
            return shrink(db, c);
        }
    }
    e
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let seed: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let count: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(100_000);
    let db = match O2::open_in_memory() {
        Ok(db) => db,
        Err(e) => {
            eprintln!("o2-valuediff: {}", e.message);
            return ExitCode::FAILURE;
        }
    };
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut groups: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    let mut mismatches = 0usize;
    for _ in 0..count {
        let e = gen_expr(&mut rng, 3);
        let mine = eval(&e);
        let theirs = o2_eval(&db, &sql(&e));
        if same(&mine, &theirs) {
            continue;
        }
        mismatches += 1;
        let small = shrink(&db, &e);
        let g = groups.entry(root(small)).or_default();
        g.0 += 1;
        if g.1.len() < 3 {
            g.1.push(format!(
                "SELECT {}  -- mica {} / O2 {}",
                sql(small),
                show(&eval(small)),
                show(&o2_eval(&db, &sql(small)))
            ));
        }
    }
    for (k, (n, examples)) in &groups {
        println!("{n:>7}  {k}");
        for x in examples {
            println!("         {x}");
        }
    }
    println!(
        "o2-valuediff: seed {seed}, {count} expressions, {mismatches} mismatches in {} groups",
        groups.len()
    );
    if mismatches == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
