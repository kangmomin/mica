//! SQLite's PRAGMA integrity program, layered over payload-opaque page diagnostics.
//! Each scan retains one record and each lookup descends a bounded B-tree path;
//! neither a table nor an index is materialized in memory.
use crate::{
    catalog::{self, Index, Schema, Table},
    eval::Evaluator,
    query::{Scope, table_fields},
};
use mica_sql::ast::*;
use mica_storage::{
    btree::{KeyField, Meta, TreeKind},
    record,
    vfs::Vfs,
};
use mica_types::{
    Affinity, Collation, Result, ResultCode, Value, cmp::raw_cmp, convert::apply_affinity, ops,
};
use std::cmp::Ordering;

// Concrete diagnostic operations supplement, but do not change, the frozen
// Btree/Diagnostics traits. Main and TEMP have different VFS type parameters.
macro_rules! database {
    ($eval:expr, $schema:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match $schema {
            Schema::Main => $eval.state.db.$method($($arg),*),
            Schema::Temp => $eval.state.temp_db.$method($($arg),*),
        }
    };
}

pub(super) struct Report {
    pub rows: Vec<String>,
    pub remaining: usize,
    halted: bool,
}
impl Report {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            rows: Vec::new(),
            remaining: limit,
            halted: false,
        }
    }
    pub(super) fn done(&self) -> bool {
        self.remaining == 0 || self.halted
    }
    fn emit(&mut self, message: String) {
        if !self.done() {
            self.rows.push(message);
            self.remaining -= 1;
        }
    }
    fn malformed_record(&mut self) {
        // OP_Column's op_column_corrupt jumps to the pragma's terminal row:
        // sqlite3.c:95749-95757,139829-139844. Other cursor failures remain errors.
        self.emit("database disk image is malformed".into());
        self.halted = true;
    }
}

struct Shape {
    without_rowid: bool,
    strict: bool,
    stored: Vec<usize>,
    virtuals: Vec<(usize, Expr)>,
    primary: Option<Index>,
}
impl Shape {
    fn new(table: &Table, indexes: &[Index]) -> Result<Self> {
        let (stmt, features) = Stmt::parse_schema(&table.sql)?.ok_or_else(crate::corrupt)?;
        let StmtKind::CreateTable(create) = stmt.kind else {
            return Err(crate::corrupt());
        };
        let TableBody::Columns { columns, .. } = create.body else {
            return Err(crate::corrupt());
        };
        let mut stored = Vec::new();
        let mut virtuals = Vec::new();
        for (i, column) in columns.into_iter().enumerate() {
            if let Some(expr) = column.constraints.into_iter().find_map(|c| match c.kind {
                ColumnConstraintKind::Generated {
                    expr,
                    stored: false,
                } => Some(expr),
                _ => None,
            }) {
                virtuals.push((i, expr));
            } else {
                stored.push(i);
            }
        }
        // Resolve virtual-column dependencies once, including forward references.
        let mut ordered = Vec::new();
        while !virtuals.is_empty() {
            let ready = virtuals
                .iter()
                .position(|(_, expr)| {
                    let mut nodes = vec![expr];
                    while let Some(node) = nodes.pop() {
                        if let Some(name) = catalog::column_name(node)
                            && virtuals
                                .iter()
                                .any(|(i, _)| catalog::same(&table.columns[*i].name, name))
                        {
                            return false;
                        }
                        nodes.extend(crate::bind::children(node));
                    }
                    true
                })
                .ok_or_else(|| crate::error("generated column loop"))?;
            ordered.push(virtuals.remove(ready));
        }
        let primary = if features.without_rowid {
            Some(
                indexes
                    .iter()
                    .find(|i| i.origin == "pk")
                    .cloned()
                    .ok_or_else(crate::corrupt)?,
            )
        } else {
            None
        };
        if let Some(pk) = &primary {
            let mut keys = Vec::new();
            for term in &pk.terms {
                let i = catalog::column_name(&term.expr)
                    .and_then(|n| table.column_index(n))
                    .ok_or_else(crate::corrupt)?;
                if !keys.contains(&i) {
                    keys.push(i);
                }
            }
            keys.extend(stored.into_iter().filter(|i| {
                !pk.terms.iter().any(|t| {
                    catalog::column_name(&t.expr).is_some_and(|n| table.column_index(n) == Some(*i))
                })
            }));
            stored = keys;
        }
        Ok(Self {
            without_rowid: features.without_rowid,
            strict: features.strict,
            stored,
            virtuals: ordered,
            primary,
        })
    }
    fn kind(&self) -> TreeKind {
        if self.without_rowid {
            TreeKind::Index
        } else {
            TreeKind::Table
        }
    }
}

