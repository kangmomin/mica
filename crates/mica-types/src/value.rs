use crate::Bytes;

/// The five SQLite storage classes (`typeof()` results).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StorageClass {
    Null,
    Integer,
    Real,
    Text,
    Blob,
}

/// A dynamically typed SQL value.
///
/// `PartialEq` is *structural* (same storage class and same bits/bytes; `Real` compares by bit
/// pattern so `-0.0 != 0.0` and NaN equals itself). SQL comparison semantics — affinity,
/// collation, three-valued logic — live in the engine and in [`crate::Collation`], never here.
#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(Bytes),
    Blob(Bytes),
}

impl Value {
    /// Storage class of the value.
    pub fn storage_class(&self) -> StorageClass {
        match self {
            Value::Null => StorageClass::Null,
            Value::Integer(_) => StorageClass::Integer,
            Value::Real(_) => StorageClass::Real,
            Value::Text(_) => StorageClass::Text,
            Value::Blob(_) => StorageClass::Blob,
        }
    }

    /// Borrowed view of the value.
    pub fn as_ref(&self) -> ValueRef<'_> {
        match self {
            Value::Null => ValueRef::Null,
            Value::Integer(i) => ValueRef::Integer(*i),
            Value::Real(r) => ValueRef::Real(*r),
            Value::Text(t) => ValueRef::Text(t.as_bytes()),
            Value::Blob(b) => ValueRef::Blob(b.as_bytes()),
        }
    }

    /// REAL value; NaN becomes NULL as everywhere in SQLite (`sqlite3VdbeMemSetDouble`,
    /// sqlite3.c:83264). Producers of values (functions, arithmetic, decoding) use this.
    pub fn real(r: f64) -> Value {
        if r.is_nan() {
            Value::Null
        } else {
            Value::Real(r)
        }
    }

    /// TEXT value from a UTF-8 string.
    pub fn text(s: &str) -> Value {
        Value::Text(Bytes::from(s))
    }

    /// BLOB value from bytes.
    pub fn blob(b: &[u8]) -> Value {
        Value::Blob(Bytes::from(b))
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref() == other.as_ref()
    }
}

impl Eq for Value {}

/// Borrowed counterpart of [`Value`], used when decoding records without allocating.
#[derive(Clone, Copy, Debug)]
pub enum ValueRef<'a> {
    Null,
    Integer(i64),
    Real(f64),
    Text(&'a [u8]),
    Blob(&'a [u8]),
}

impl ValueRef<'_> {
    /// Owned copy.
    pub fn to_owned(self) -> Value {
        match self {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(i) => Value::Integer(i),
            ValueRef::Real(r) => Value::Real(r),
            ValueRef::Text(t) => Value::Text(Bytes::copy_from(t)),
            ValueRef::Blob(b) => Value::Blob(Bytes::copy_from(b)),
        }
    }

    /// Storage class of the value.
    pub fn storage_class(self) -> StorageClass {
        match self {
            ValueRef::Null => StorageClass::Null,
            ValueRef::Integer(_) => StorageClass::Integer,
            ValueRef::Real(_) => StorageClass::Real,
            ValueRef::Text(_) => StorageClass::Text,
            ValueRef::Blob(_) => StorageClass::Blob,
        }
    }
}

impl PartialEq for ValueRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ValueRef::Null, ValueRef::Null) => true,
            (ValueRef::Integer(a), ValueRef::Integer(b)) => a == b,
            (ValueRef::Real(a), ValueRef::Real(b)) => a.to_bits() == b.to_bits(),
            (ValueRef::Text(a), ValueRef::Text(b)) | (ValueRef::Blob(a), ValueRef::Blob(b)) => {
                a == b
            }
            _ => false,
        }
    }
}

impl Eq for ValueRef<'_> {}
