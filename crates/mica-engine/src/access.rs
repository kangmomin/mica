//! Conservative access paths. A probe only narrows candidates; WHERE is still evaluated.
use crate::{
    bind::{metadata, pair_collation, resolve},
    catalog::{self, Table},
    error,
    eval::Evaluator,
    query::{Scope, integer_limit},
};
use mica_sql::ast::*;
use mica_storage::{btree::SeekOp, vfs::Vfs};
use mica_types::{Result, Value, ops};

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn join_candidates(
        &mut self,
        item: &FromItem,
        columns: std::ops::Range<usize>,
        predicates: &[Expr],
        scopes: &[Scope<'_>],
    ) -> Result<Option<Vec<Vec<Value>>>> {
        let TableSource::Table(name) = &item.source else {
            return Ok(None);
        };
        let Some(table) = self.lookup_table(name)? else {
            return Ok(None);
        };
        if let Some(Indexed::By(name)) = &item.indexed {
            let index = self
                .state
                .schema(table.schema)
                .indexes(&table.name)
                .into_iter()
                .find(|index| catalog::same(&index.name, &name.value))
                .ok_or_else(crate::corrupt)?;
            // OP_OpenRead (sqlite3.c:96847) opens an INDEXED BY root even when
            // no equality probe narrows its scan. Check its kind at execution.
            self.state
                .database(table.schema)
                .index_cursor(index.root, &index.spec)?;
        }
        let mut terms: Vec<_> = predicates.iter().rev().collect();
        while let Some(expr) = terms.pop() {
            let ExprKind::Binary { op, left, right } = &expr.kind else {
                continue;
            };
            if *op == BinaryOp::And {
                terms.push(right);
                terms.push(left);
                continue;
            }
            let (column, probe, op) = if bound_probe(right, columns.clone(), scopes)? {
                (left.as_ref(), right.as_ref(), *op)
            } else if bound_probe(left, columns.clone(), scopes)? {
                (right.as_ref(), left.as_ref(), reverse(*op))
            } else {
                continue;
            };
            let Some(names) = column_names(column) else {
                continue;
            };
            let Some((0, position)) = resolve(names, scopes)? else {
                continue;
            };
            if !columns.contains(&position) {
                continue;
            }
            let position = position - columns.start;
            let Some(operation) = seek_op(op) else {
                continue;
            };
            let value = self.expr(probe, scopes, None)?;
            if position == table.columns.len() || Some(position) == table.rowid_alias {
                if let Ok(id) = integer_limit(value) {
                    let rows = self.rowid_candidates(&table, id, operation)?;
                    self.reads = true;
                    return Ok(Some(rows));
                }
                continue;
            }
            if op != BinaryOp::Eq || matches!(item.indexed, Some(Indexed::NotIndexed)) {
                continue;
            }
            let lm = metadata(column, scopes)?;
            let rm = metadata(probe, scopes)?;
            // sqlite3.c:108675 and datatype3 section 4.2: a numeric RHS can
            // convert stored TEXT/BLOB keys. Such probes must remain table scans.
            let numeric = |a| {
                matches!(
                    a,
                    Some(
                        mica_types::Affinity::Integer
                            | mica_types::Affinity::Real
                            | mica_types::Affinity::Numeric
                    )
                )
            };
            if numeric(rm.affinity) && !numeric(lm.affinity) {
                continue;
            }
            // sqlite3BinaryCompareCollSeq, sqlite3.c:108757-108785: commuting
            // a probe must not commute the written operands' collation precedence.
            let coll = pair_collation(&metadata(left, scopes)?, &metadata(right, scopes)?);
            let indexes = self.state.schema(table.schema).indexes(&table.name);
            for index in indexes {
                if index.predicate.is_some() {
                    continue;
                }
                if let Some(Indexed::By(n)) = &item.indexed
                    && !catalog::same(&n.value, &index.name)
                {
                    continue;
                }
                let key_column = index
                    .terms
                    .first()
                    .and_then(|t| catalog::column_name(&t.expr))
                    .and_then(|n| table.column_index(n));
                if key_column != Some(position)
                    || index
                        .spec
                        .fields
                        .first()
                        .is_none_or(|f| f.collation != coll)
                {
                    continue;
                }
                let (_, probe) =
                    ops::comparison_values(&Value::Null, lm.affinity, &value, rm.affinity);
                let mut c = self
                    .state
                    .database(table.schema)
                    .index_cursor(index.root, &index.spec)?;
                let mut valid = self.state.database(table.schema).seek_index(
                    &mut c,
                    std::slice::from_ref(&probe),
                    SeekOp::Eq,
                )?;
                let mut ids = Vec::new();
                while valid {
                    let mut key = Vec::new();
                    self.state
                        .database(table.schema)
                        .index_key(&mut c, &mut key)?;
                    if index
                        .spec
                        .compare_prefix(std::slice::from_ref(&probe), &key)
                        != std::cmp::Ordering::Equal
                    {
                        break;
                    }
                    ids.push(self.state.database(table.schema).rowid(&mut c)?);
                    valid = self.state.database(table.schema).next(&mut c)?;
                }
                ids.sort_unstable();
                let mut rows = Vec::new();
                for id in ids {
                    if let Some(row) = self.read_row(&table, id)? {
                        rows.push(row);
                    }
                }
                self.reads = true;
                return Ok(Some(rows));
            }
        }
        Ok(None)
    }
    pub(crate) fn validate_index_directive(&self, item: &FromItem) -> Result<()> {
        if let Some(Indexed::By(index)) = &item.indexed {
            let TableSource::Table(table) = &item.source else {
                return Err(error("INDEXED BY requires a table"));
            };
            let schema = self.object_schema(table, ObjectKind::Table)?;
            if let Some(schema) = schema {
                self.state.schema(schema).check_read(&index.value)?;
            }
            if !schema.is_some_and(|s| {
                self.state.schema(s).indexes.iter().any(|i| {
                    catalog::same(&i.name, &index.value)
                        && catalog::same(&i.table, &table.name.value)
                })
            }) {
                return Err(error(format!("no such index: {}", index.value)));
            }
        }
        Ok(())
    }
    pub(crate) fn index_rows(
        &mut self,
        table: &Table,
        index: &catalog::Index,
        backwards: bool,
    ) -> Result<Vec<Vec<Value>>> {
        // sqlite3.c:124822: index records append rowid to their declared keys.
        // OP_Prev (158195) reverses the entire order, including equal-key rowids.
        let mut cursor = self
            .state
            .database(table.schema)
            .index_cursor(index.root, &index.spec)?;
        let mut valid = if backwards {
            self.state.database(table.schema).last(&mut cursor)?
        } else {
            self.state.database(table.schema).first(&mut cursor)?
        };
        let mut rows = Vec::new();
        while valid {
            let id = self.state.database(table.schema).rowid(&mut cursor)?;
            if let Some(row) = self.read_row(table, id)? {
                rows.push(row);
            }
            valid = if backwards {
                self.state.database(table.schema).prev(&mut cursor)?
            } else {
                self.state.database(table.schema).next(&mut cursor)?
            };
        }
        Ok(rows)
    }
    fn rowid_candidates(&mut self, table: &Table, id: i64, op: SeekOp) -> Result<Vec<Vec<Value>>> {
        let mut c = self.state.database(table.schema).table_cursor(table.root)?;
        let mut valid = self
            .state
            .database(table.schema)
            .seek_rowid(&mut c, id, op)?;
        let backwards = matches!(op, SeekOp::Lt | SeekOp::Le);
        let mut rows = Vec::new();
        while valid {
            let rowid = self.state.database(table.schema).rowid(&mut c)?;
            if let Some(row) = self.read_row(table, rowid)? {
                rows.push(row);
            }
            if op == SeekOp::Eq {
                break;
            }
            valid = if backwards {
                self.state.database(table.schema).prev(&mut c)?
            } else {
                self.state.database(table.schema).next(&mut c)?
            };
        }
        if backwards {
            rows.reverse();
        }
        Ok(rows)
    }
}
fn seek_op(op: BinaryOp) -> Option<SeekOp> {
    match op {
        BinaryOp::Eq => Some(SeekOp::Eq),
        BinaryOp::Lt => Some(SeekOp::Lt),
        BinaryOp::Le => Some(SeekOp::Le),
        BinaryOp::Gt => Some(SeekOp::Gt),
        BinaryOp::Ge => Some(SeekOp::Ge),
        _ => None,
    }
}
fn reverse(op: BinaryOp) -> BinaryOp {
    match op {
        BinaryOp::Lt => BinaryOp::Gt,
        BinaryOp::Le => BinaryOp::Ge,
        BinaryOp::Gt => BinaryOp::Lt,
        BinaryOp::Ge => BinaryOp::Le,
        other => other,
    }
}
fn column_names(e: &Expr) -> Option<&[Name]> {
    match &e.kind {
        ExprKind::Identifier(n) => Some(n),
        ExprKind::Collate { expr, .. } | ExprKind::Parenthesized(expr) => column_names(expr),
        _ => None,
    }
}
fn bound_probe(e: &Expr, columns: std::ops::Range<usize>, scopes: &[Scope<'_>]) -> Result<bool> {
    Ok(match &e.kind {
        ExprKind::Literal(_) | ExprKind::Parameter(_) => true,
        ExprKind::Identifier(names) => {
            resolve(names, scopes)?.is_some_and(|(depth, i)| depth != 0 || !columns.contains(&i))
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Collate { expr, .. }
        | ExprKind::Parenthesized(expr) => bound_probe(expr, columns, scopes)?,
        _ => false,
    })
}
