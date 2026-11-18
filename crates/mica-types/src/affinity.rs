/// Column affinity (SQLite datatype3 §3).
///
/// `Blob` is the affinity SQLite also calls "none": values are stored as given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Affinity {
    Blob,
    Text,
    Numeric,
    Integer,
    Real,
}

impl Affinity {
    /// Affinity of a column from its declared type.
    ///
    /// `None` means the column has no declared type (BLOB affinity). Otherwise `declared` is the
    /// type text as SQLite keeps it (dequoted) and the rules of `sqlite3AffinityType`
    /// (sqlite3.c:122217) apply: an ASCII case-insensitive scan where `INT` wins outright, then
    /// `CHAR`/`CLOB`/`TEXT`, then `BLOB`, then `REAL`/`FLOA`/`DOUB`; a declared type matching none
    /// of them, including an empty or blank one, is NUMERIC. The scan stops at a NUL byte.
    pub fn from_declared_type(declared: Option<&str>) -> Affinity {
        let Some(declared) = declared else {
            return Affinity::Blob;
        };
        let mut h: u32 = 0;
        let mut aff = Affinity::Numeric;
        for &x in declared.as_bytes() {
            if x == 0 {
                break;
            }
            h = (h << 8) | u32::from(x.to_ascii_lowercase());
            match &h.to_be_bytes() {
                b"char" | b"clob" | b"text" => aff = Affinity::Text,
                b"blob" if matches!(aff, Affinity::Numeric | Affinity::Real) => {
                    aff = Affinity::Blob
                }
                b"real" | b"floa" | b"doub" if aff == Affinity::Numeric => aff = Affinity::Real,
                [_, b'i', b'n', b't'] => return Affinity::Integer,
                _ => {}
            }
        }
        aff
    }
}

#[cfg(test)]
mod tests {
    use super::Affinity;

    #[test]
    fn datatype3_examples() {
        // The example table in datatype3 §3.1.1, including its documented traps.
        let cases = [
            ("INT", Affinity::Integer),
            ("INTEGER", Affinity::Integer),
            ("TINYINT", Affinity::Integer),
            ("UNSIGNED BIG INT", Affinity::Integer),
            ("INT8", Affinity::Integer),
            ("CHARACTER(20)", Affinity::Text),
            ("VARCHAR(255)", Affinity::Text),
            ("NATIVE CHARACTER(70)", Affinity::Text),
            ("CLOB", Affinity::Text),
            ("BLOB", Affinity::Blob),
            ("REAL", Affinity::Real),
            ("DOUBLE PRECISION", Affinity::Real),
            ("FLOAT", Affinity::Real),
            ("NUMERIC", Affinity::Numeric),
            ("DECIMAL(10,5)", Affinity::Numeric),
            ("BOOLEAN", Affinity::Numeric),
            ("DATE", Affinity::Numeric),
            ("FLOATING POINT", Affinity::Integer),
            ("STRING", Affinity::Numeric),
        ];
        for (decl, want) in cases {
            assert_eq!(Affinity::from_declared_type(Some(decl)), want, "{decl}");
        }
    }

    #[test]
    fn absent_versus_present_declarations() {
        // O2: inserting '42' stores text for an absent type, integer for "" and " ".
        assert_eq!(Affinity::from_declared_type(None), Affinity::Blob);
        for decl in ["", " ", "\t", "\u{a0}", "()"] {
            assert_eq!(
                Affinity::from_declared_type(Some(decl)),
                Affinity::Numeric,
                "{decl:?}"
            );
        }
    }

    #[test]
    fn scan_order_matches_sqlite() {
        let cases = [
            ("BLOBTEXT", Affinity::Text),
            ("TEXTBLOB", Affinity::Text),
            ("REALBLOB", Affinity::Blob),
            ("BLOBREAL", Affinity::Blob),
            ("TEXTREAL", Affinity::Text),
            ("REALTEXT", Affinity::Text),
            ("TEXTINT", Affinity::Integer),
            ("POINTER", Affinity::Integer),
            ("bInT", Affinity::Integer),
            ("TEXT\0INT", Affinity::Text),
        ];
        for (decl, want) in cases {
            assert_eq!(Affinity::from_declared_type(Some(decl)), want, "{decl}");
        }
    }
}