/// sqliteHashFirst iteration, including sqlite_master and views. Rehashing at
/// ten names reverses the old list into buckets (sqlite3.c:36558-36778).
fn table_order(schema: Schema, entries: &[catalog::Entry]) -> Vec<String> {
    let mut names = vec![schema_table_name(schema).to_string()];
    let mut buckets: usize = 0;
    for entry in entries
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "table" | "view"))
    {
        let count = names.len() + 1;
        if count >= 10 && count > buckets.saturating_mul(2) {
            let next = (count * 2).min(64);
            if next != buckets {
                buckets = next;
                for name in std::mem::take(&mut names) {
                    catalog::hash_insert(&mut names, name, buckets);
                }
            }
        }
        catalog::hash_insert(&mut names, entry.name.clone(), buckets);
    }
    names
}

fn schema_table_name(schema: Schema) -> &'static str {
    match schema {
        Schema::Main => "sqlite_master",
        Schema::Temp => "sqlite_temp_master",
    }
}

fn schema_table(schema: Schema) -> Result<Table> {
    let sql = format!(
        "CREATE TABLE {}(type text,name text,tbl_name text,rootpage int,sql text)",
        schema_table_name(schema)
    );
    let (stmt, _) = Stmt::parse_schema(&sql)?.ok_or_else(crate::corrupt)?;
    let StmtKind::CreateTable(create) = stmt.kind else {
        return Err(crate::corrupt());
    };
    let (mut table, _) = catalog::table_definition(&create, &sql, 1)?;
    table.schema = schema;
    Ok(table)
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(super) fn check_integrity(
        &mut self,
        schema: Schema,
        selected: Option<&str>,
        quick: bool,
        report: &mut Report,
    ) -> Result<()> {
        self.state.database(schema).begin_read()?;
        let cat = self.state.schema(schema);
        let mut tables = cat.tables.clone();
        tables.push(schema_table(schema)?);
        let names = if let Some(name) = selected {
            vec![if [
                "sqlite_master",
                "sqlite_schema",
                "sqlite_temp_schema",
                "sqlite_temp_master",
            ]
            .iter()
            .any(|n| catalog::same(n, name))
            {
                schema_table_name(schema).into()
            } else {
                name.into()
            }]
        } else {
            table_order(schema, &cat.entries)
        };
        let mut checks = Vec::new();
        let mut roots = Vec::new();
        for name in names {
            let Some(table) = tables
                .iter()
                .find(|t| catalog::same(&t.name, &name))
                .cloned()
            else {
                continue;
            };
            let indexes = cat.constraint_indexes(&table.name);
            let shape = Shape::new(&table, &indexes)?;
            if !shape.without_rowid {
                roots.push(table.root);
            }
            roots.extend(indexes.iter().map(|i| i.root));
            checks.push((table, indexes, shape));
        }
        let physical = if selected.is_some() {
            database!(
                self,
                schema,
                integrity_check_partial(&roots, report.remaining)
            )?
        } else {
            self.state
                .database(schema)
                .integrity_check(&roots, report.remaining)?
        };
        if !physical.is_empty() {
            // OP_IntegrityCk (99684-99700) charges each defect, but returns one
            // newline-joined row (sqlite3Pragma,139451-139460).
            report.remaining = report.remaining.saturating_sub(physical.len());
            report.rows.push(format!(
                "*** in database {} ***\n{}",
                schema.name(),
                physical.join("\n")
            ));
        }
        let encoding = self.state.database(schema).meta(Meta::TextEncoding)? & 3;
        for (table, indexes, shape) in checks {
            if report.done() {
                break;
            }
            self.check_table(&table, &indexes, &shape, quick, encoding, report)?;
        }
        Ok(())
    }

    fn check_table(
        &mut self,
        table: &Table,
        indexes: &[Index],
        shape: &Shape,
        quick: bool,
        encoding: u32,
        report: &mut Report,
    ) -> Result<()> {
        let schema = table.schema;
        // sqlite3OpenTableAndIndices opens every root, including on quick_check.
        // A missing index/root is an execution error, not OP_Column's diagnostic.
        for index in indexes {
            let _ = database!(self, schema, integrity_first(index.root, TreeKind::Index))?;
        }
        let mut cursor = database!(self, schema, integrity_first(table.root, shape.kind()))?;
        let mut ordinal = 0u64;
        let mut expected_counts = vec![0u64; indexes.len()];
        let mut previous_primary: Option<Vec<Value>> = None;
        let fields = table_fields(table, None);
        let saved_sql = std::mem::replace(&mut self.sql, table.sql.clone());
        let result = (|| {
            while !report.done() {
                let Some((rowid, bytes)) = database!(self, schema, integrity_record(&cursor))?
                else {
                    break;
                };
                ordinal += 1;
                let columns = shape.stored.len()
                    - usize::from(
                        !shape.without_rowid
                            && shape
                                .stored
                                .last()
                                .is_some_and(|i| Some(*i) == table.rowid_alias),
                    );
                let (values, stored_types) = match decode_columns(&bytes, encoding, columns, false)
                {
                    Ok(decoded) => decoded,
                    Err(e) if e.code == ResultCode::Corrupt => {
                        report.malformed_record();
                        break;
                    }
                    Err(e) => return Err(e),
                };
                let mut row = table.record_values(rowid, Vec::new())?;
                let mut types = row.iter().map(value_type).collect::<Vec<_>>();
                for ((&column, value), stored_type) in
                    shape.stored.iter().zip(values).zip(stored_types)
                {
                    *types.get_mut(column).ok_or_else(crate::corrupt)? = stored_type;
                    let destination = row.get_mut(column).ok_or_else(crate::corrupt)?;
                    *destination = if table.rowid_alias == Some(column) {
                        Value::Integer(rowid)
                    } else if table
                        .columns
                        .get(column)
                        .is_some_and(|c| c.affinity == Affinity::Real)
                    {
                        if let Value::Integer(n) = value {
                            Value::Real(n as f64)
                        } else {
                            value
                        }
                    } else {
                        value
                    };
                }
                for (column, expr) in &shape.virtuals {
                    let value = self.with_date_time_context(
                        mica_types::datetime::DateTimeContext::GeneratedColumn,
                        |eval| {
                            eval.expr(
                                expr,
                                &[Scope {
                                    fields: &fields,
                                    values: &row,
                                }],
                                None,
                            )
                        },
                    )?;
                    row[*column] = apply_affinity(&value, table.columns[*column].affinity);
                    types[*column] = value_type(&row[*column]);
                }
                if !quick && let Some(primary) = &shape.primary {
                    let key = self
                        .index_key(table, primary, &row)?
                        .ok_or_else(crate::corrupt)?;
                    if let Some(previous) = &previous_primary
                        && compare(previous, &key, &primary.spec.fields, encoding) != Ordering::Less
                    {
                        report.emit(format!("row not in PRIMARY KEY order for {}", table.name));
                    }
                    previous_primary = Some(key);
                }
                // sqlite3Pragma,139565-139697: NOT NULL precedes type checking;
                // numeric affinity only rejects text that losslessly becomes numeric.
                for (i, column) in table.columns.iter().enumerate() {
                    if report.done() {
                        break;
                    }
                    if table.rowid_alias == Some(i) {
                        continue;
                    }
                    let value = row.get(i).ok_or_else(crate::corrupt)?;
                    let stored_type = *types.get(i).ok_or_else(crate::corrupt)?;
                    let required = column.not_null.is_some()
                        || (column.primary > 0 && (shape.without_rowid || shape.strict));
                    let problem = if required && matches!(value, Value::Null) {
                        Some("NULL".into())
                    } else if shape.strict && stored_type != 16 {
                        let ty = column.declared.to_ascii_uppercase();
                        let valid = match ty.as_str() {
                            "INT" | "INTEGER" => stored_type == 1,
                            "REAL" => stored_type & 3 != 0,
                            "TEXT" => stored_type == 4,
                            "BLOB" => stored_type == 8,
                            _ => true,
                        };
                        (!valid).then(|| format!("non-{}", if ty == "INT" { "INT" } else { &ty }))
                    } else if column.affinity == Affinity::Text && stored_type & 3 != 0 {
                        Some("NUMERIC".into())
                    } else if matches!(
                        column.affinity,
                        Affinity::Integer | Affinity::Real | Affinity::Numeric
                    ) && matches!(value, Value::Text(_))
                        && matches!(
                            apply_affinity(value, Affinity::Numeric),
                            Value::Integer(_) | Value::Real(_)
                        )
                    {
                        Some("TEXT".into())
                    } else {
                        None
                    };
                    if let Some(problem) = problem {
                        report.emit(format!("{problem} value in {}.{}", table.name, column.name));
                    }
                }
                if report.done() {
                    break;
                }
                // CHECK is outside the !isQuick guard in SQLite 3.45.1
                // (139699-139721). NULL passes; multiple failures produce one row.
                for (expr, _) in table.checks.iter().rev() {
                    if ops::truth(&self.with_date_time_context(
                        mica_types::datetime::DateTimeContext::Check,
                        |eval| {
                            eval.predicate_expr(
                                expr,
                                &[Scope {
                                    fields: &fields,
                                    values: &row,
                                }],
                                None,
                            )
                        },
                    )?) == Some(false)
                    {
                        report.emit(format!("CHECK constraint failed in {}", table.name));
                        break;
                    }
                }
                if !quick {
                    for (index, expected) in indexes.iter().zip(&mut expected_counts) {
                        if report.done() {
                            break;
                        }
                        if shape.without_rowid && index.origin == "pk" {
                            continue;
                        }
                        let Some(mut key) = self.index_key(table, index, &row)? else {
                            continue;
                        };
                        *expected += 1;
                        let mut spec = index.spec.fields.clone();
                        if let Some(primary) = &shape.primary {
                            let pk = self
                                .index_key(table, primary, &row)?
                                .ok_or_else(crate::corrupt)?;
                            for ((term, field), value) in
                                primary.terms.iter().zip(&primary.spec.fields).zip(pk)
                            {
                                let included =
                                    index.terms.iter().zip(&index.spec.fields).any(|(t, f)| {
                                        f.collation == field.collation
                                            && catalog::column_name(&t.expr)
                                                .zip(catalog::column_name(&term.expr))
                                                .is_some_and(|(a, b)| catalog::same(a, b))
                                    });
                                if !included {
                                    key.push(value);
                                    spec.push(*field);
                                }
                            }
                        } else {
                            key.push(Value::Integer(rowid));
                            spec.push(KeyField {
                                collation: Collation::Binary,
                                descending: false,
                            });
                        }
                        let mut found = database!(
                            self,
                            schema,
                            integrity_seek(index.root, |bytes| {
                                compare_record(bytes, &key, &spec, encoding)
                            })
                        )?;
                        let Some((_, bytes)) = database!(self, schema, integrity_record(&found))?
                        else {
                            report.emit(format!("row {ordinal} missing from index {}", index.name));
                            continue;
                        };
                        let stored = decode(&bytes, encoding, true)?;
                        if !shape.without_rowid && index_rowid(&bytes)? != rowid {
                            report.emit(format!(
                                "rowid not at end-of-record for row {ordinal} of index {}",
                                index.name
                            ));
                            continue;
                        }
                        let different = index.spec.fields.iter().zip(stored.iter().zip(&key)).any(
                            |(field, (a, b))| {
                                field.collation != Collation::Binary
                                    && !matches!(a, Value::Null)
                                    && !matches!(b, Value::Null)
                                    && raw_cmp(a.as_ref(), b.as_ref(), Collation::Binary)
                                        != Ordering::Equal
                            },
                        );
                        if different {
                            report.emit(format!(
                                "row {ordinal} values differ from index {}",
                                index.name
                            ));
                        }
                        if report.done() {
                            break;
                        }
                        if index.unique
                            && !key
                                .iter()
                                .take(index.terms.len())
                                .any(|v| matches!(v, Value::Null))
                            && database!(self, schema, integrity_next(&mut found))?
                            && let Some((_, next)) =
                                database!(self, schema, integrity_record(&found))?
                            && compare(
                                &decode(&next, encoding, true)?,
                                &key,
                                &index.spec.fields,
                                encoding,
                            ) != Ordering::Greater
                        {
                            report.emit(format!("non-unique entry in index {}", index.name));
                        }
                    }
                }
                if report.done() || !database!(self, schema, integrity_next(&mut cursor))? {
                    break;
                }
            }
            if !quick && !report.done() {
                for (index, expected) in indexes.iter().zip(expected_counts) {
                    if report.done() {
                        break;
                    }
                    if shape.without_rowid && index.origin == "pk" {
                        continue;
                    }
                    let actual =
                        database!(self, schema, integrity_count(index.root, TreeKind::Index))?;
                    if actual != expected {
                        report.emit(format!("wrong # of entries in index {}", index.name));
                    }
                }
            }
            Ok(())
        })();
        self.sql = saved_sql;
        result
    }
}

