//! SQLite schema-SQL normalization (fileformat2 §2.6).
use crate::{ast::*, lexer::is_keyword};
use mica_types::{Affinity, Error, Result, ResultCode};

/// Reconstruct sqlite_schema.sql for a parsed CREATE TABLE/INDEX/VIEW/TRIGGER.
/// Supply the same SQL buffer whose offsets the statement contains. The normalized
/// head omits TEMP, IF NOT EXISTS and schema qualification; body spelling survives.
/// CTAS needs bound output columns: use schema_sql_ctas instead.
pub fn schema_sql(sql: &str, statement: &Stmt) -> Result<String> {
    let head = match &statement.kind {
        StmtKind::CreateTable(t) => {
            if matches!(t.body, TableBody::AsSelect(_)) {
                return Err(Error::new(
                    ResultCode::Error,
                    "CREATE TABLE AS SELECT requires resolved columns; use schema_sql_ctas",
                ));
            }
            "CREATE TABLE "
        }
        StmtKind::CreateIndex(i) => {
            if i.unique {
                "CREATE UNIQUE INDEX "
            } else {
                "CREATE INDEX "
            }
        }
        StmtKind::CreateView(_) => "CREATE VIEW ",
        StmtKind::CreateTrigger(_) => "CREATE TRIGGER ",
        _ => {
            return Err(Error::new(
                ResultCode::Error,
                "schema_sql requires a CREATE statement",
            ));
        }
    };
    let source = statement
        .schema_span
        .and_then(|s| s.text(sql))
        .ok_or_else(|| Error::new(ResultCode::Error, "invalid schema SQL source span"))?;
    let name = match &statement.kind {
        StmtKind::CreateTable(x) => &x.name,
        StmtKind::CreateIndex(x) => &x.name,
        StmtKind::CreateView(x) => &x.name,
        StmtKind::CreateTrigger(x) => &x.name,
        _ => return Err(Error::new(ResultCode::Error, "invalid CREATE statement")),
    };
    let token = name
        .name
        .span
        .text(sql)
        .ok_or_else(|| Error::new(ResultCode::Error, "invalid schema name source span"))?;
    let parsed = crate::lexer::tokenize(token)?;
    if parsed.len() != 1
        || parsed
            .first()
            .is_none_or(|t| t.dequoted() != name.name.value)
        || !source.starts_with(token)
    {
        return Err(Error::new(
            ResultCode::Error,
            "schema statement does not match SQL source",
        ));
    }
    Ok(format!("{head}{source}"))
}

/// Generate the canonical CTAS schema after binding. Names must be the engine's
/// finalized unique output names, and affinities the SELECT's inferred affinities.
/// Matches createTableStmt/identPut (sqlite3.c:122631–122744), including line wrapping.
pub fn schema_sql_ctas(table: &str, columns: &[(String, Affinity)]) -> Result<String> {
    if table.contains('\0') || columns.iter().any(|(n, _)| n.contains('\0')) {
        return Err(Error::new(ResultCode::Error, "NUL in schema identifier"));
    }
    if columns.is_empty() {
        return Err(Error::new(
            ResultCode::Error,
            "CREATE TABLE requires at least one column",
        ));
    }
    let estimate = columns.iter().fold(identifier_length(table), |n, (s, _)| {
        n.saturating_add(identifier_length(s) + 5)
    });
    let multiline = estimate >= 50;
    let mut out = format!("CREATE TABLE {}(", quoted(table));
    for (i, (name, affinity)) in columns.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if multiline {
            out.push_str("\n  ");
        }
        out.push_str(&quoted(name));
        out.push_str(match affinity {
            Affinity::Blob => "",
            Affinity::Text => " TEXT",
            Affinity::Numeric => " NUM",
            Affinity::Integer => " INT",
            Affinity::Real => " REAL",
        });
    }
    if multiline {
        out.push('\n');
    }
    out.push(')');
    Ok(out)
}

fn identifier_length(s: &str) -> usize {
    s.len()
        .saturating_add(s.bytes().filter(|&b| b == b'"').count())
        .saturating_add(2)
}
fn quoted(s: &str) -> String {
    if !s.is_empty()
        && !s.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !is_keyword(s)
    {
        s.to_owned()
    } else {
        format!("\"{}\"", s.replace('"', "\"\""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ctas_and_invalid_spans() {
        assert_eq!(
            schema_sql_ctas(
                "t",
                &[
                    ("a".into(), Affinity::Integer),
                    ("select".into(), Affinity::Text)
                ]
            )
            .unwrap(),
            "CREATE TABLE t(a INT,\"select\" TEXT)"
        );
        let stmt = crate::parse_one("CREATE TABLE t(a)").unwrap().unwrap().0;
        assert!(schema_sql("", &stmt).is_err());
        assert!(schema_sql("CREATE TABLE q(a)", &stmt).is_err());
    }
}