fn value_type(value: &Value) -> u8 {
    match value {
        Value::Integer(_) => 1,
        Value::Real(_) => 2,
        Value::Text(_) => 4,
        Value::Blob(_) => 8,
        Value::Null => 16,
    }
}

fn decode(bytes: &[u8], encoding: u32, index: bool) -> Result<Vec<Value>> {
    decode_columns(bytes, encoding, usize::MAX, index).map(|(values, _)| values)
}

fn decode_columns(
    bytes: &[u8],
    encoding: u32,
    columns: usize,
    index: bool,
) -> Result<(Vec<Value>, Vec<u8>)> {
    // OP_Column, sqlite3.c:95538-95654: only fields through the rightmost
    // accessed column are parsed. Extra record fields need not be interpreted;
    // an INTEGER PRIMARY KEY-only table does not read a payload at all.
    if columns == 0 || bytes.is_empty() || bytes.first() == Some(&0) {
        return Ok((Vec::new(), Vec::new()));
    }
    let (header, mut pos) = record::get_varint(bytes).ok_or_else(crate::corrupt)?;
    let header = usize::try_from(header).map_err(|_| crate::corrupt())?;
    if header < pos || header > bytes.len() {
        return Err(crate::corrupt());
    }
    let mut body = header;
    let mut values = Vec::new();
    let mut types = Vec::new();
    while pos < header && values.len() < columns {
        let (serial, width) =
            record::get_varint(bytes.get(pos..header).ok_or_else(crate::corrupt)?)
                .ok_or_else(crate::corrupt)?;
        pos += width;
        let length = match serial {
            0 | 8..=11 => 0,
            1..=4 => serial,
            5 => 6,
            6 | 7 => 8,
            _ => (serial - 12) / 2,
        };
        let length = usize::try_from(length).map_err(|_| crate::corrupt())?;
        let end = body.checked_add(length).ok_or_else(crate::corrupt)?;
        let data = bytes.get(body..end).ok_or_else(crate::corrupt)?;
        // sqlite3VdbeSerialGet accepts reserved 10/11 as NULL (88388-88400).
        // OP_IsType retains REAL's serial type even when a NaN reads as NULL.
        let (value, mask) = match serial {
            0 | 10 | 11 => (Value::Null, if index && serial == 11 { 32 } else { 16 }),
            1..=6 => {
                let mut n = [if data.first().is_some_and(|b| b & 128 != 0) {
                    255
                } else {
                    0
                }; 8];
                n.get_mut(8 - length..)
                    .ok_or_else(crate::corrupt)?
                    .copy_from_slice(data);
                (Value::Integer(i64::from_be_bytes(n)), 1)
            }
            7 => (
                Value::real(f64::from_be_bytes(
                    data.try_into().map_err(|_| crate::corrupt())?,
                )),
                2,
            ),
            8 | 9 => (Value::Integer((serial - 8) as i64), 1),
            _ if serial & 1 == 0 => (Value::blob(data), 8),
            _ if matches!(encoding, 2 | 3) => {
                let units = data.chunks_exact(2).map(|b| {
                    if encoding == 2 {
                        u16::from_le_bytes([b[0], b[1]])
                    } else {
                        u16::from_be_bytes([b[0], b[1]])
                    }
                });
                (
                    Value::text(
                        &char::decode_utf16(units)
                            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                            .collect::<String>(),
                    ),
                    4,
                )
            }
            _ => (Value::Text(mica_types::Bytes::copy_from(data)), 4),
        };
        values.push(value);
        types.push(mask);
        body = end;
    }
    if !index && pos == header && body != bytes.len() {
        return Err(crate::corrupt());
    }
    Ok((values, types))
}

fn compare_record(
    bytes: &[u8],
    key: &[Value],
    fields: &[KeyField],
    encoding: u32,
) -> Result<Ordering> {
    let (values, types) = decode_columns(bytes, encoding, key.len(), true)?;
    // sqlite3VdbeRecordCompareWithSkip, sqlite3.c:89048-89183: reserved
    // serial 10 compares as NULL, but 11 sorts between numeric and text keys.
    for ((field, (a, b)), mask) in fields.iter().zip(values.iter().zip(key)).zip(types) {
        let order = if mask == 32 {
            let order = if matches!(b, Value::Text(_) | Value::Blob(_)) {
                Ordering::Less
            } else {
                Ordering::Greater
            };
            if field.descending {
                order.reverse()
            } else {
                order
            }
        } else {
            compare(
                std::slice::from_ref(a),
                std::slice::from_ref(b),
                std::slice::from_ref(field),
                encoding,
            )
        };
        if order != Ordering::Equal {
            return Ok(order);
        }
    }
    Ok(Ordering::Equal)
}

fn index_rowid(bytes: &[u8]) -> Result<i64> {
    // sqlite3VdbeIdxRowid, sqlite3.c:89444-89504: the final serial type must
    // encode an integer, and its bytes are taken from the END of the payload.
    let (header, _) = record::get_varint(bytes).ok_or_else(crate::corrupt)?;
    if header < 3 || header > bytes.len() as u64 {
        return Err(crate::corrupt());
    }
    let serial = *bytes
        .get(
            usize::try_from(header)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .ok_or_else(crate::corrupt)?,
        )
        .ok_or_else(crate::corrupt)?;
    let length = match serial {
        1..=4 => serial as usize,
        5 => 6,
        6 => 8,
        8 => return Ok(0),
        9 => return Ok(1),
        _ => return Err(crate::corrupt()),
    };
    if bytes.len() - (header as usize) < length {
        return Err(crate::corrupt());
    }
    let value = bytes
        .get(bytes.len().checked_sub(length).ok_or_else(crate::corrupt)?..)
        .ok_or_else(crate::corrupt)?;
    let mut integer = [if value.first().is_some_and(|b| b & 128 != 0) {
        255
    } else {
        0
    }; 8];
    integer[8 - length..].copy_from_slice(value);
    Ok(i64::from_be_bytes(integer))
}

fn compare(a: &[Value], b: &[Value], fields: &[KeyField], encoding: u32) -> Ordering {
    for (field, (a, b)) in fields.iter().zip(a.iter().zip(b)) {
        // BINARY has one implementation per encoding (binCollFunc,
        // sqlite3.c:179139-179155); NOCASE/RTRIM are UTF-8 collations with conversion.
        let order = if matches!(encoding, 2 | 3)
            && field.collation == Collation::Binary
            && let (Value::Text(a), Value::Text(b)) = (a, b)
        {
            let encode = |bytes: &[u8]| {
                String::from_utf8_lossy(bytes)
                    .encode_utf16()
                    .flat_map(|u| {
                        if encoding == 2 {
                            u.to_le_bytes()
                        } else {
                            u.to_be_bytes()
                        }
                    })
                    .collect::<Vec<_>>()
            };
            encode(a.as_bytes()).cmp(&encode(b.as_bytes()))
        } else {
            raw_cmp(a.as_ref(), b.as_ref(), field.collation)
        };
        if order != Ordering::Equal {
            return if field.descending {
                order.reverse()
            } else {
                order
            };
        }
    }
    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Connection, Step};
    use mica_storage::btree::Btree;

    #[test]
    fn temp_diagnostics_follow_the_temp_schema_hash_order() {
        let db = Connection::open_in_memory().unwrap();
        for i in 0..12 {
            let sql = format!("CREATE TEMP TABLE t{i}(a CHECK(a>0))");
            let (mut stmt, _) = db.prepare(&sql).unwrap().unwrap();
            assert_eq!(stmt.step().unwrap(), Step::Done);
        }
        {
            let mut state = db.state.borrow_mut();
            let roots: Vec<_> = state.temp_catalog.tables.iter().map(|t| t.root).collect();
            let mut payload = Vec::new();
            record::encode(&[Value::Integer(-1)], 4, &mut payload);
            state.temp_db.begin_write().unwrap();
            for root in roots {
                let mut cursor = state.temp_db.table_cursor(root).unwrap();
                state
                    .temp_db
                    .table_insert(&mut cursor, 1, &payload)
                    .unwrap();
            }
            state.temp_db.commit().unwrap();
        }
        // O2: the same TEMP tables populated with ignore_check_constraints=ON,
        // then checked with it OFF, produce this order after the first rehash.
        // sqlite_temp_master participates in the hash even though it is valid.
        let expected = [11, 9, 8, 0, 1, 2, 3, 4, 10, 5, 6, 7]
            .map(|i| Value::text(&format!("CHECK constraint failed in t{i}")));
        for pragma in ["integrity_check", "quick_check"] {
            let sql = format!("PRAGMA temp.{pragma}");
            let (mut stmt, _) = db.prepare(&sql).unwrap().unwrap();
            for message in &expected {
                assert_eq!(stmt.step().unwrap(), Step::Row);
                assert_eq!(stmt.column(0).unwrap().to_owned(), *message);
            }
            assert_eq!(stmt.step().unwrap(), Step::Done);
        }
    }
}
