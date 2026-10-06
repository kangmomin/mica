//! Streaming FROM loops; grouping, sorting and result rows retain SQLite storage classes.
use crate::{
    bind::{self, metadata},
    catalog::{self, Schema, Table, same},
    error,
    eval::Evaluator,
    expr::is_null,
};
use mica_sql::ast::*;
use mica_storage::vfs::Vfs;
use mica_types::{Affinity, Collation, Result, Value, cmp::raw_cmp, convert, ops};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, BinaryHeap, btree_map::Entry},
    rc::Rc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Field {
    pub name: String,
    pub declared: Option<String>,
    pub table: Option<String>,
    pub schema: Option<Schema>,
    pub affinity: Option<Affinity>,
    // sqlite3ExprDataType's possible numeric/text/blob result classes.
    pub data_type: u8,
    pub collation: Option<Collation>,
    pub explicit_collation: bool,
    pub hidden: bool,
    pub rowid: bool,
}
impl Field {
    pub(crate) fn unnamed() -> Self {
        Self {
            name: String::new(),
            declared: None,
            table: None,
            schema: None,
            affinity: None,
            data_type: 7,
            collation: None,
            explicit_collation: false,
            hidden: false,
            rowid: false,
        }
    }
    pub(crate) fn named(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::unnamed()
        }
    }
}
#[derive(Clone, Default)]
pub(crate) struct Relation {
    pub fields: Vec<Field>,
    pub rows: Vec<Vec<Value>>,
    pub failure: Option<mica_types::Error>,
    compound: Option<CompoundMetadata>,
}
#[derive(Clone)]
struct CompoundMetadata {
    source: Vec<Field>,
    rightmost: Vec<Field>,
}
/// Binding depends on field metadata, never on the current outer row's values.
/// Keep descriptions apart from OP_Once results: correlated queries can reuse
/// their description while still evaluating separately for every outer row.
pub(crate) struct QueryDescription {
    sql: String,
    span: Span,
    context: Option<Schema>,
    path: Vec<(String, Span)>,
    outer: Vec<Vec<Field>>,
    relation: Relation,
    reads: bool,
    tables: Vec<(Schema, u32)>,
}
impl Relation {
    pub(crate) fn compound_affinity(&self, left: &Field) -> Option<Affinity> {
        self.compound.as_ref()?;
        ops::comparison_affinity(left.affinity, self.comparison_field()?.affinity)
    }
    pub(crate) fn comparison_field(&self) -> Option<&Field> {
        // exprINAffinity and sqlite3ExprAffinity, sqlite3.c:111558,108389.
        self.compound
            .as_ref()
            .map_or(&self.fields, |c| &c.rightmost)
            .first()
    }
    fn make_source(&mut self) {
        if let Some(compound) = self.compound.take() {
            self.fields = compound.source;
        }
        for field in &mut self.fields {
            // A derived column's collation is inherited, not an outer COLLATE.
            field.explicit_collation = false;
            field.collation = Some(field.collation.unwrap_or(Collation::Binary));
        }
        self.restore_real_values();
    }
    fn restore_real_values(&mut self) {
        // sqlite3ColumnDefault/OP_RealAffinity,
        // sqlite3.c:152063-152084,94634: derived REAL columns restore integer
        // values from other compound arms without converting numeric text.
        for row in &mut self.rows {
            for (value, field) in row.iter_mut().zip(&self.fields) {
                if field.affinity == Some(Affinity::Real)
                    && let Value::Integer(n) = value
                {
                    *value = Value::Real(*n as f64);
                }
            }
        }
    }
}
pub(crate) struct CachedSubquery {
    sql: String,
    span: Span,
    mode: u8,
    context: Option<Schema>,
    path: Vec<(String, Span)>,
    reusable: bool,
    result: Option<Rc<Relation>>,
    first_null: Option<bool>,
    // Unresolved, materialized, or direct index with its descending flag.
    in_index: Option<Option<bool>>,
}
pub(crate) struct InRelation {
    pub relation: Rc<Relation>,
    pub null_on_miss: Option<bool>,
}

#[derive(Clone, Copy)]
pub(crate) struct Scope<'a> {
    pub fields: &'a [Field],
    pub values: &'a [Value],
}
#[derive(Clone)]
pub(crate) enum Projection {
    Column(usize),
    Expr(Expr),
}
#[derive(Clone)]
enum OrderExpr {
    Output(usize),
    Expr(Expr),
}
struct OrderKey {
    expr: OrderExpr,
    collation: Collation,
    descending: bool,
    nulls: Option<NullOrder>,
}
struct Output {
    values: Vec<Value>,
    keys: Vec<Value>,
}
struct SorterRow<'a> {
    output: Output,
    terms: &'a [OrderKey],
    sequence: usize,
}
impl PartialEq for SorterRow<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for SorterRow<'_> {}
impl PartialOrd for SorterRow<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for SorterRow<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_output(&self.output, &other.output, self.terms)
            .then_with(|| self.sequence.cmp(&other.sequence))
    }
}
#[derive(Default)]
struct RowWindow {
    offset: usize,
    count: Option<usize>,
    /// The window follows the query's ORDER BY: only a scan that already produces rows in that
    /// order may apply it (`RowidScan`), and then it sets `applied`.
    ordered: bool,
    applied: bool,
}
/// What `rowid_scan` checks: the ORDER BY of a query without aggregates (its resolved keys, its
/// terms as written and the result columns they may name), or the aggregates of an ungrouped
/// query without ORDER BY.
enum RowidShape<'a> {
    Order(&'a [OrderKey], &'a [OrderingTerm], &'a [Field]),
    MinMax(&'a [&'a Expr]),
}
/// How a query reads a table that SQLite can only scan in rowid order (`rowid_scan`).
#[derive(Clone, Copy)]
struct RowidScan {
    /// From the largest rowid down: ORDER BY rowid DESC, or max().
    descending: bool,
    /// min()/max() of the rowid: the first row that satisfies WHERE decides the result.
    first_only: bool,
}
struct CoreOptions<'a> {
    describe: bool,
    sort: bool,
    window: Option<&'a mut RowWindow>,
    sort_limit: Option<usize>,
    discard: bool,
    insert: Option<&'a crate::dml::InsertTarget>,
}

impl RowWindow {
    fn full(&self) -> bool {
        self.count == Some(0)
    }
    fn skip(&mut self) -> bool {
        if self.offset > 0 {
            self.offset -= 1;
            true
        } else {
            false
        }
    }
    fn take(&mut self) {
        if let Some(n) = &mut self.count {
            *n = n.saturating_sub(1);
        }
    }
    fn apply(&self, rows: &mut Vec<Vec<Value>>) {
        let skip = self.offset.min(rows.len());
        rows.drain(..skip);
        if let Some(n) = self.count {
            rows.truncate(n);
        }
    }
}

pub(crate) fn table_fields(table: &Table, alias: Option<&str>) -> Vec<Field> {
    let name = alias.unwrap_or(&table.name);
    let mut fields: Vec<_> = table
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| Field {
            name: c.name.clone(),
            declared: Some(if c.declared.is_empty() {
                "BLOB".into()
            } else {
                c.declared.clone()
            }),
            table: Some(name.into()),
            schema: Some(table.schema),
            affinity: Some(c.affinity),
            // sqlite3ExprCollSeq, sqlite3.c:108598: iColumn<0 has no collation.
            collation: (table.rowid_alias != Some(i)).then_some(c.collation),
            ..Field::unnamed()
        })
        .collect();
    fields.push(Field {
        name: table
            .rowid_alias
            .map_or("rowid", |i| table.columns[i].name.as_str())
            .into(),
        table: Some(name.into()),
        schema: Some(table.schema),
        affinity: Some(Affinity::Integer),
        rowid: true,
        ..Field::unnamed()
    });
    fields
}
pub(crate) fn scopes_with<'a>(
    fields: &'a [Field],
    values: &'a [Value],
    outer: &[Scope<'a>],
) -> Vec<Scope<'a>> {
    let mut scopes = vec![Scope { fields, values }];
    scopes.extend_from_slice(outer);
    scopes
}
pub(crate) fn compare_rows(a: &[Value], b: &[Value], fields: &[Field]) -> Ordering {
    for ((a, b), f) in a.iter().zip(b).zip(fields) {
        let c = raw_cmp(
            a.as_ref(),
            b.as_ref(),
            f.collation.unwrap_or(Collation::Binary),
        );
        if c != Ordering::Equal {
            return c;
        }
    }
    a.len().cmp(&b.len())
}
/// A row ordered by [`compare_rows`] under fixed per-column collations. Rows that the
/// DISTINCT, GROUP BY and compound searches treat as equal share one entry of an ordered set
/// or map, so a lookup is logarithmic rather than a scan of every key seen so far.
struct RowKey<'a>(Vec<Value>, &'a [Field]);
impl Ord for RowKey<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_rows(&self.0, &other.0, self.1)
    }
}
impl PartialOrd for RowKey<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for RowKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for RowKey<'_> {}

impl<V: Vfs> Evaluator<'_, V> {
    fn cached_site(&self, span: Span, mode: u8) -> Option<usize> {
        self.subqueries.iter().position(|c| {
            c.span == span
                && c.mode == mode
                && c.context == self.schema_context
                && c.sql == self.sql
                && c.path == self.view_path
        })
    }
    fn cache_site(&mut self, span: Span, mode: u8, reusable: bool) -> usize {
        let index = self.subqueries.len();
        self.subqueries.push(CachedSubquery {
            sql: self.sql.clone(),
            span,
            mode,
            context: self.schema_context,
            path: self.view_path.clone(),
            reusable,
            result: None,
            first_null: None,
            in_index: None,
        });
        index
    }
    pub(crate) fn subquery_result(
        &mut self,
        q: &Select,
        outer: &[Scope<'_>],
        mode: u8,
        snapshot: bool,
        indexed: bool,
    ) -> Result<Rc<Relation>> {
        // sqlite3.c:111659-111697: OP_Once lazily materializes an uncorrelated
        // RHS. Include every enclosing scope, not merely the current join mask.
        let site = if let Some(site) = self.cached_site(q.span, mode) {
            site
        } else {
            let mut reusable = true;
            for (depth, scope) in outer.iter().enumerate() {
                if scope.fields.is_empty() {
                    continue;
                }
                if self.select_dependencies(q, outer, depth, &vec![1; scope.fields.len()])? != 0 {
                    reusable = false;
                    break;
                }
            }
            self.cache_site(q.span, mode, reusable)
        };
        if let Some(result) = self.subqueries.get(site).and_then(|c| c.result.as_ref()) {
            return Ok(Rc::clone(result));
        }
        let result = Rc::new(match mode {
            0 if indexed && self.subqueries.get(site).is_some_and(|c| c.reusable) => {
                // Direct index access never executes the RHS sorter (111384-111399).
                let mut direct = q.clone();
                direct.order_by.clear();
                self.query(&direct, outer, false)?
            }
            0 => self.query(q, outer, false)?,
            1 => self.scalar_query(q, outer, false)?,
            _ => self.scalar_query(q, outer, true)?,
        });
        if let Some(c) = self.subqueries.get_mut(site)
            && c.reusable
            && snapshot
        {
            c.result = Some(Rc::clone(&result));
        }
        Ok(result)
    }
    pub(crate) fn in_query_result(
        &mut self,
        query: &Select,
        outer: &[Scope<'_>],
        left: &Field,
    ) -> Result<InRelation> {
        let mut index = if let Some(index) = self
            .cached_site(query.span, 0)
            .and_then(|site| self.subqueries.get(site))
            .and_then(|c| c.in_index)
        {
            index
        } else {
            self.in_query_index(query, left)?
        };
        let relation = self.subquery_result(
            query,
            outer,
            0,
            self.read_only || index.is_none(),
            index.is_some(),
        )?;
        if let Some(site) = self.cached_site(query.span, 0)
            && let Some(c) = self.subqueries.get_mut(site)
        {
            if !c.reusable {
                index = None;
            }
            c.in_index = Some(index);
        }
        let null_on_miss = self.in_null_flag(query.span, 0, index, &relation);
        Ok(InRelation {
            relation,
            null_on_miss,
        })
    }
    pub(crate) fn in_table_result(
        &mut self,
        name: &QualifiedName,
        outer: &[Scope<'_>],
        left: &Field,
    ) -> Result<InRelation> {
        let site = self
            .cached_site(name.span, 3)
            .unwrap_or_else(|| self.cache_site(name.span, 3, true));
        let index = if let Some(index) = self.subqueries.get(site).and_then(|c| c.in_index) {
            index
        } else {
            let index = self
                .lookup_table(name)?
                .and_then(|t| self.in_column_index(&t, 0, left));
            if let Some(c) = self.subqueries.get_mut(site) {
                c.in_index = Some(index);
            }
            index
        };
        let relation =
            if let Some(result) = self.subqueries.get(site).and_then(|c| c.result.as_ref()) {
                Rc::clone(result)
            } else {
                let result = Rc::new(self.table_source(name, None, outer, false)?);
                if (self.read_only || index.is_none())
                    && let Some(c) = self.subqueries.get_mut(site)
                {
                    c.result = Some(Rc::clone(&result));
                }
                result
            };
        let null_on_miss = self.in_null_flag(name.span, 3, index, &relation);
        Ok(InRelation {
            relation,
            null_on_miss,
        })
    }
    fn in_null_flag(
        &mut self,
        span: Span,
        mode: u8,
        index: Option<bool>,
        relation: &Relation,
    ) -> Option<bool> {
        let descending = index?;
        let site = self.cached_site(span, mode)?;
        if self.read_only
            && let Some(flag) = self.subqueries.get(site)?.first_null
        {
            return Some(flag);
        }
        // sqlite3.c:111221-111229,111475-111498,112195-112246: OP_Once
        // remembers a non-NULL first index key. Otherwise a miss rechecks the
        // current first key; a descending index puts NULLs after non-NULLs.
        let first_null = !relation.rows.is_empty()
            && if descending {
                relation
                    .rows
                    .iter()
                    .all(|row| row.first().is_some_and(is_null))
            } else {
                relation
                    .rows
                    .iter()
                    .any(|row| row.first().is_some_and(is_null))
            };
        let cached = self.subqueries.get_mut(site)?;
        Some(*cached.first_null.get_or_insert(first_null) && first_null)
    }
    fn in_query_index(&self, query: &Select, left: &Field) -> Result<Option<bool>> {
        // isCandidateForInOpt, sqlite3.c:111174-111210. ORDER BY and source
        // INDEXED directives do not prevent this direct IN-operator access.
        let SelectCore::Select(select) = &query.first else {
            return Ok(None);
        };
        if !query.compounds.is_empty()
            || query.limit.is_some()
            || select.distinct
            || select.where_clause.is_some()
            || !select.group_by.is_empty()
            || select.having.is_some()
            || select.from.len() != 1
            || select.columns.len() != 1
        {
            return Ok(None);
        }
        let mut item = &select.from[0];
        let mut alias = item.alias.as_ref();
        while let TableSource::Group(group) = &item.source {
            let [only] = group.as_slice() else {
                return Ok(None);
            };
            item = only;
            alias = alias.or(item.alias.as_ref());
        }
        let TableSource::Table(name) = &item.source else {
            return Ok(None);
        };
        let Some(table) = self.lookup_table(name)? else {
            return Ok(None);
        };
        let fields = table_fields(&table, alias.map(|n| n.value.as_str()));
        let column = match &select.columns[0] {
            ResultColumn::Star(_) | ResultColumn::TableStar(_, _) if table.columns.len() == 1 => 0,
            ResultColumn::Expr { expr, .. } => {
                let mut expr = expr;
                while let ExprKind::Parenthesized(inner) = &expr.kind {
                    expr = inner;
                }
                let ExprKind::Identifier(names) = &expr.kind else {
                    return Ok(None);
                };
                let scopes = [Scope {
                    fields: &fields,
                    values: &[],
                }];
                let Some((0, column)) = bind::resolve(names, &scopes)? else {
                    return Ok(None);
                };
                column
            }
            _ => return Ok(None),
        };
        Ok(self.in_column_index(&table, column, left))
    }
    fn in_column_index(&self, table: &Table, column: usize, left: &Field) -> Option<bool> {
        if column == table.columns.len() || table.rowid_alias == Some(column) {
            return Some(false);
        }
        let fields = table_fields(table, None);
        let right = fields.get(column)?;
        // sqlite3FindInIndex, sqlite3.c:111409-111488: compare affinity and
        // collation must permit the existing leading-column index.
        let numeric = |a| {
            matches!(
                a,
                Some(Affinity::Integer | Affinity::Real | Affinity::Numeric)
            )
        };
        if numeric(ops::comparison_affinity(left.affinity, right.affinity))
            && !numeric(right.affinity)
        {
            return None;
        }
        let indexes = self
            .state
            .schema(table.schema)
            .constraint_indexes(&table.name);
        indexes.into_iter().find_map(|index| {
            if !same(&index.table, &table.name)
                || index.predicate.is_some()
                || index.terms.len() >= 62
            {
                return None;
            }
            let term = index.terms.first()?;
            let name = catalog::column_name(&term.expr)?;
            let spec = index.spec.fields.first()?;
            // Keep rowid columns on the conservative scan when their absent
            // collation newly admits a non-BINARY descending IN index. Its NULL
            // shortcut (sqlite3.c:112195-112246) can lose the SQL NULL result.
            if spec.descending
                && left.collation.is_none()
                && left.affinity == Some(Affinity::Integer)
                && left.table.is_some()
                && spec.collation != Collation::Binary
            {
                return None;
            }
            (table.column_index(name) == Some(column)
                && spec.collation == bind::pair_collation(left, right))
            .then_some(spec.descending)
        })
    }
    pub(crate) fn query(
        &mut self,
        q: &Select,
        outer: &[Scope<'_>],
        describe: bool,
    ) -> Result<Relation> {
        self.query_mode(q, outer, describe, None, false, None)
    }
    pub(crate) fn query_to_insert(
        &mut self,
        q: &Select,
        target: &crate::dml::InsertTarget,
    ) -> Result<()> {
        self.query_mode(q, &[], false, None, false, Some(target))?;
        Ok(())
    }
    pub(crate) fn scalar_query(
        &mut self,
        q: &Select,
        outer: &[Scope<'_>],
        exists: bool,
    ) -> Result<Relation> {
        self.query_mode(q, outer, false, Some(1), exists, None)
    }
    fn query_mode(
        &mut self,
        q: &Select,
        outer: &[Scope<'_>],
        describe: bool,
        cap: Option<usize>,
        exists: bool,
        insert: Option<&crate::dml::InsertTarget>,
    ) -> Result<Relation> {
        if self.depth >= 64 {
            return Err(error("too many levels of subquery or view nesting"));
        }
        let frame = self.trigger.clone();
        let outer = crate::trigger::with_scope(outer, frame.as_deref());
        let outer = outer.as_ref();
        if describe
            && let Some(cached) = self.descriptions.iter().find(|c| {
                c.span == q.span
                    && c.context == self.schema_context
                    && c.sql == self.sql
                    && c.path == self.view_path
                    && c.outer.len() == outer.len()
                    && c.outer.iter().zip(outer).all(|(a, b)| a == b.fields)
            })
        {
            self.reads |= cached.reads;
            for table in &cached.tables {
                if !self.read_tables.contains(table) {
                    self.read_tables.push(*table);
                }
            }
            return Ok(cached.relation.clone());
        }
        let previous_tables = describe.then(|| std::mem::take(&mut self.read_tables));
        self.depth += 1;
        let result = self.query_inner(q, outer, describe, cap, exists, insert);
        self.depth -= 1;
        if describe && let Ok(relation) = &result {
            // sqlite3SelectPrep / SF_Resolved, sqlite3.c:148158-148179:
            // a resolved child is reused by validation and column metadata.
            self.descriptions.push(QueryDescription {
                sql: self.sql.clone(),
                span: q.span,
                context: self.schema_context,
                path: self.view_path.clone(),
                outer: outer.iter().map(|s| s.fields.to_vec()).collect(),
                relation: relation.clone(),
                reads: self.reads,
                tables: self.read_tables.clone(),
            });
        }
        if let Some(mut previous) = previous_tables {
            for table in std::mem::take(&mut self.read_tables) {
                if !previous.contains(&table) {
                    previous.push(table);
                }
            }
            self.read_tables = previous;
        }
        result
    }
    fn query_inner(
        &mut self,
        q: &Select,
        outer: &[Scope<'_>],
        describe: bool,
        cap: Option<usize>,
        exists: bool,
        insert: Option<&crate::dml::InsertTarget>,
    ) -> Result<Relation> {
        // convertCompoundSelectToSubquery, sqlite3.c:147236-147303:
        // ORDER BY is resolved against the compound before this rewrite, but
        // its comparisons then use the derived columns' leftmost collations.
        let converted = q
            .compounds
            .iter()
            .any(|(op, _)| *op != CompoundOp::UnionAll)
            && q.order_by
                .iter()
                .map(|t| catalog::explicit_collation(&t.expr))
                .collect::<Result<Vec<_>>>()?
                .iter()
                .any(Option::is_some);
        let mut window = RowWindow {
            offset: 0,
            count: cap,
            ..RowWindow::default()
        };
        if let Some(limit) = &q.limit {
            self.validate_expr(&limit.count, outer, false)?;
            if let Some(offset) = &limit.offset {
                self.validate_expr(offset, outer, false)?;
            }
            if !describe {
                let count = integer_limit(self.expr(&limit.count, outer, None)?)?;
                let offset = limit
                    .offset
                    .as_ref()
                    .map(|e| self.expr(e, outer, None).and_then(integer_limit))
                    .transpose()?
                    .unwrap_or(0)
                    .max(0);
                window.offset = usize::try_from(offset).unwrap_or(usize::MAX);
                if count >= 0 {
                    let n = usize::try_from(count).unwrap_or(usize::MAX);
                    window.count = Some(cap.map_or(n, |c| c.min(n)));
                }
            }
        }
        if !describe && window.full() {
            return self.query_mode(q, outer, true, None, false, None);
        }
        // LIMIT/implicit scalar LIMIT is consumed before unused result expressions.
        // sqlite3.c:142577 (codeOffset), 142864-142871 (inner-loop LIMIT).
        let simple = q.compounds.is_empty();
        let union_all = q
            .compounds
            .iter()
            .all(|(op, _)| *op == CompoundOp::UnionAll);
        let ordered = !q.order_by.is_empty() && !exists;
        let streaming = (!ordered && union_all) || (simple && insert.is_some());
        let core_insert = if streaming { insert } else { None };
        let discard = exists && union_all;
        // select_core applies this window itself when the scan is already in ORDER BY order.
        window.ordered = simple && ordered && insert.is_none() && !describe;
        // OP_OffsetLimit, sqlite3.c:100082-100100: overflow disables the cap.
        let sort_limit = if simple && ordered {
            window
                .count
                .and_then(|count| count.checked_add(window.offset))
                .filter(|&count| count <= i64::MAX as usize)
        } else {
            None
        };
        let mut result = self.core(
            &q.first,
            &q.order_by,
            outer,
            CoreOptions {
                describe,
                sort: simple && (!exists || describe),
                window: if streaming || window.ordered {
                    Some(&mut window)
                } else {
                    None
                },
                sort_limit,
                discard,
                insert: core_insert,
            },
        )?;
        if let Some(e) = result.failure.take() {
            if (!ordered && union_all) || window.applied {
                result.failure = Some(e);
                return Ok(result);
            } else {
                return Err(e);
            }
        }
        let mut arms = vec![(&q.first, result.fields.clone())];
        // multiSelectCollSeq, sqlite3.c:144258: one collation per result
        // column, selected across all arms, governs every set operation.
        for (_, core) in &q.compounds {
            let fields = self
                .core(
                    core,
                    &[],
                    outer,
                    CoreOptions {
                        describe: true,
                        sort: false,
                        window: None,
                        sort_limit: None,
                        discard: false,
                        insert: None,
                    },
                )?
                .fields;
            for (left, right) in result.fields.iter_mut().zip(&fields) {
                if left.collation.is_none() {
                    left.collation = right.collation;
                }
            }
            arms.push((core, fields));
        }
        if !simple {
            result.compound = Some(CompoundMetadata {
                source: subquery_columns(&arms),
                rightmost: arms
                    .last()
                    .map(|(_, fields)| fields.clone())
                    .unwrap_or_default(),
            });
        }
        for (op, core) in &q.compounds {
            let mut right = self.core(
                core,
                &[],
                outer,
                CoreOptions {
                    describe: describe || (streaming && window.full()),
                    sort: false,
                    window: if streaming { Some(&mut window) } else { None },
                    sort_limit: None,
                    discard,
                    insert: core_insert,
                },
            )?;
            if result.fields.len() != right.fields.len() {
                return Err(error(format!(
                    "SELECTs to the left and right of {} do not have the same number of result columns",
                    match op {
                        CompoundOp::Union | CompoundOp::UnionAll => "UNION",
                        CompoundOp::Intersect => "INTERSECT",
                        CompoundOp::Except => "EXCEPT",
                    }
                )));
            }
            if describe {
                continue;
            }
            if let Some(e) = right.failure.take() {
                if !ordered && union_all {
                    result.rows.extend(right.rows);
                    result.failure = Some(e);
                    return Ok(result);
                } else {
                    return Err(e);
                }
            }
            if *op != CompoundOp::UnionAll {
                // multiSelect/multiSelectOrderBy, sqlite3.c:144713,145129:
                // unordered set insertion retains the last equal key, whereas
                // the ordered merge emits the first equal row from each arm.
                for rows in [&mut result.rows, &mut right.rows] {
                    if !ordered || converted {
                        rows.reverse();
                    }
                    rows.sort_by(|a, b| compare_rows(a, b, &result.fields));
                    rows.dedup_by(|a, b| compare_rows(a, b, &result.fields) == Ordering::Equal);
                }
            }
            match op {
                CompoundOp::UnionAll => result.rows.extend(right.rows),
                CompoundOp::Union => {
                    // Both arms are sorted and free of duplicates (above), so one merge pass
                    // replaces the equal left row with the right one, as set insertion does.
                    let mut left = std::mem::take(&mut result.rows).into_iter().peekable();
                    let mut right_rows = right.rows.into_iter().peekable();
                    loop {
                        let order = match (left.peek(), right_rows.peek()) {
                            (Some(l), Some(r)) => compare_rows(l, r, &result.fields),
                            (Some(_), None) => Ordering::Less,
                            (None, Some(_)) => Ordering::Greater,
                            (None, None) => break,
                        };
                        match order {
                            Ordering::Less => result.rows.extend(left.next()),
                            Ordering::Equal => {
                                left.next();
                                result.rows.extend(right_rows.next());
                            }
                            Ordering::Greater => result.rows.extend(right_rows.next()),
                        }
                    }
                    result
                        .rows
                        .sort_by(|a, b| compare_rows(a, b, &result.fields));
                    result
                        .rows
                        .dedup_by(|a, b| compare_rows(a, b, &result.fields) == Ordering::Equal);
                }
                CompoundOp::Intersect | CompoundOp::Except => {
                    result.rows.retain(|row| {
                        right
                            .rows
                            .binary_search_by(|r| compare_rows(r, row, &result.fields))
                            .is_ok()
                            == (*op == CompoundOp::Intersect)
                    });
                    result
                        .rows
                        .sort_by(|a, b| compare_rows(a, b, &result.fields));
                    result
                        .rows
                        .dedup_by(|a, b| compare_rows(a, b, &result.fields) == Ordering::Equal);
                }
            }
        }
        if !simple && (!exists || describe) {
            let order = compound_order(&q.order_by, &arms);
            let fields = if converted {
                result
                    .compound
                    .as_ref()
                    .map_or(&result.fields, |c| &c.source)
            } else {
                &result.fields
            };
            let keys = self.order_keys(&order, fields, &[], &[], outer, true)?;
            if !describe {
                let mut output = Vec::new();
                for row in result.rows {
                    let k = self.order_values(&keys, &row, outer, None)?;
                    output.push(Output {
                        values: row,
                        keys: k,
                    });
                }
                sort_outputs(&mut output, &keys);
                result.rows = output.into_iter().map(|o| o.values).collect();
            }
        }
        if !describe && !streaming && !window.applied {
            window.apply(&mut result.rows);
        }
        if converted && let Some(compound) = &mut result.compound {
            compound.rightmost = compound.source.clone();
            result.fields = compound.source.clone();
            result.restore_real_values();
        }
        if !describe
            && !streaming
            && let Some(target) = insert
        {
            for row in std::mem::take(&mut result.rows) {
                self.insert_row(target, row)?;
            }
        }
        Ok(result)
    }
    fn core(
        &mut self,
        core: &SelectCore,
        order: &[OrderingTerm],
        outer: &[Scope<'_>],
        options: CoreOptions<'_>,
    ) -> Result<Relation> {
        let CoreOptions {
            describe,
            sort,
            window,
            sort_limit,
            discard,
            insert,
        } = options;
        match core {
            SelectCore::Values(rows) => {
                let mut window = window.filter(|w| !w.ordered);
                for row in rows {
                    catalog::check_column_count(row.len(), "result set")?;
                }
                let count = rows.first().map_or(0, Vec::len);
                let mut relation = Relation {
                    fields: (1..=count)
                        .map(|i| Field::named(&format!("column{i}")))
                        .collect(),
                    rows: Vec::new(),
                    failure: None,
                    compound: None,
                };
                for row in rows {
                    if row.len() != count {
                        return Err(error("all VALUES must have the same number of terms"));
                    }
                    for e in row {
                        self.validate_expr(e, outer, false)?;
                    }
                    if !describe {
                        if let Some(w) = window.as_deref_mut() {
                            if w.full() || w.skip() {
                                continue;
                            }
                            w.take();
                        }
                        let values = if discard {
                            Ok(vec![Value::Null; count])
                        } else {
                            row.iter()
                                .map(|e| self.expr(e, outer, None))
                                .collect::<Result<_>>()
                        };
                        match values {
                            Ok(values) => {
                                if let Some(target) = insert {
                                    self.insert_row(target, values)?;
                                } else {
                                    relation.rows.push(values);
                                }
                            }
                            Err(e) if self.partial_results && self.depth == 1 => {
                                relation.failure = Some(e);
                                return Ok(relation);
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
                Ok(relation)
            }
            SelectCore::Select(q) => self.select_core(
                q,
                order,
                outer,
                CoreOptions {
                    describe,
                    sort,
                    window,
                    sort_limit,
                    discard,
                    insert,
                },
            ),
        }
    }
    fn select_core(
        &mut self,
        q: &SelectQuery,
        order: &[OrderingTerm],
        outer: &[Scope<'_>],
        options: CoreOptions<'_>,
    ) -> Result<Relation> {
        let CoreOptions {
            describe,
            sort,
            mut window,
            sort_limit,
            discard,
            insert,
        } = options;
        let mut input = self.join_plan(&q.from, outer)?;
        let scopes = scopes_with(&input.fields, &[], outer);
        let (fields, projections) = self.projections(&q.columns, &input.fields, &scopes)?;
        let mut predicate = q.where_clause.clone();
        if let Some(e) = &mut predicate {
            expand_aliases(e, &fields, &projections, &input.fields, &scopes)?;
            self.validate_expr(e, &scopes, false)?;
        }
        let mut group_by = q.group_by.clone();
        // resolveOrderGroupBy, sqlite3.c:107755-107758.
        if group_by.len() > catalog::MAX_COLUMNS {
            return Err(error("too many terms in GROUP BY clause"));
        }
        let mut position_error = None;
        for (i, e) in group_by.iter_mut().enumerate() {
            if let Some(position) = result_position(strip_collate(e)) {
                if position < 1 || position as u64 > fields.len() as u64 {
                    let err = error(format!(
                        "{} GROUP BY term out of range - should be between 1 and {}",
                        ordinal(i + 1),
                        fields.len()
                    ));
                    // resolveOrderGroupBy, sqlite3.c:107854-107883: name
                    // resolution and u16 bounds precede result-width checks.
                    if (1..=0xffff).contains(&position) {
                        position_error.get_or_insert(err);
                        continue;
                    }
                    return Err(err);
                }
                let projection =
                    projection_expr(&projections[position as usize - 1], &input.fields)?;
                replace_order_expression(e, projection);
            } else {
                expand_aliases(e, &fields, &projections, &input.fields, &scopes)?;
                self.validate_expr(e, &scopes, true)?;
            }
        }
        if let Some(err) = position_error {
            return Err(err);
        }
        for (e, original) in group_by.iter().zip(&q.group_by) {
            let mut aggregates = Vec::new();
            bind::aggregates(e, &mut aggregates)?;
            if !aggregates.is_empty() {
                if result_position(strip_collate(original)).is_some()
                    && catalog::term_collation(original)?.is_some()
                    && let Some(Expr {
                        kind: ExprKind::Function(f),
                        ..
                    }) = aggregates.first()
                {
                    // resolveAlias/ExprCodeTarget, sqlite3.c:106201,113115:
                    // a positional COLLATE wrapper reaches the unbound aggregate diagnostic.
                    return Err(error(format!("misuse of aggregate: {}()", f.name.value)));
                }
                // sqlite3.c:108085-108099: GROUP BY disallows aggregate expressions.
                return Err(error(
                    "aggregate functions are not allowed in the GROUP BY clause",
                ));
            }
            self.validate_expr(e, &scopes, false)?;
        }
        let mut having = q.having.clone();
        if let Some(e) = &mut having {
            expand_aliases(e, &fields, &projections, &input.fields, &scopes)?;
            self.validate_expr(e, &scopes, true)?;
        }
        if !group_by.is_empty()
            && let Some(e) = &mut having
        {
            having_to_where(e, &group_by, &scopes, &mut predicate)?;
        }
        let keys = self.order_keys(
            if sort { order } else { &[] },
            &fields,
            &projections,
            &input.fields,
            &scopes,
            false,
        )?;
        let mut aggregate_exprs = Vec::new();
        for p in &projections {
            if let Projection::Expr(e) = p {
                bind::aggregates(e, &mut aggregate_exprs)?;
            }
        }
        if let Some(e) = &having {
            bind::aggregates(e, &mut aggregate_exprs)?;
        }
        for key in &keys {
            if let OrderExpr::Expr(e) = &key.expr {
                bind::aggregates(e, &mut aggregate_exprs)?;
            }
        }
        let grouped = !aggregate_exprs.is_empty() || !group_by.is_empty();
        if having.is_some() && !grouped {
            return Err(error("HAVING clause on a non-aggregate query"));
        }
        if describe {
            return Ok(Relation {
                fields,
                rows: Vec::new(),
                failure: None,
                compound: None,
            });
        }
        let ordered_groups = insert.is_some()
            && grouping_orders_result(&group_by, &keys, &projections, &input.fields, &scopes)?;
        let group_order = self.group_order(
            q,
            &group_by,
            &mut input,
            outer,
            if sort { order } else { &[] },
        )?;
        let group_order = if ordered_groups {
            Some(keys.iter().map(|k| k.descending).collect())
        } else {
            group_order
        };
        let ordered_source = !grouped
            && self.ordering_source(q, &keys, &projections, &mut input, outer, insert.is_some())?;
        let emit_directly =
            insert.is_some() && (keys.is_empty() || ordered_source || ordered_groups);
        let mut sort_window = if insert.is_some() && !emit_directly {
            window.take()
        } else {
            None
        };
        input.schedule(self, predicate.as_ref(), outer)?;
        let input_fields = input.fields.clone();
        let mut cursor = JoinCursor::new(input);
        // sqlite3.c:150201-150240: ungrouped aggregates step directly inside
        // the WHERE loop. Keep write statements' snapshot/source rules intact.
        // Windows are rejected by the parser; DISTINCT/ordered aggregates and
        // multi-table sources retain their existing materialized input paths.
        cursor.stream_table = self.read_only
            && q.from.len() == 1
            && matches!(q.from[0].source, TableSource::Table(_))
            && group_by.is_empty()
            && !q.distinct
            && aggregate_exprs.iter().all(|e| {
                matches!(&e.kind, ExprKind::Function(f) if !f.distinct && f.order_by.is_empty())
            });
        // An ORDER BY led by the rowid needs no sorter, and min()/max() of the rowid stops at the
        // first row, when SQLite's only plan is a rowid-order scan (rowid_scan). Only a simple
        // SELECT (`sort`) of the statement itself qualifies: below the top level SQLite may drop
        // its ORDER BY (sqlite3.c:149215-149245), push an outer WHERE into it (146939-146940),
        // give it an automatic index (165974, 166003-166007), propagate an enclosing WHERE's
        // constants into it (146733-146742) or resolve its names to an enclosing query's aliases
        // (106758-106805). wherePathSatisfiesOrderBy, 165517-165519: at most 63 terms.
        let shape =
            if !cursor.stream_table || !sort || insert.is_some() || discard || self.depth > 1 {
                None
            } else if !grouped && !keys.is_empty() && order.len() < 64 {
                Some(RowidShape::Order(&keys, order, &fields))
            } else if grouped && group_by.is_empty() && having.is_none() && order.is_empty() {
                Some(RowidShape::MinMax(&aggregate_exprs))
            } else {
                None
            };
        let scan = match shape {
            Some(shape) => {
                self.rowid_scan(q, &cursor.plan, &projections, &input_fields, shape, outer)?
            }
            None => None,
        };
        let ordered_scan = scan.is_some_and(|s| !s.first_only);
        if let Some(s) = scan {
            cursor.reverse = s.descending;
            cursor.first_only = s.first_only;
        }
        if window.as_ref().is_some_and(|w| w.ordered) {
            if ordered_scan {
                if let Some(w) = window.as_deref_mut() {
                    w.applied = true;
                }
            } else {
                window = None;
            }
        }
        let bounded_sort = if cursor.stream_table && !grouped && !ordered_source && !ordered_scan {
            if let Some(capacity) = sort_limit {
                self.deferred_sort_keys(q, &keys, &projections, &input_fields, outer)?
                    .map(|keys| (capacity, keys))
            } else {
                None
            }
        } else {
            None
        };
        let input = Relation {
            fields: input_fields,
            ..Relation::default()
        };
        let mut output = Vec::new();
        let mut sorter: BinaryHeap<SorterRow<'_>> = BinaryHeap::new();
        let mut sequence = 0usize;
        let evaluation = (|| {
            let mut distinct_rows = BTreeSet::new();
            if grouped {
                let groups = self.aggregate_rows(
                    &mut cursor,
                    &group_by,
                    &aggregate_exprs,
                    &input.fields,
                    outer,
                    group_order.as_deref(),
                )?;
                for group in groups {
                    if window.as_ref().is_some_and(|w| w.full()) {
                        break;
                    }
                    let (aggs, row) = group.finish()?;
                    let scopes = scopes_with(&input.fields, &row, outer);
                    if let Some(e) = &having
                        && ops::truth(&self.predicate_expr(e, &scopes, Some(&aggs))?) != Some(true)
                    {
                        continue;
                    }
                    if !q.distinct && window.as_deref_mut().is_some_and(|w| w.skip()) {
                        continue;
                    }
                    let values = if discard {
                        vec![Value::Null; fields.len()]
                    } else {
                        self.project(&projections, &row, &scopes, Some(&aggs))?
                    };
                    if q.distinct
                        && !discard
                        && !distinct_rows.insert(RowKey(values.clone(), &fields))
                    {
                        continue;
                    }
                    if q.distinct && window.as_deref_mut().is_some_and(|w| w.skip()) {
                        continue;
                    }
                    if let Some(w) = window.as_deref_mut() {
                        w.take();
                    }
                    let order_values = self.order_values(&keys, &values, &scopes, Some(&aggs))?;
                    if emit_directly && let Some(target) = insert {
                        self.insert_row(target, values)?;
                    } else {
                        output.push(Output {
                            values,
                            keys: order_values,
                        });
                    }
                }
            } else {
                while !window.as_ref().is_some_and(|w| w.full()) {
                    let Some(row) = cursor.next(self, outer)? else {
                        break;
                    };
                    let scopes = scopes_with(&input.fields, &row, outer);
                    if !q.distinct && window.as_deref_mut().is_some_and(|w| w.skip()) {
                        continue;
                    }
                    // pushOntoSorter, sqlite3.c:142530-142556: reject a later
                    // equal/worse key before evaluating its result expressions.
                    // Admitted rows are projected now, even if later displaced.
                    let early_keys = if let Some((capacity, early)) = &bounded_sort {
                        let candidate = Output {
                            values: Vec::new(),
                            keys: self.order_values(early, &[], &scopes, None)?,
                        };
                        if sorter.len() >= *capacity
                            && sorter.peek().is_some_and(|worst| {
                                compare_output(&candidate, &worst.output, &keys) != Ordering::Less
                            })
                        {
                            continue;
                        }
                        Some(candidate.keys)
                    } else {
                        None
                    };
                    let values = if discard {
                        vec![Value::Null; fields.len()]
                    } else {
                        self.project(&projections, &row, &scopes, None)?
                    };
                    if q.distinct
                        && !discard
                        && !distinct_rows.insert(RowKey(values.clone(), &fields))
                    {
                        continue;
                    }
                    if q.distinct && window.as_deref_mut().is_some_and(|w| w.skip()) {
                        continue;
                    }
                    if let Some(w) = window.as_deref_mut() {
                        w.take();
                    }
                    // Without a sorter SQLite never evaluates the ORDER BY keys.
                    let order_values = match early_keys {
                        Some(keys) => keys,
                        None if ordered_scan => Vec::new(),
                        None => self.order_values(&keys, &values, &scopes, None)?,
                    };
                    if emit_directly && let Some(target) = insert {
                        self.insert_row(target, values)?;
                    } else if let Some((capacity, _)) = &bounded_sort {
                        if sorter.len() >= *capacity {
                            sorter.pop();
                        }
                        sorter.push(SorterRow {
                            output: Output {
                                values,
                                keys: order_values,
                            },
                            terms: &keys,
                            sequence,
                        });
                        sequence = sequence.saturating_add(1);
                    } else {
                        output.push(Output {
                            values,
                            keys: order_values,
                        });
                    }
                }
            }
            Ok::<(), mica_types::Error>(())
        })();
        if let Err(e) = evaluation {
            if self.partial_results && self.depth == 1 && (keys.is_empty() || ordered_scan) {
                return Ok(Relation {
                    fields,
                    rows: output.into_iter().map(|o| o.values).collect(),
                    failure: Some(e),
                    compound: None,
                });
            }
            return Err(e);
        }
        if bounded_sort.is_some() {
            output = sorter
                .into_sorted_vec()
                .into_iter()
                .map(|r| r.output)
                .collect();
        }
        if !ordered_scan {
            sort_outputs(&mut output, &keys);
        }
        if let Some(target) = insert {
            for row in output {
                if let Some(w) = sort_window.as_deref_mut() {
                    if w.full() || w.skip() {
                        continue;
                    }
                    w.take();
                }
                self.insert_row(target, row.values)?;
            }
            return Ok(Relation {
                fields,
                ..Relation::default()
            });
        }
        Ok(Relation {
            fields,
            rows: output.into_iter().map(|o| o.values).collect(),
            failure: None,
            compound: None,
        })
    }
    /// The scan order of a one-table query when SQLite's only plan for it is a full scan in rowid
    /// order and Mica tests its WHERE in the same per-row order (the fix33 conditions):
    /// - a rowid table without any index: every other access path needs an index or a rowid term
    ///   (sqlite3.c:164492-164514, 165232-165331);
    /// - no WHERE name for the rowid: no rowid seek, IN loop (160888-160902, 111502-111517) or
    ///   multi-index OR;
    /// - no column named like the rowid, which Mica's result names confuse with it (`rowid_named`);
    /// - only expressions whose evaluation both engines share row by row in WHERE, result columns
    ///   and ORDER BY keys (`audited`): no subquery, so no correlated term moves last
    ///   (158575-158651) and no aggregate inside one belongs to this query (107383-107399);
    /// - no cacheable term ahead of its WHERE position (`JoinLoop::reordered`);
    /// - nothing SQLite evaluates beyond such a scan: WHERE constant propagation
    ///   (`propagates_constant`), COLLATE in a branch (`collate_in_branch`,
    ///   `collated_condition`), a constant concatenation computed before the scan
    ///   (`constant_concat`), a name SQLite resolves to a constant where Mica binds it
    ///   (`bound_truth_name`, `never_null_test`), or a name bound to no column that SQLite may
    ///   resolve to a result alias where Mica does not, or the reverse (`alias_dependent`).
    ///
    /// Then an ORDER BY whose keys pass `rowid_order` needs no sorter, and min()/max() of the
    /// rowid (`rowid_minmax`) is decided by the first row.
    fn rowid_scan(
        &self,
        q: &SelectQuery,
        plan: &JoinPlan,
        projections: &[Projection],
        fields: &[Field],
        shape: RowidShape<'_>,
        outer: &[Scope<'_>],
    ) -> Result<Option<RowidScan>> {
        let ([item], [l]) = (q.from.as_slice(), plan.loops.as_slice()) else {
            return Ok(None);
        };
        let TableSource::Table(name) = &item.source else {
            return Ok(None);
        };
        if matches!(item.indexed, Some(Indexed::By(_))) || l.reordered {
            return Ok(None);
        }
        let Some(table) = self.lookup_table(name)? else {
            return Ok(None);
        };
        if !self
            .state
            .schema(table.schema)
            .indexes(&table.name)
            .is_empty()
            || rowid_named(&table)
        {
            return Ok(None);
        }
        let scopes = scopes_with(fields, &[], outer);
        let (keys, written, results) = match shape {
            RowidShape::Order(keys, written, results) => (keys, written, results),
            RowidShape::MinMax(_) => (&[][..], &[][..], &[][..]),
        };
        let keys = keys
            .iter()
            .map(|k| match &k.expr {
                OrderExpr::Expr(e) => Ok(e.clone()),
                OrderExpr::Output(i) => {
                    projection_expr(projections.get(*i).ok_or_else(crate::corrupt)?, fields)
                }
            })
            .collect::<Result<Vec<_>>>()?;
        // The plan holds the WHERE terms: no HAVING or ON term reaches a qualifying query.
        let terms: Vec<&Expr> = (plan.constants.iter())
            .chain(&l.local)
            .chain(&l.filters)
            .chain(&l.on)
            .collect();
        let outputs: Vec<&Expr> = projections
            .iter()
            .filter_map(|p| match p {
                Projection::Expr(e) => Some(e),
                Projection::Column(_) => None,
            })
            .collect();
        let evaluated = || terms.iter().chain(&outputs).copied();
        // An ORDER BY term is resolved as written before it is matched to a result column
        // (resolveOrderGroupBy, sqlite3.c:107865-107872), and `expr_equivalent` ignores a scalar
        // function's ORDER BY.
        let written_keys = written.iter().map(|t| &t.expr);
        for e in evaluated().chain(&keys).chain(written_keys) {
            if !audited(e, &table, &scopes)? {
                return Ok(None);
            }
        }
        if alias_dependent(q, written, results, &scopes)? {
            return Ok(None);
        }
        for e in &terms {
            if names_rowid(e, &table, &scopes)? {
                return Ok(None);
            }
        }
        // Rewrites and phases in which SQLite evaluates more than a scan that stops early.
        if propagates_constant(&terms, &scopes)? || terms.iter().any(|t| collate_in_branch(t, true))
        {
            return Ok(None);
        }
        for e in evaluated() {
            if collated_condition(e) || constant_concat(e, &scopes)? {
                return Ok(None);
            }
        }
        for e in evaluated().chain(&keys) {
            if bound_truth_name(e, &scopes)? {
                return Ok(None);
            }
        }
        for e in evaluated().chain(&keys) {
            if never_null_test(e, &table, &scopes)? {
                return Ok(None);
            }
        }
        Ok(match shape {
            RowidShape::Order(order, ..) => {
                rowid_order(&table, &keys, &scopes)?.then(|| RowidScan {
                    descending: order.first().is_some_and(|k| k.descending),
                    first_only: false,
                })
            }
            RowidShape::MinMax(aggregates) => {
                rowid_minmax(&table, aggregates, &scopes)?.map(|descending| RowidScan {
                    descending,
                    first_only: true,
                })
            }
        })
    }
    fn deferred_sort_keys(
        &self,
        q: &SelectQuery,
        keys: &[OrderKey],
        projections: &[Projection],
        fields: &[Field],
        outer: &[Scope<'_>],
    ) -> Result<Option<Vec<OrderKey>>> {
        // selectInnerLoop, sqlite3.c:142974-142984 defers result expressions
        // only for a complete sorter. Keep index/rowid and partial sort plans,
        // compound/derived execution and fallible sort expressions unchanged.
        // Even without an index a WHERE equality can satisfy an ORDER BY
        // prefix; partial sort loads projections earlier (sqlite3.c:142498).
        if self.depth != 1 || keys.is_empty() || q.where_clause.is_some() {
            return Ok(None);
        }
        let Some(item) = q.from.first() else {
            return Ok(None);
        };
        let TableSource::Table(name) = &item.source else {
            return Ok(None);
        };
        let Some(table) = self.lookup_table(name)? else {
            return Ok(None);
        };
        if !matches!(item.indexed, Some(Indexed::NotIndexed))
            && !self
                .state
                .schema(table.schema)
                .indexes(&table.name)
                .is_empty()
        {
            return Ok(None);
        }
        let scopes = scopes_with(fields, &[], outer);
        let mut early = Vec::new();
        for key in keys {
            let expr = match &key.expr {
                OrderExpr::Expr(e) => e.clone(),
                OrderExpr::Output(i) => {
                    projection_expr(projections.get(*i).ok_or_else(crate::corrupt)?, fields)?
                }
            };
            let ExprKind::Identifier(names) = &strip_collate(&expr).kind else {
                return Ok(None);
            };
            let Some((0, column)) = bind::resolve(names, &scopes)? else {
                return Ok(None);
            };
            if Some(column) == table.rowid_alias || column == table.columns.len() {
                return Ok(None);
            }
            early.push(OrderKey {
                expr: OrderExpr::Expr(expr),
                collation: key.collation,
                descending: key.descending,
                nulls: key.nulls,
            });
        }
        Ok(Some(early))
    }
    fn ordering_source(
        &mut self,
        q: &SelectQuery,
        keys: &[OrderKey],
        projections: &[Projection],
        input: &mut JoinPlan,
        outer: &[Scope<'_>],
        inserting: bool,
    ) -> Result<bool> {
        if keys.is_empty() || q.from.len() != 1 || (q.where_clause.is_some() && !inserting) {
            return Ok(false);
        }
        let item = &q.from[0];
        if !inserting && matches!(item.indexed, Some(Indexed::NotIndexed)) {
            return Ok(false);
        }
        let TableSource::Table(name) = &item.source else {
            return Ok(false);
        };
        let Some(table) = self.lookup_table(name)? else {
            return Ok(false);
        };
        let scopes = scopes_with(&input.fields, &[], outer);
        let mut columns = Vec::new();
        for key in keys {
            let expr = match &key.expr {
                OrderExpr::Expr(e) => e.clone(),
                OrderExpr::Output(i) => projection_expr(
                    projections.get(*i).ok_or_else(crate::corrupt)?,
                    &input.fields,
                )?,
            };
            let ExprKind::Identifier(names) = &strip_collate(&expr).kind else {
                return Ok(false);
            };
            let Some((0, column)) = bind::resolve(names, &scopes)? else {
                return Ok(false);
            };
            if key
                .nulls
                .is_some_and(|n| (n == NullOrder::First) == key.descending)
            {
                return Ok(false);
            }
            columns.push(column);
        }
        if inserting
            && !matches!(item.indexed, Some(Indexed::By(_)))
            && columns.len() == 1
            && columns
                .first()
                .is_some_and(|c| table.rowid_alias == Some(*c) || *c == table.columns.len())
        {
            let mut rows = self.table_rows(&table)?;
            if keys.first().is_some_and(|k| k.descending) {
                rows.reverse();
            }
            if let Some(l) = input.loops.first_mut() {
                l.cache = Some(Rc::new(rows));
            }
            return Ok(true);
        }
        if matches!(item.indexed, Some(Indexed::NotIndexed)) {
            return Ok(false);
        }
        for index in self
            .state
            .schema(table.schema)
            .indexes(&table.name)
            .into_iter()
            .rev()
        {
            if index.predicate.is_some()
                || index.terms.len() < keys.len()
                || matches!(&item.indexed, Some(Indexed::By(n)) if !same(&n.value, &index.name))
            {
                continue;
            }
            let reverse = index
                .spec
                .fields
                .first()
                .is_some_and(|f| f.descending != keys[0].descending);
            if !columns
                .iter()
                .zip(keys)
                .zip(index.terms.iter().zip(&index.spec.fields))
                .all(|((column, key), (term, field))| {
                    catalog::column_name(&term.expr).and_then(|n| table.column_index(n))
                        == Some(*column)
                        && field.collation == key.collation
                        && (field.descending != key.descending) == reverse
                })
            {
                continue;
            }
            let rows = self.index_rows(&table, &index, reverse)?;
            if let Some(l) = input.loops.first_mut() {
                l.cache = Some(Rc::new(rows));
            }
            return Ok(true);
        }
        Ok(false)
    }
    fn group_order(
        &mut self,
        q: &SelectQuery,
        group_by: &[Expr],
        input: &mut JoinPlan,
        outer: &[Scope<'_>],
        order: &[OrderingTerm],
    ) -> Result<Option<Vec<bool>>> {
        // sqlite3.c:149744-149755: copy DESC flags whenever lengths match,
        // even when the ORDER BY and GROUP BY expressions are different.
        let directions = Some(
            group_by
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    group_by.len() == order.len() && order[i].order == Some(SortOrder::Desc)
                })
                .collect(),
        );
        if group_by.is_empty() || q.from.len() != 1 || q.where_clause.is_some() {
            return Ok(directions);
        }
        let item = &q.from[0];
        let TableSource::Table(name) = &item.source else {
            return Ok(directions);
        };
        let Some(table) = self.lookup_table(name)? else {
            return Ok(directions);
        };
        let scopes = scopes_with(&input.fields, &[], outer);
        let mut columns = Vec::new();
        for e in group_by {
            let ExprKind::Identifier(names) = &strip_collate(e).kind else {
                return Ok(directions);
            };
            let Some((0, column)) = bind::resolve(names, &scopes)? else {
                return Ok(directions);
            };
            columns.push((
                column,
                metadata(e, &scopes)?.collation.unwrap_or(Collation::Binary),
            ));
        }
        // Grouping by the integer primary key can use the table's rowid order.
        if columns.len() == 1
            && (Some(columns[0].0) == table.rowid_alias || columns[0].0 == table.columns.len())
        {
            return Ok(None);
        }
        if matches!(item.indexed, Some(Indexed::NotIndexed)) {
            return Ok(directions);
        }
        for index in self
            .state
            .schema(table.schema)
            .indexes(&table.name)
            .into_iter()
            .rev()
        {
            if index.predicate.is_some()
                || index.terms.len() < columns.len()
                || matches!(&item.indexed, Some(Indexed::By(n)) if !same(&n.value, &index.name))
            {
                continue;
            }
            if !columns
                .iter()
                .zip(index.terms.iter().zip(&index.spec.fields))
                .all(|((column, coll), (term, field))| {
                    catalog::column_name(&term.expr).and_then(|n| table.column_index(n))
                        == Some(*column)
                        && *coll == field.collation
                })
            {
                continue;
            }
            // sqlite3.c:165713: GROUP BY accepts either index direction; actual
            // arrival order (including rowid suffixes) resolves final sorter ties.
            let rows = self.index_rows(&table, &index, false)?;
            if let Some(l) = input.loops.first_mut() {
                l.cache = Some(Rc::new(rows));
            }
            return Ok(None);
        }
        Ok(directions)
    }
    fn aggregate_rows(
        &mut self,
        cursor: &mut JoinCursor,
        group_by: &[Expr],
        expressions: &[&Expr],
        fields: &[Field],
        outer: &[Scope<'_>],
        directions: Option<&[bool]>,
    ) -> Result<Vec<AggregateGroup>> {
        let scopes = scopes_with(fields, &[], outer);
        let group_fields = group_by
            .iter()
            .map(|e| metadata(e, &scopes))
            .collect::<Result<Vec<_>>>()?;
        let mut specs = Vec::new();
        for expr in expressions {
            let id = (expr.span.start, expr.span.end);
            if specs.iter().any(|s: &AggregateSpec<'_>| s.id == id) {
                continue;
            }
            let ExprKind::Function(f) = &expr.kind else {
                continue;
            };
            let arg_fields = f
                .args
                .iter()
                .map(|e| metadata(e, &scopes))
                .collect::<Result<Vec<_>>>()?;
            let collation = arg_fields
                .first()
                .and_then(|m| m.collation)
                .unwrap_or(Collation::Binary);
            let initial =
                mica_types::aggregate::Aggregate::new(&f.name.value, f.args.len(), collation)?;
            let keys = f
                .order_by
                .iter()
                .map(|t| {
                    Ok(OrderKey {
                        expr: OrderExpr::Expr(t.expr.clone()),
                        collation: metadata(&t.expr, &scopes)?
                            .collation
                            .unwrap_or(Collation::Binary),
                        descending: t.order == Some(SortOrder::Desc),
                        nulls: t.nulls,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            specs.push(AggregateSpec {
                id,
                function: f,
                arg_fields,
                initial,
                keys,
                minmax: same(&f.name.value, "min") || same(&f.name.value, "max"),
            });
        }
        let mut groups = Vec::new();
        let mut positions = BTreeMap::new();
        // (group position, aggregate index, arguments) already stepped by a DISTINCT aggregate.
        let mut distinct = BTreeSet::new();
        if group_by.is_empty() {
            groups.push(AggregateGroup::new(
                Vec::new(),
                vec![Value::Null; fields.len()],
                &specs,
            ));
            positions.insert(RowKey(Vec::new(), &group_fields), 0);
        }
        while let Some(row) = cursor.next(self, outer)? {
            let scopes = scopes_with(fields, &row, outer);
            let key = group_by
                .iter()
                .map(|e| self.expr(e, &scopes, None))
                .collect::<Result<Vec<_>>>()?;
            let position = match positions.entry(RowKey(key, &group_fields)) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    groups.push(AggregateGroup::new(
                        entry.key().0.clone(),
                        row.clone(),
                        &specs,
                    ));
                    *entry.insert(groups.len() - 1)
                }
            };
            let group = &mut groups[position];
            if !group.seen {
                group.row.clone_from(&row);
                group.seen = true;
            }
            for (index, (state, spec)) in group.states.iter_mut().zip(&specs).enumerate() {
                let f = spec.function;
                if let Some(e) = &f.filter
                    && ops::truth(&self.predicate_expr(e, &scopes, None)?) != Some(true)
                {
                    continue;
                }
                let args = f
                    .args
                    .iter()
                    .map(|e| self.expr(e, &scopes, None))
                    .collect::<Result<Vec<_>>>()?;
                if f.distinct
                    && !distinct.insert((position, index, RowKey(args.clone(), &spec.arg_fields)))
                {
                    continue;
                }
                if spec.keys.is_empty() {
                    state.step(&args, &row, spec.minmax)?;
                } else {
                    let keys = self.order_values(&spec.keys, &args, &scopes, None)?;
                    state.ordered.push((
                        Output { values: args, keys },
                        if spec.minmax { row.clone() } else { Vec::new() },
                    ));
                }
            }
        }
        if let Some(directions) = directions {
            groups.sort_by(|a, b| {
                for (i, ((a, b), field)) in a.key.iter().zip(&b.key).zip(&group_fields).enumerate()
                {
                    let cmp = raw_cmp(
                        a.as_ref(),
                        b.as_ref(),
                        field.collation.unwrap_or(Collation::Binary),
                    );
                    let cmp = if directions.get(i) == Some(&true) {
                        cmp.reverse()
                    } else {
                        cmp
                    };
                    if cmp != Ordering::Equal {
                        return cmp;
                    }
                }
                Ordering::Equal
            });
        }
        for group in &mut groups {
            for (state, spec) in group.states.iter_mut().zip(&specs) {
                state
                    .ordered
                    .sort_by(|(a, _), (b, _)| compare_output(a, b, &spec.keys));
                for (input, row) in std::mem::take(&mut state.ordered) {
                    state.step(&input.values, &row, spec.minmax)?;
                }
            }
        }
        Ok(groups)
    }
    fn projections(
        &mut self,
        columns: &[ResultColumn],
        input: &[Field],
        scopes: &[Scope<'_>],
    ) -> Result<(Vec<Field>, Vec<Projection>)> {
        let mut fields = Vec::new();
        let mut projections = Vec::new();
        for c in columns {
            match c {
                ResultColumn::Star(_) | ResultColumn::TableStar(_, _) => {
                    let table = match c {
                        ResultColumn::TableStar(n, _) => Some(n.value.as_str()),
                        _ => None,
                    };
                    let mut found = false;
                    for (i, f) in input.iter().enumerate() {
                        if f.rowid
                            || (table.is_none() && f.hidden)
                            || table
                                .is_some_and(|t| !f.table.as_deref().is_some_and(|n| same(t, n)))
                        {
                            continue;
                        }
                        found = true;
                        let mut field = f.clone();
                        field.table = None;
                        field.hidden = false;
                        field.data_type = match field.affinity {
                            Some(Affinity::Integer | Affinity::Real | Affinity::Numeric) => 5,
                            Some(Affinity::Text) => 6,
                            _ => 7,
                        };
                        fields.push(field);
                        projections.push(Projection::Column(i));
                    }
                    if !found {
                        return Err(error(table.map_or_else(
                            || "no tables specified".into(),
                            |t| format!("no such table: {t}"),
                        )));
                    }
                }
                ResultColumn::Expr { expr, alias } => {
                    self.validate_expr(expr, scopes, true)?;
                    let mut f = self.expression_metadata(expr, scopes)?;
                    f.data_type = self.expression_data_type(expr, scopes, Some(&f))?;
                    f.name = alias.as_ref().map_or_else(
                        || {
                            if plain_column(expr) && !f.name.is_empty() {
                                f.name.clone()
                            } else {
                                expr.span.text(&self.sql).unwrap_or("").into()
                            }
                        },
                        |n| n.value.clone(),
                    );
                    f.table = None;
                    f.rowid = false;
                    f.hidden = false;
                    fields.push(f);
                    projections.push(Projection::Expr(expr.clone()));
                }
            }
        }
        // selectExpander, sqlite3.c:148030-148033: count after '*' expansion.
        catalog::check_column_count(fields.len(), "result set")?;
        Ok((fields, projections))
    }
    fn project(
        &mut self,
        projections: &[Projection],
        row: &[Value],
        scopes: &[Scope<'_>],
        aggs: Option<&crate::expr::Aggregates>,
    ) -> Result<Vec<Value>> {
        // Recursive subqueries must fit the default thread stack even in debug
        // builds; do not hold iterator-adapter frames across expression calls.
        let mut values = Vec::with_capacity(projections.len());
        for p in projections {
            values.push(match p {
                Projection::Column(i) => row.get(*i).cloned().unwrap_or(Value::Null),
                Projection::Expr(e) => self.expr(e, scopes, aggs)?,
            });
        }
        Ok(values)
    }
    fn order_keys(
        &mut self,
        terms: &[OrderingTerm],
        fields: &[Field],
        projections: &[Projection],
        _input: &[Field],
        scopes: &[Scope<'_>],
        compound: bool,
    ) -> Result<Vec<OrderKey>> {
        // resolveOrderByTermToExprList, sqlite3.c:107643-107646.
        if terms.len() > catalog::MAX_COLUMNS {
            return Err(error("too many terms in ORDER BY clause"));
        }
        let mut keys = Vec::new();
        let mut position_error = None;
        for (number, term) in terms.iter().enumerate() {
            let e = strip_collate(&term.expr);
            let mut output = if let Some(n) = result_position(e) {
                if n < 1 || n as u64 > fields.len() as u64 {
                    let err = error(format!(
                        "{} ORDER BY term out of range - should be between 1 and {}",
                        ordinal(number + 1),
                        fields.len()
                    ));
                    // Singleton SELECT resolves names/u16 bounds first;
                    // compounds check result bounds in their single pass.
                    // sqlite3.c:107652-107659,107854-107883.
                    if !compound && (1..=0xffff).contains(&n) {
                        position_error.get_or_insert(err);
                        continue;
                    }
                    return Err(err);
                }
                Some(n as usize - 1)
            } else if let ExprKind::Identifier(names) = &e.kind {
                if names.len() == 1 {
                    fields.iter().position(|f| same(&f.name, &names[0].value))
                } else {
                    None
                }
            } else {
                None
            };
            if output.is_none() {
                output = projections.iter().position(|p| match p {
                    Projection::Expr(x) => expr_equivalent(x, e),
                    _ => false,
                });
            }
            let (expr, meta) = if let Some(i) = output {
                (OrderExpr::Output(i), fields[i].clone())
            } else {
                if compound {
                    return Err(error(format!(
                        "{}st ORDER BY term does not match any column in the result set",
                        number + 1
                    )));
                }
                let mut expr = term.expr.clone();
                expand_aliases(&mut expr, fields, projections, _input, scopes)?;
                self.validate_expr(&expr, scopes, true)?;
                let meta = self.expression_metadata(&expr, scopes)?;
                (OrderExpr::Expr(expr), meta)
            };
            keys.push(OrderKey {
                expr,
                collation: catalog::explicit_collation(&term.expr)?
                    .or(meta.collation)
                    .unwrap_or(Collation::Binary),
                descending: term.order == Some(SortOrder::Desc),
                nulls: term.nulls,
            });
        }
        if let Some(err) = position_error {
            return Err(err);
        }
        Ok(keys)
    }
    fn order_values(
        &mut self,
        keys: &[OrderKey],
        values: &[Value],
        scopes: &[Scope<'_>],
        aggs: Option<&crate::expr::Aggregates>,
    ) -> Result<Vec<Value>> {
        keys.iter()
            .map(|k| match &k.expr {
                OrderExpr::Output(i) => Ok(values.get(*i).cloned().unwrap_or(Value::Null)),
                OrderExpr::Expr(e) => self.expr(e, scopes, aggs),
            })
            .collect()
    }
    fn join_plan(&mut self, items: &[FromItem], outer: &[Scope<'_>]) -> Result<JoinPlan> {
        let mut flattened = Vec::new();
        flatten_inner_groups(items, &mut flattened);
        let items = flattened.as_slice();
        if items.len() > 64 {
            return Err(error("at most 64 tables in a join"));
        }
        let mut plan = JoinPlan {
            fields: Vec::new(),
            loops: Vec::new(),
            terms: Vec::new(),
            order: Vec::new(),
            constants: Vec::new(),
        };
        let mut barrier = 0;
        for (number, item) in items.iter().enumerate() {
            self.validate_index_directive(item)?;
            let mut fields = match &item.source {
                TableSource::Table(t) => {
                    self.table_source(
                        t,
                        item.alias.as_ref().map(|a| a.value.as_str()),
                        outer,
                        true,
                    )?
                    .fields
                }
                TableSource::Subquery(q) => {
                    let mut relation = self.query(q, outer, true)?;
                    relation.make_source();
                    let mut fields = relation.fields;
                    unique_names(&mut fields);
                    for f in &mut fields {
                        f.table = item.alias.as_ref().map(|a| a.value.clone());
                        f.schema = None;
                    }
                    fields
                }
                TableSource::Group(items) => {
                    let mut fields = self.join_plan(items, outer)?.fields;
                    if let Some(alias) = &item.alias {
                        for f in &mut fields {
                            f.table = Some(alias.value.clone());
                        }
                    }
                    fields
                }
            };
            let offset = plan.fields.len();
            let using = if item.join.is_some_and(|j| j.natural) {
                plan.fields
                    .iter()
                    .filter(|f| {
                        !f.rowid
                            && !f.hidden
                            && fields
                                .iter()
                                .any(|r| !r.rowid && !r.hidden && same(&r.name, &f.name))
                    })
                    .map(|f| f.name.clone())
                    .collect::<Vec<_>>()
            } else if let Some(JoinConstraint::Using(names)) = &item.constraint {
                names.iter().map(|n| n.value.clone()).collect()
            } else {
                Vec::new()
            };
            let mut pairs = Vec::new();
            for name in using {
                let l = plan
                    .fields
                    .iter()
                    .position(|f| !f.rowid && !f.hidden && same(&f.name, &name));
                let r = fields
                    .iter()
                    .position(|f| !f.rowid && !f.hidden && same(&f.name, &name));
                let (Some(l), Some(r)) = (l, r) else {
                    return Err(error(format!(
                        "cannot join using column {name} - column not present in both tables"
                    )));
                };
                fields[r].hidden = true;
                pairs.push((l, offset + r));
            }
            let left = item.join.is_some_and(|j| j.kind == JoinKind::Left);
            // sqlite3.c:165390-165414: outer and CROSS joins constrain loop order.
            let fence = left || item.join.is_some_and(|j| j.kind == JoinKind::Cross);
            let requires = if fence {
                (1u64 << number).wrapping_sub(1)
            } else {
                barrier
            };
            if fence {
                barrier = requires | (1u64 << number);
            }
            plan.fields.extend(fields);
            plan.loops.push(JoinLoop {
                item: item.clone(),
                offset,
                end: plan.fields.len(),
                requires,
                left,
                on: Vec::new(),
                local: Vec::new(),
                filters: Vec::new(),
                probes: Vec::new(),
                cache: None,
                reordered: false,
            });
            for (l, r) in pairs {
                let expr = Expr {
                    kind: ExprKind::Binary {
                        op: BinaryOp::Eq,
                        left: Box::new(projection_expr(&Projection::Column(l), &plan.fields)?),
                        right: Box::new(projection_expr(&Projection::Column(r), &plan.fields)?),
                    },
                    span: Span::default(),
                };
                if left {
                    plan.loops[number].on.push(expr);
                } else {
                    plan.terms.push(expr);
                }
            }
        }
        let scopes = scopes_with(&plan.fields, &[], outer);
        for (i, item) in items.iter().enumerate() {
            if let Some(JoinConstraint::On(expr)) = &item.constraint {
                self.validate_expr(expr, &scopes, false)?;
                if plan.loops[i].left {
                    // sqlite3.c:160024-160040: only INNER ON may refer to later tables.
                    if self.join_dependencies(expr, &plan, outer)?
                        & !((1u64 << i).wrapping_sub(1) | (1u64 << i))
                        != 0
                    {
                        return Err(error("ON clause references tables to its right"));
                    }
                    split_conjuncts(expr, &mut plan.loops[i].on);
                } else {
                    split_conjuncts(expr, &mut plan.terms);
                }
            }
        }
        Ok(plan)
    }
    pub(crate) fn table_source(
        &mut self,
        name: &QualifiedName,
        alias: Option<&str>,
        _outer: &[Scope<'_>],
        describe: bool,
    ) -> Result<Relation> {
        self.reads = true;
        let n = &name.name.value;
        if let Some(schema) = self.schema_table(name) {
            if schema == Schema::Temp {
                self.state.open_temp()?;
            }
            let fields = catalog::SCHEMA_COLUMNS
                .iter()
                .map(|(c, declared)| Field {
                    table: Some(alias.unwrap_or(n).into()),
                    schema: Some(schema),
                    declared: Some((*declared).into()),
                    affinity: Some(if *c == "rootpage" {
                        Affinity::Integer
                    } else {
                        Affinity::Text
                    }),
                    ..Field::named(c)
                })
                .chain(std::iter::once(Field {
                    name: "rowid".into(),
                    table: Some(alias.unwrap_or(n).into()),
                    schema: Some(schema),
                    rowid: true,
                    affinity: Some(Affinity::Integer),
                    ..Field::unnamed()
                }))
                .collect();
            let rows = if describe {
                Vec::new()
            } else {
                catalog::read_records(self.state.database(schema), 1)?
                    .into_iter()
                    .map(|(id, mut r)| {
                        r.push(Value::Integer(id));
                        r
                    })
                    .collect()
            };
            return Ok(Relation {
                fields,
                rows,
                failure: None,
                compound: None,
            });
        }
        let schema = self
            .object_schema(name, ObjectKind::Table)?
            .ok_or_else(|| error(format!("no such table: {}", self.table_name(name))))?;
        self.state.schema(schema).check_read(n)?;
        if let Some(t) = self.state.schema(schema).table(n).cloned() {
            let identity = (schema, t.root);
            if !self.read_tables.contains(&identity) {
                self.read_tables.push(identity);
            }
            let fields = table_fields(&t, alias);
            let rows = if describe {
                Vec::new()
            } else {
                self.table_rows(&t)?
            };
            return Ok(Relation {
                fields,
                rows,
                failure: None,
                compound: None,
            });
        }
        if let Some(v) = self
            .state
            .schema(schema)
            .views
            .iter()
            .find(|v| same(&v.name, n))
            .cloned()
        {
            self.view_path.push((self.sql.clone(), name.span));
            let sql = std::mem::replace(&mut self.sql, v.sql);
            let context = self.schema_context;
            self.schema_context = (v.schema == Schema::Main).then_some(Schema::Main);
            let trigger = self.trigger.take();
            let result = self.query(&v.select, &[], describe);
            self.trigger = trigger;
            self.schema_context = context;
            self.sql = sql;
            self.view_path.pop();
            let mut relation = result?;
            relation.make_source();
            catalog::check_column_count(v.columns.len(), "result set")?;
            if !v.columns.is_empty() && v.columns.len() != relation.fields.len() {
                return Err(error(format!(
                    "expected {} columns for '{}' but got {}",
                    v.columns.len(),
                    v.name,
                    relation.fields.len()
                )));
            }
            for (i, f) in relation.fields.iter_mut().enumerate() {
                if let Some(n) = v.columns.get(i) {
                    f.name = n.clone();
                }
                f.table = Some(alias.unwrap_or(n).into());
                f.schema = Some(v.schema);
            }
            unique_names(&mut relation.fields);
            return Ok(relation);
        }
        Err(error(format!("no such table: {n}")))
    }
    pub(crate) fn table_rows(&mut self, table: &Table) -> Result<Vec<Vec<Value>>> {
        let mut result = Vec::new();
        for (rowid, values) in catalog::read_records(self.state.database(table.schema), table.root)?
        {
            result.push(table.record_values(rowid, values)?);
        }
        Ok(result)
    }
}
fn strip_collate(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Collate { expr, .. } | ExprKind::Parenthesized(expr) => strip_collate(expr),
        _ => e,
    }
}
fn strip_parentheses(mut e: &Expr) -> &Expr {
    while let ExprKind::Parenthesized(inner) = &e.kind {
        e = inner;
    }
    e
}

fn group_expression(expr: &Expr, scopes: &[Scope<'_>]) -> Result<Expr> {
    let mut expr = strip_parentheses(expr).clone();
    expr.span = Span::default();
    match &mut expr.kind {
        ExprKind::Collate { collation, .. } => collation.span = Span::default(),
        ExprKind::Function(f) => f.name.span = Span::default(),
        ExprKind::BooleanName { name, .. } => name.span = Span::default(),
        ExprKind::Cast {
            type_name: Some(name),
            ..
        } => name.span = Span::default(),
        _ => {}
    }
    let names = match &expr.kind {
        ExprKind::Identifier(names) => Some(names.as_slice()),
        ExprKind::BooleanName { name, .. } => Some(std::slice::from_ref(name)),
        _ => None,
    };
    if let Some(names) = names
        && let Some((depth, column)) = bind::resolve(names, scopes)?
    {
        // Compare resolved column identities, including qualified spellings.
        expr = catalog::name_expr(&format!("{depth}:{column}"));
    } else {
        bind::rewrite_children(&mut expr, |e| {
            *e = group_expression(e, scopes)?;
            Ok(())
        })?;
    }
    Ok(expr)
}

fn having_to_where(
    having: &mut Expr,
    group_by: &[Expr],
    scopes: &[Scope<'_>],
    predicate: &mut Option<Expr>,
) -> Result<()> {
    // havingToWhere and sqlite3ExprIsConstantOrGroupBy,
    // sqlite3.c:148692-148744,110914-110969. Only top-level AND terms move.
    match &mut having.kind {
        ExprKind::Parenthesized(e) => return having_to_where(e, group_by, scopes, predicate),
        ExprKind::Binary {
            op: BinaryOp::And,
            left,
            right,
        } => {
            having_to_where(left, group_by, scopes, predicate)?;
            return having_to_where(right, group_by, scopes, predicate);
        }
        _ => {}
    }
    if bind::constant_false(having)
        || matches!(
            &strip_parentheses(having).kind,
            ExprKind::BooleanName { name, value: false }
                if bind::resolve(std::slice::from_ref(name), scopes)?.is_none()
        )
    {
        return Ok(());
    }
    // sqlite3ExprCompare does not consider SELECT-bearing trees identical,
    // even when alias expansion copied the same source expression twice.
    let mut pending = vec![having as &Expr];
    while let Some(e) = pending.pop() {
        if matches!(
            e.kind,
            ExprKind::Subquery(_)
                | ExprKind::Exists(_)
                | ExprKind::In {
                    set: InSet::Select(_) | InSet::Table(_),
                    ..
                }
        ) {
            return Ok(());
        }
        pending.extend(bind::children(e));
    }
    let groups = group_by
        .iter()
        .filter_map(|e| match metadata(e, scopes) {
            Ok(f) if f.collation.unwrap_or(Collation::Binary) == Collation::Binary => {
                Some(group_expression(strip_collate(e), scopes))
            }
            Ok(_) => None,
            Err(e) => Some(Err(e)),
        })
        .collect::<Result<Vec<_>>>()?;
    let mut pending = vec![having as &Expr];
    while let Some(e) = pending.pop() {
        let normalized = group_expression(strip_collate(e), scopes)?;
        if groups.iter().any(|g| expr_equivalent(g, &normalized)) {
            continue;
        }
        match &e.kind {
            ExprKind::Identifier(names)
                if bind::resolve(names, scopes)?.is_none()
                    && names.len() == 1
                    && names[0].quote == QuoteStyle::Double => {}
            ExprKind::BooleanName { name, .. }
                if bind::resolve(std::slice::from_ref(name), scopes)?.is_none() => {}
            ExprKind::Identifier(_)
            | ExprKind::BooleanName { .. }
            | ExprKind::Subquery(_)
            | ExprKind::Exists(_)
            | ExprKind::In {
                set: InSet::Select(_) | InSet::Table(_),
                ..
            } => return Ok(()),
            ExprKind::Function(f) => {
                let info = mica_types::functions::lookup(&f.name.value, f.args.len())?;
                if !info.deterministic
                    || info.evaluation == mica_types::functions::Evaluation::Aggregate
                {
                    return Ok(());
                }
            }
            _ => {}
        }
        pending.extend(bind::children(e));
    }
    let moved = std::mem::replace(
        having,
        Expr {
            kind: ExprKind::Literal(Literal::Number("1".into())),
            span: having.span,
        },
    );
    *predicate = Some(if let Some(left) = predicate.take() {
        Expr {
            span: moved.span,
            kind: ExprKind::Binary {
                op: BinaryOp::And,
                left: Box::new(left),
                right: Box::new(moved),
            },
        }
    } else {
        moved
    });
    Ok(())
}
fn grouping_orders_result(
    groups: &[Expr],
    keys: &[OrderKey],
    projections: &[Projection],
    fields: &[Field],
    scopes: &[Scope<'_>],
) -> Result<bool> {
    // sqlite3Select's orderByGrp (sqlite3.c:149738-149759): matching
    // grouping/order keys order the groups before projecting each result.
    if keys.is_empty() || groups.len() != keys.len() {
        return Ok(false);
    }
    for (group, key) in groups.iter().zip(keys) {
        let expr = match &key.expr {
            OrderExpr::Expr(e) => e.clone(),
            OrderExpr::Output(i) => {
                projection_expr(projections.get(*i).ok_or_else(crate::corrupt)?, fields)?
            }
        };
        if key.nulls.is_some()
            || metadata(group, scopes)?
                .collation
                .unwrap_or(Collation::Binary)
                != key.collation
            || !expr_equivalent(
                &group_expression(group, scopes)?,
                &group_expression(&expr, scopes)?,
            )
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn expr_equivalent(a: &Expr, b: &Expr) -> bool {
    // Source spans identify occurrences, not expression identity.
    match (&a.kind, &b.kind) {
        (ExprKind::Identifier(a), ExprKind::Identifier(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(&a.value, &b.value))
        }
        (ExprKind::Literal(a), ExprKind::Literal(b)) => a == b,
        (ExprKind::Parenthesized(a), _) => expr_equivalent(a, b),
        (_, ExprKind::Parenthesized(b)) => expr_equivalent(a, b),
        (ExprKind::Unary { op: a, expr: ae }, ExprKind::Unary { op: b, expr: be }) => {
            a == b && expr_equivalent(ae, be)
        }
        (
            ExprKind::Cast {
                expr: ae,
                type_name: a,
            },
            ExprKind::Cast {
                expr: be,
                type_name: b,
            },
        ) => a.as_ref().map(|t| &t.name) == b.as_ref().map(|t| &t.name) && expr_equivalent(ae, be),
        (
            ExprKind::Collate {
                expr: ae,
                collation: a,
            },
            ExprKind::Collate {
                expr: be,
                collation: b,
            },
        ) => same(&a.value, &b.value) && expr_equivalent(ae, be),
        (ExprKind::Function(a), ExprKind::Function(b)) => {
            same(&a.name.value, &b.name.value)
                && a.distinct == b.distinct
                && a.star == b.star
                && a.args.len() == b.args.len()
                && a.args
                    .iter()
                    .zip(&b.args)
                    .all(|(a, b)| expr_equivalent(a, b))
        }
        (
            ExprKind::Binary {
                op: a,
                left: al,
                right: ar,
            },
            ExprKind::Binary {
                op: b,
                left: bl,
                right: br,
            },
        ) => a == b && expr_equivalent(al, bl) && expr_equivalent(ar, br),
        _ => a == b,
    }
}
fn sort_outputs(rows: &mut [Output], keys: &[OrderKey]) {
    // sqlite3.c:103122,103546: stable sorting compares only declared key fields.
    // LIMIT's sequence suffix (142440-142487) preserves the same arrival order.
    rows.sort_by(|a, b| compare_output(a, b, keys));
}
fn compare_output(a: &Output, b: &Output, keys: &[OrderKey]) -> Ordering {
    for ((a, b), key) in a.keys.iter().zip(&b.keys).zip(keys) {
        let order = if is_null(a) != is_null(b) && key.nulls.is_some() {
            let null_first = key.nulls == Some(NullOrder::First);
            if is_null(a) == null_first {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        } else {
            let c = raw_cmp(a.as_ref(), b.as_ref(), key.collation);
            if key.descending { c.reverse() } else { c }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    Ordering::Equal
}
fn result_position(e: &Expr) -> Option<i32> {
    // sqlite3ExprIsInteger/sqlite3GetInt32, sqlite3.c:111019,35467:
    // the unsigned literal itself must fit i32 before applying unary signs.
    match &e.kind {
        ExprKind::Literal(Literal::Number(n)) => {
            if let Some(hex) = n.strip_prefix("0x").or_else(|| n.strip_prefix("0X")) {
                i32::from_str_radix(hex, 16).ok()
            } else {
                n.parse().ok()
            }
        }
        ExprKind::Parenthesized(e) => result_position(e),
        ExprKind::Unary {
            op: UnaryOp::Plus,
            expr,
        } => result_position(expr),
        ExprKind::Unary {
            op: UnaryOp::Minus,
            expr,
        } => result_position(expr)?.checked_neg(),
        _ => None,
    }
}
fn replace_order_expression(expr: &mut Expr, replacement: Expr) {
    match &mut expr.kind {
        ExprKind::Collate { expr, .. } | ExprKind::Parenthesized(expr) => {
            replace_order_expression(expr, replacement)
        }
        _ => *expr = replacement,
    }
}
fn projection_expr(p: &Projection, fields: &[Field]) -> Result<Expr> {
    match p {
        Projection::Expr(e) => Ok(e.clone()),
        Projection::Column(i) => {
            let f = fields.get(*i).ok_or_else(crate::corrupt)?;
            let mut names = Vec::new();
            for value in f.table.iter().chain(std::iter::once(&f.name)) {
                names.push(Name {
                    value: value.clone(),
                    quote: QuoteStyle::Bare,
                    span: Span::default(),
                });
            }
            Ok(Expr {
                kind: ExprKind::Identifier(names),
                span: Span::default(),
            })
        }
    }
}
fn expand_aliases(
    e: &mut Expr,
    fields: &[Field],
    projections: &[Projection],
    input: &[Field],
    scopes: &[Scope<'_>],
) -> Result<()> {
    if let ExprKind::Identifier(names) = &e.kind
        && names.len() == 1
        && bind::resolve(names, scopes)?.is_none()
        && let Some(i) = fields.iter().position(|f| same(&f.name, &names[0].value))
    {
        *e = projection_expr(&projections[i], input)?;
        return Ok(());
    }
    bind::rewrite_children(e, |e| expand_aliases(e, fields, projections, input, scopes))
}
pub(crate) fn integer_limit(v: Value) -> Result<i64> {
    // OP_MustBeInt/sqlite3VdbeIntegerAffinity, sqlite3.c:94605,82981:
    // NUMERIC affinity narrows integral REALs only strictly inside (-2^63,2^63).
    match convert::apply_affinity(&v, Affinity::Numeric) {
        Value::Integer(n) => Ok(n),
        _ => Err(mica_types::Error::new(
            mica_types::ResultCode::Mismatch,
            "datatype mismatch",
        )),
    }
}
pub(crate) fn unique_names(fields: &mut [Field]) {
    let mut used = std::collections::BTreeSet::new();
    for f in fields {
        let mut count = 0usize;
        while used.contains(&f.name.to_ascii_lowercase()) {
            // sqlite3ColumnsFromExprList, sqlite3.c:143990-144003: strip
            // the current suffix on every collision, retaining this column's
            // counter across attempts (including an existing numeric suffix).
            let bytes = f.name.as_bytes();
            let mut end = bytes.len().saturating_sub(1);
            while end > 0 && bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end -= 1;
            }
            if bytes.get(end) == Some(&b':') {
                f.name.truncate(end);
            }
            count = count.saturating_add(1);
            f.name = format!("{}:{count}", f.name);
        }
        used.insert(f.name.to_ascii_lowercase());
    }
}

fn plain_column(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Identifier(_) | ExprKind::BooleanName { .. } => true,
        ExprKind::Parenthesized(e) => plain_column(e),
        _ => false,
    }
}

fn ordinal(n: usize) -> String {
    let suffix = if (11..=13).contains(&(n % 100)) {
        "th"
    } else {
        match n % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{n}{suffix}")
}

fn compound_order(terms: &[OrderingTerm], arms: &[(&SelectCore, Vec<Field>)]) -> Vec<OrderingTerm> {
    let mut result = terms.to_vec();
    for term in &mut result {
        let expr = strip_collate(&term.expr);
        if result_position(expr).is_some() {
            continue;
        }
        let mut position = None;
        for (core, fields) in arms {
            if let ExprKind::Identifier(names) = &expr.kind
                && names.len() == 1
            {
                position = fields.iter().position(|f| same(&f.name, &names[0].value));
            }
            if position.is_none()
                && let SelectCore::Select(q) = core
                && q.columns.len() == fields.len()
            {
                position = q.columns.iter().position(
                    |c| matches!(c,ResultColumn::Expr {expr:e,..} if expr_equivalent(e,expr)),
                );
            }
            if position.is_some() {
                break;
            }
        }
        if let Some(i) = position {
            order_position(&mut term.expr, i + 1);
        }
    }
    result
}

fn subquery_columns(arms: &[(&SelectCore, Vec<Field>)]) -> Vec<Field> {
    // sqlite3SubqueryColumnTypes, sqlite3.c:144043-144126. Derived columns
    // keep leftmost collation and lose coercing affinity on mixed type classes.
    let Some((core, first)) = arms.first() else {
        return Vec::new();
    };
    let mut fields = first.clone();
    for (i, field) in fields.iter_mut().enumerate() {
        field.explicit_collation = false;
        field.collation = Some(field.collation.unwrap_or(Collation::Binary));
        let mask = arms
            .iter()
            .skip(1)
            .filter_map(|(_, fields)| fields.get(i))
            .fold(0, |mask, f| mask | f.data_type);
        let numeric = matches!(
            field.affinity,
            Some(Affinity::Integer | Affinity::Real | Affinity::Numeric)
        );
        if (field.affinity == Some(Affinity::Text) && mask & 1 != 0) || (numeric && mask & 2 != 0) {
            field.affinity = Some(Affinity::Blob);
            field.declared = Some("BLOB".into());
        } else if numeric
            && let SelectCore::Select(select) = core
            && let Some(ResultColumn::Expr { expr, .. }) = select.columns.get(i)
            && matches!(strip_parentheses(expr).kind, ExprKind::Cast { .. })
        {
            // FLEXNUM has numeric comparison affinity without forcing the
            // storage class of integer/real results from the other arms.
            field.affinity = Some(Affinity::Numeric);
            field.declared = Some("NUM".into());
        }
    }
    fields
}
fn order_position(expr: &mut Expr, position: usize) {
    match &mut expr.kind {
        ExprKind::Collate { expr, .. } | ExprKind::Parenthesized(expr) => {
            order_position(expr, position)
        }
        _ => expr.kind = ExprKind::Literal(Literal::Number(position.to_string())),
    }
}

// Canonical fields stay in FROM order. Only `order` changes physical loop nesting.
struct JoinPlan {
    fields: Vec<Field>,
    loops: Vec<JoinLoop>,
    terms: Vec<Expr>,
    order: Vec<usize>,
    constants: Vec<Expr>,
}
struct JoinLoop {
    item: FromItem,
    offset: usize,
    end: usize,
    requires: u64,
    left: bool,
    on: Vec<Expr>,
    local: Vec<Expr>,
    filters: Vec<Expr>,
    probes: Vec<Expr>,
    cache: Option<Rc<Vec<Vec<Value>>>>,
    /// A cacheable WHERE term follows another one, so the per-row test (`local` first) does not
    /// follow the WHERE order SQLite uses (sqlite3.c:158575-158651).
    reordered: bool,
}
fn split_conjuncts(expr: &Expr, result: &mut Vec<Expr>) {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        if !bind::constant_false(e) {
            match &e.kind {
                ExprKind::Binary {
                    op: BinaryOp::And,
                    left,
                    right,
                } => {
                    pending.push(right);
                    pending.push(left);
                    continue;
                }
                ExprKind::Parenthesized(e) => {
                    pending.push(e);
                    continue;
                }
                _ => {}
            }
        }
        result.push(e.clone());
    }
}
impl<V: Vfs> Evaluator<'_, V> {
    fn join_dependencies(
        &mut self,
        expr: &Expr,
        plan: &JoinPlan,
        outer: &[Scope<'_>],
    ) -> Result<u64> {
        let origins: Vec<_> = plan
            .loops
            .iter()
            .enumerate()
            .flat_map(|(i, l)| (l.offset..l.end).map(move |_| 1u64 << i))
            .collect();
        self.expr_dependencies(expr, &scopes_with(&plan.fields, &[], outer), 0, &origins)
    }
    fn expr_dependencies(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
        depth: usize,
        origins: &[u64],
    ) -> Result<u64> {
        let mut pending = vec![expr];
        let mut mask = 0;
        while let Some(e) = pending.pop() {
            if bind::constant_false(e) {
                continue;
            }
            let names = match &e.kind {
                ExprKind::Identifier(names) => Some(names.as_slice()),
                ExprKind::BooleanName { name, .. } => Some(std::slice::from_ref(name)),
                ExprKind::Exists(q)
                | ExprKind::Subquery(q)
                | ExprKind::In {
                    set: InSet::Select(q),
                    ..
                } => {
                    mask |= self.select_dependencies(q, scopes, depth, origins)?;
                    None
                }
                _ => None,
            };
            if let Some(names) = names
                && let Some((d, column)) = bind::resolve(names, scopes)?
                && d == depth
            {
                mask |= origins.get(column).copied().unwrap_or(0);
            }
            pending.extend(bind::children(e));
        }
        Ok(mask)
    }
    fn source_dependencies(
        &mut self,
        items: &[FromItem],
        scopes: &[Scope<'_>],
        outer: &[Scope<'_>],
        depth: usize,
        origins: &[u64],
    ) -> Result<u64> {
        let mut mask = 0;
        for item in items {
            if let Some(JoinConstraint::On(e)) = &item.constraint {
                mask |= self.expr_dependencies(e, scopes, depth + 1, origins)?;
            }
            match &item.source {
                TableSource::Subquery(q) => {
                    mask |= self.select_dependencies(q, outer, depth, origins)?
                }
                TableSource::Group(group) => {
                    // ON inside an aliased group binds before the group's output is renamed.
                    let plan = self.join_plan(group, outer)?;
                    mask |= self.source_dependencies(
                        group,
                        &scopes_with(&plan.fields, &[], outer),
                        outer,
                        depth,
                        origins,
                    )?;
                }
                _ => {}
            }
        }
        Ok(mask)
    }
    fn select_dependencies(
        &mut self,
        q: &Select,
        outer: &[Scope<'_>],
        depth: usize,
        origins: &[u64],
    ) -> Result<u64> {
        let mut mask = 0;
        for core in std::iter::once(&q.first).chain(q.compounds.iter().map(|(_, c)| c)) {
            match core {
                SelectCore::Values(rows) => {
                    for e in rows.iter().flatten() {
                        mask |= self.expr_dependencies(e, outer, depth, origins)?;
                    }
                }
                SelectCore::Select(select) => {
                    let plan = self.join_plan(&select.from, outer)?;
                    let scopes = scopes_with(&plan.fields, &[], outer);
                    let (fields, projections) =
                        self.projections(&select.columns, &plan.fields, &scopes)?;
                    for p in &projections {
                        if let Projection::Expr(e) = p {
                            mask |= self.expr_dependencies(e, &scopes, depth + 1, origins)?;
                        }
                    }
                    for e in select
                        .where_clause
                        .iter()
                        .chain(&select.group_by)
                        .chain(&select.having)
                        .chain(q.order_by.iter().map(|o| &o.expr))
                    {
                        let mut e = e.clone();
                        expand_aliases(&mut e, &fields, &projections, &plan.fields, &scopes)?;
                        mask |= self.expr_dependencies(&e, &scopes, depth + 1, origins)?;
                    }
                    mask |=
                        self.source_dependencies(&select.from, &scopes, outer, depth, origins)?;
                }
            }
        }
        if let Some(l) = &q.limit {
            mask |= self.expr_dependencies(&l.count, outer, depth, origins)?;
            if let Some(e) = &l.offset {
                mask |= self.expr_dependencies(e, outer, depth, origins)?;
            }
        }
        Ok(mask)
    }
}
impl JoinPlan {
    fn schedule<V: Vfs>(
        &mut self,
        eval: &mut Evaluator<'_, V>,
        predicate: Option<&Expr>,
        outer: &[Scope<'_>],
    ) -> Result<()> {
        if let Some(e) = predicate {
            split_conjuncts(e, &mut self.terms);
        }
        let masks = self
            .terms
            .iter()
            .map(|e| eval.join_dependencies(e, self, outer))
            .collect::<Result<Vec<_>>>()?;
        let on_masks = self
            .loops
            .iter()
            .flat_map(|l| l.on.iter())
            .map(|e| eval.join_dependencies(e, self, outer))
            .collect::<Result<Vec<_>>>()?;
        let mut bound = 0u64;
        while self.order.len() < self.loops.len() {
            let mut best = None;
            let mut score = 0;
            for (i, l) in self.loops.iter().enumerate() {
                let bit = 1u64 << i;
                if bound & bit != 0 || l.requires & !bound != 0 {
                    continue;
                }
                let count = if bound == 0 {
                    usize::from(masks.iter().chain(&on_masks).any(|&m| m == bit))
                } else {
                    masks
                        .iter()
                        .chain(&on_masks)
                        .filter(|&&m| m & bit != 0 && m & bound != 0)
                        .count()
                };
                if best.is_none() || count > score {
                    best = Some(i);
                    score = count;
                }
            }
            let i = best.ok_or_else(|| error("invalid join dependencies"))?;
            self.order.push(i);
            bound |= 1u64 << i;
        }
        for (expr, mask) in std::mem::take(&mut self.terms).into_iter().zip(masks) {
            if mask == 0 {
                self.constants.push(expr);
                continue;
            }
            let i = self
                .order
                .iter()
                .rev()
                .copied()
                .find(|i| mask & (1u64 << i) != 0)
                .ok_or_else(crate::corrupt)?;
            if mask == 1u64 << i
                && !self.loops[i].left
                // Ordering/grouping caches contain unfiltered rows. Predicates
                // newly moved from HAVING must still run on each candidate.
                && self.loops[i].cache.is_none()
                && !matches!(self.loops[i].item.source, TableSource::Group(_))
                && cacheable_predicate(&expr)
            {
                self.loops[i].reordered |= !self.loops[i].filters.is_empty();
                self.loops[i].local.push(expr);
            } else {
                self.loops[i].filters.push(expr);
            }
        }
        for &i in &self.order {
            // WHERE must never narrow an outer join's match set: the null-extension
            // decision uses ON alone (sqlite3.c:158748-158786).
            self.loops[i].probes = if self.loops[i].left {
                self.loops[i].on.clone()
            } else {
                self.loops[i].filters.clone()
            };
        }
        Ok(())
    }
}
enum SourceRows {
    Cached {
        rows: Rc<Vec<Vec<Value>>>,
        next: usize,
    },
    Table(Box<TableScan>),
    Group(Box<JoinCursor>),
}
struct TableScan {
    table: Table,
    records: catalog::RecordCursor<mica_storage::paged_btree::PagedCursor>,
}
impl SourceRows {
    fn next<V: Vfs>(
        &mut self,
        eval: &mut Evaluator<'_, V>,
        outer: &[Scope<'_>],
    ) -> Result<Option<Vec<Value>>> {
        match self {
            Self::Cached { rows, next } => {
                let row = rows.get(*next).cloned();
                *next = next.saturating_add(1);
                Ok(row)
            }
            Self::Table(scan) => scan
                .records
                .next(eval.state.database(scan.table.schema))?
                .map(|(rowid, values)| scan.table.record_values(rowid, values))
                .transpose(),
            Self::Group(c) => c.next(eval, outer),
        }
    }
}
#[derive(Default)]
struct JoinFrame {
    source: Option<SourceRows>,
    matched: bool,
    extended: bool,
}
struct JoinCursor {
    plan: JoinPlan,
    frames: Vec<JoinFrame>,
    row: Vec<Value>,
    level: usize,
    started: bool,
    done: bool,
    stream_table: bool,
    /// Stream the table from its largest rowid down (`RowidScan`).
    reverse: bool,
    /// End after the first row (`RowidScan` for min()/max()).
    first_only: bool,
}
impl JoinCursor {
    fn new(plan: JoinPlan) -> Self {
        Self {
            row: vec![Value::Null; plan.fields.len()],
            frames: (0..plan.loops.len())
                .map(|_| JoinFrame::default())
                .collect(),
            plan,
            level: 0,
            started: false,
            done: false,
            stream_table: false,
            reverse: false,
            first_only: false,
        }
    }
    fn next<V: Vfs>(
        &mut self,
        eval: &mut Evaluator<'_, V>,
        outer: &[Scope<'_>],
    ) -> Result<Option<Vec<Value>>> {
        if self.done {
            return Ok(None);
        }
        if !self.started {
            self.started = true;
            if !test_terms(
                eval,
                &self.plan.constants,
                &self.plan.fields,
                &self.row,
                outer,
            )? {
                self.done = true;
                return Ok(None);
            }
        }
        // sqlite3.c:166708-166773: each loop tests all newly bound predicates,
        // emits one joined row, then resumes its innermost cursor on the next pull.
        loop {
            if self.level == self.plan.order.len() {
                if self.level == 0 || self.first_only {
                    self.done = true;
                } else {
                    self.level -= 1;
                }
                return Ok(Some(self.row.clone()));
            }
            let i = self.plan.order[self.level];
            if self.frames[self.level].source.is_none() {
                let l = &mut self.plan.loops[i];
                let source = if let TableSource::Group(items) = &l.item.source {
                    let mut plan = eval.join_plan(items, outer)?;
                    plan.schedule(eval, None, outer)?;
                    SourceRows::Group(Box::new(Self::new(plan)))
                } else {
                    let scopes = scopes_with(&self.plan.fields, &self.row, outer);
                    let local = !l.local.is_empty();
                    let candidates = if local && l.cache.is_some() {
                        None
                    } else {
                        eval.join_candidates(
                            &l.item,
                            l.offset..l.end,
                            if local { &l.local } else { &l.probes },
                            &scopes,
                        )?
                    };
                    if self.stream_table
                        && l.cache.is_none()
                        && candidates.is_none()
                        && let TableSource::Table(name) = &l.item.source
                        && let Some(table) = eval.lookup_table(name)?
                    {
                        // Btree cursors are independent values (btree.rs:3-10),
                        // so even same-table correlated subqueries can re-enter.
                        let records = catalog::RecordCursor::open(
                            eval.state.database(table.schema),
                            table.root,
                        )?;
                        let records = if self.reverse {
                            records.reversed()
                        } else {
                            records
                        };
                        self.frames[self.level].source =
                            Some(SourceRows::Table(Box::new(TableScan { table, records })));
                        continue;
                    }
                    // select_core chooses a RowidScan only for a table that streams here.
                    if self.reverse || self.first_only {
                        return Err(crate::corrupt());
                    }
                    let rows = if let Some(rows) = &l.cache
                        && (local || candidates.is_none())
                    {
                        Rc::clone(rows)
                    } else {
                        let probed = candidates.is_some();
                        let rows = if let Some(rows) = candidates {
                            rows
                        } else {
                            let relation = match &l.item.source {
                                TableSource::Table(t) => eval.table_source(
                                    t,
                                    l.item.alias.as_ref().map(|a| a.value.as_str()),
                                    outer,
                                    false,
                                )?,
                                TableSource::Subquery(q) => {
                                    let mut relation = eval.query(q, outer, false)?;
                                    relation.make_source();
                                    relation
                                }
                                TableSource::Group(_) => return Err(crate::corrupt()),
                            };
                            if let Some(e) = relation.failure {
                                return Err(e);
                            }
                            relation.rows
                        };
                        let rows = if local {
                            let mut filtered = Vec::new();
                            for row in rows {
                                let target = self
                                    .row
                                    .get_mut(l.offset..l.end)
                                    .ok_or_else(crate::corrupt)?;
                                if target.len() != row.len() {
                                    return Err(crate::corrupt());
                                }
                                target.clone_from_slice(&row);
                                if test_terms(eval, &l.local, &self.plan.fields, &self.row, outer)?
                                {
                                    filtered.push(row);
                                }
                            }
                            filtered
                        } else {
                            rows
                        };
                        let rows = Rc::new(rows);
                        if local || !probed {
                            l.cache = Some(Rc::clone(&rows));
                        }
                        rows
                    };
                    SourceRows::Cached { rows, next: 0 }
                };
                self.frames[self.level] = JoinFrame {
                    source: Some(source),
                    matched: false,
                    extended: false,
                };
            }
            let frame = &mut self.frames[self.level];
            let l = &self.plan.loops[i];
            let candidate = frame
                .source
                .as_mut()
                .ok_or_else(crate::corrupt)?
                .next(eval, outer)?;
            if let Some(row) = candidate {
                let target = self
                    .row
                    .get_mut(l.offset..l.end)
                    .ok_or_else(crate::corrupt)?;
                if target.len() != row.len() {
                    return Err(crate::corrupt());
                }
                target.clone_from_slice(&row);
                if matches!(frame.source, Some(SourceRows::Table(_)))
                    && !test_terms(eval, &l.local, &self.plan.fields, &self.row, outer)?
                {
                    continue;
                }
                if !test_terms(eval, &l.on, &self.plan.fields, &self.row, outer)? {
                    continue;
                }
                frame.matched = true;
            } else if l.left && !frame.matched && !frame.extended {
                frame.extended = true;
                self.row
                    .get_mut(l.offset..l.end)
                    .ok_or_else(crate::corrupt)?
                    .fill(Value::Null);
            } else {
                frame.source = None;
                if self.level == 0 {
                    self.done = true;
                    return Ok(None);
                }
                self.level -= 1;
                continue;
            }
            if test_terms(eval, &l.filters, &self.plan.fields, &self.row, outer)? {
                self.level += 1;
            }
        }
    }
}
fn test_terms<V: Vfs>(
    eval: &mut Evaluator<'_, V>,
    terms: &[Expr],
    fields: &[Field],
    row: &[Value],
    outer: &[Scope<'_>],
) -> Result<bool> {
    let scopes = scopes_with(fields, row, outer);
    for e in terms {
        if ops::truth(&eval.predicate_expr(e, &scopes, None)?) != Some(true) {
            return Ok(false);
        }
    }
    Ok(true)
}

struct AggregateSpec<'a> {
    id: (usize, usize),
    function: &'a FunctionCall,
    arg_fields: Vec<Field>,
    initial: mica_types::aggregate::Aggregate,
    keys: Vec<OrderKey>,
    minmax: bool,
}
struct AggregateState {
    id: (usize, usize),
    value: mica_types::aggregate::Aggregate,
    ordered: Vec<(Output, Vec<Value>)>,
    representative: Option<Vec<Value>>,
    chosen: bool,
}
impl AggregateState {
    fn step(&mut self, args: &[Value], row: &[Value], minmax: bool) -> Result<()> {
        let selected = self.value.step(args)?;
        if minmax && (selected || !self.chosen) {
            self.representative = Some(row.to_vec());
            self.chosen |= selected;
        }
        Ok(())
    }
}
struct AggregateGroup {
    key: Vec<Value>,
    row: Vec<Value>,
    seen: bool,
    states: Vec<AggregateState>,
}
impl AggregateGroup {
    fn new(key: Vec<Value>, row: Vec<Value>, specs: &[AggregateSpec<'_>]) -> Self {
        Self {
            key,
            row,
            seen: false,
            states: specs
                .iter()
                .map(|s| AggregateState {
                    id: s.id,
                    value: s.initial.clone(),
                    ordered: Vec::new(),
                    representative: None,
                    chosen: false,
                })
                .collect(),
        }
    }
    fn finish(mut self) -> Result<(crate::expr::Aggregates, Vec<Value>)> {
        let mut values = crate::expr::Aggregates::new();
        for state in self.states {
            values.insert(state.id, state.value.finalize()?);
            // sqlite3.c:150170-150235: bare columns come from the first row,
            // except that min/max can select a different representative.
            if let Some(row) = state.representative {
                self.row = row;
            }
        }
        Ok((values, self.row))
    }
}

fn flatten_inner_groups(items: &[FromItem], out: &mut Vec<FromItem>) {
    for item in items {
        if let TableSource::Group(group) = &item.source
            && item.alias.is_none()
            && item.constraint.is_none()
            && item
                .join
                .is_none_or(|j| !j.natural && j.kind != JoinKind::Left)
            && group
                .iter()
                .all(|i| i.join.is_none_or(|j| j.kind != JoinKind::Left))
        {
            let first = out.len();
            flatten_inner_groups(group, out);
            if let Some(first) = out.get_mut(first) {
                first.join = item.join;
            }
        } else {
            out.push(item.clone());
        }
    }
}

/// Whether the table has a column named like its rowid. Mica names the rowid's field `rowid`
/// (`table_fields`) and matches an ORDER BY name to a result name first (`order_keys`), so with a
/// real column `rowid` an unaliased `_rowid_` result takes `ORDER BY rowid`, which SQLite binds to
/// the column: an unaliased result name is no alias there (sqlite3.c:107527, 110539).
fn rowid_named(table: &Table) -> bool {
    (table.columns.iter()).any(|c| ["rowid", "_rowid_", "oid"].iter().any(|n| same(&c.name, n)))
}
/// Whether every node of `expr` is of a kind both engines evaluate alike, row by row and before
/// the scan: SQLite raises none of its errors while preparing where Mica raises it evaluating, and
/// no row gets another value, error or WHERE outcome. Not so:
/// - a hex literal: codeInteger rejects a negated minimum while generating code
///   (sqlite3.c:112288-112325, 113048-113053), even in a branch no row takes;
/// - unary minus over a parenthesized number: SQLite has no parentheses, so
///   -(9223372036854775808) is an integer for codeInteger and a real for Mica;
/// - LIKE, GLOB, MATCH and REGEXP: SQLite calls functions that validate the pattern and ESCAPE
///   before their NULL checks (128780-128810) and counts MATCH ... ESCAPE arguments while
///   resolving names (107192-107198);
/// - a function outside a short list, or with DISTINCT or ORDER BY (a scalar ORDER BY fails name
///   resolution, 107332); min()/max() with one argument are left to `rowid_minmax`;
/// - an IN list item with a collation of its own: SQLite compares a list with the left operand's
///   collation only (112115-112141, 111779-111782);
/// - subqueries, row values and RAISE.
fn audited(expr: &Expr, table: &Table, scopes: &[Scope<'_>]) -> Result<bool> {
    const FUNCTIONS: [&str; 7] = [
        "abs", "coalesce", "ifnull", "iif", "nullif", "typeof", "length",
    ];
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        let admitted = match &e.kind {
            ExprKind::Literal(Literal::Number(n)) => !n.starts_with("0x") && !n.starts_with("0X"),
            ExprKind::Unary {
                op: UnaryOp::Minus,
                expr: operand,
            } => {
                let number = matches!(
                    strip_parentheses(operand).kind,
                    ExprKind::Literal(Literal::Number(_))
                );
                !(number && matches!(operand.kind, ExprKind::Parenthesized(_)))
            }
            ExprKind::In {
                set: InSet::List(list),
                ..
            } => {
                let mut own = false;
                for item in list {
                    own = own || collated_item(item, table, scopes)?;
                }
                !own
            }
            ExprKind::Function(f) => {
                let name = f.name.value.as_str();
                !f.distinct
                    && f.order_by.is_empty()
                    && (FUNCTIONS.iter().any(|n| same(name, n))
                        || f.args.len() == 1 && (same(name, "min") || same(name, "max")))
            }
            ExprKind::Literal(_)
            | ExprKind::Identifier(_)
            | ExprKind::BooleanName { .. }
            | ExprKind::Parameter(_)
            | ExprKind::Parenthesized(_)
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Collate { .. }
            | ExprKind::IsNull { .. }
            | ExprKind::Between { .. }
            | ExprKind::Case { .. }
            | ExprKind::Cast { .. } => true,
            _ => false,
        };
        if !admitted {
            return Ok(false);
        }
        pending.extend(bind::children(e));
    }
    Ok(true)
}
/// Whether an IN list item may carry a collation of its own: a COLLATE, or a name bound to a
/// column declared with a collation other than BINARY (the rowid has none).
fn collated_item(item: &Expr, table: &Table, scopes: &[Scope<'_>]) -> Result<bool> {
    let mut pending = vec![item];
    while let Some(e) = pending.pop() {
        if matches!(e.kind, ExprKind::Collate { .. })
            || local_column(e, scopes)?
                .and_then(|c| table.columns.get(c))
                .is_some_and(|c| c.collation != Collation::Binary)
        {
            return Ok(true);
        }
        pending.extend(bind::children(e));
    }
    Ok(false)
}
/// The column of this query's table that `expr` names, if it is a name bound in the innermost scope.
fn local_column(expr: &Expr, scopes: &[Scope<'_>]) -> Result<Option<usize>> {
    let ExprKind::Identifier(names) = &expr.kind else {
        return Ok(None);
    };
    Ok(match bind::resolve(names, scopes)? {
        Some((0, column)) => Some(column),
        _ => None,
    })
}
fn is_rowid(table: &Table, column: usize) -> bool {
    column == table.columns.len() || table.rowid_alias == Some(column)
}
/// Whether some name in `expr` binds to the table's rowid (or its INTEGER PRIMARY KEY alias).
fn names_rowid(expr: &Expr, table: &Table, scopes: &[Scope<'_>]) -> Result<bool> {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        if local_column(e, scopes)?.is_some_and(|c| is_rowid(table, c)) {
            return Ok(true);
        }
        pending.extend(bind::children(e));
    }
    Ok(false)
}
/// Whether a scan in rowid order satisfies ORDER BY `keys` (bound to this query): the first key
/// names the rowid, and since the rowid is unique every later key that references the table or
/// is constant is satisfied too (wherePathSatisfiesOrderBy, sqlite3.c:165686-165768). After
/// `audited`, `bound_truth_name`, `never_null_test` and `alias_dependent`, every later key is one
/// of the two: it holds only this table's columns, literals, parameters, truth values and
/// constant functions (110714-110780), so it needs no check of its own.
fn rowid_order(table: &Table, keys: &[Expr], scopes: &[Scope<'_>]) -> Result<bool> {
    let Some(first) = keys.first() else {
        return Ok(false);
    };
    Ok(local_column(strip_collate(first), scopes)?.is_some_and(|c| is_rowid(table, c)))
}
/// `Some(descending)` when every aggregate is the same min() or max() of the bare rowid: SQLite's
/// min/max optimization then stops after the first row of a rowid-order scan (minMaxQuery,
/// sqlite3.c:147100-147137, 149804-149808; sqlite3WhereMinMaxOptEarlyOut, 160888-160902).
fn rowid_minmax(table: &Table, aggregates: &[&Expr], scopes: &[Scope<'_>]) -> Result<Option<bool>> {
    let mut max = None;
    for e in aggregates {
        let ExprKind::Function(f) = &e.kind else {
            return Ok(None);
        };
        let is_max = if same(&f.name.value, "max") {
            true
        } else if same(&f.name.value, "min") {
            false
        } else {
            return Ok(None);
        };
        let [arg] = f.args.as_slice() else {
            return Ok(None);
        };
        if f.distinct
            || f.filter.is_some()
            || !f.order_by.is_empty()
            || max.is_some_and(|m| m != is_max)
            || !local_column(strip_parentheses(arg), scopes)?.is_some_and(|c| is_rowid(table, c))
        {
            return Ok(None);
        }
        max = Some(is_max);
    }
    Ok(max)
}
/// Whether some name in `expr` binds to a column (of this query or an outer one). An unbound
/// double-quoted name is a string (lookupName, sqlite3.c:106822-106845) and an unbound TRUE/FALSE
/// a truth value (106847), so neither counts.
fn names_column(expr: &Expr, scopes: &[Scope<'_>]) -> Result<bool> {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        if let ExprKind::Identifier(names) = &e.kind
            && bind::resolve(names, scopes)?.is_some()
        {
            return Ok(true);
        }
        pending.extend(bind::children(e));
    }
    Ok(false)
}
/// The (scope, column) a name binds to, after parentheses.
fn bound_column(expr: &Expr, scopes: &[Scope<'_>]) -> Result<Option<(usize, usize)>> {
    match &strip_parentheses(expr).kind {
        ExprKind::Identifier(names) => bind::resolve(names, scopes),
        _ => Ok(None),
    }
}
/// WHERE constant propagation (propagateConstants, sqlite3.c:149311-149314, 146552-146652): with
/// two or more terms, a term `col = X`, `X = col` or `col IN (X)` (the parser's `col = +X`,
/// 175461-175466) with a constant X replaces `col` everywhere else in the WHERE. An IN list
/// naming `col` then becomes constant and eager, and a function of `col` is evaluated with X
/// before the row is rejected, so such a WHERE keeps the full evaluation. Any X without a name
/// bound to a column is taken as constant (SQLite also checks affinity and collation).
fn propagates_constant(terms: &[&Expr], scopes: &[Scope<'_>]) -> Result<bool> {
    if terms.len() < 2 {
        return Ok(false);
    }
    let mut fixed = Vec::new();
    for term in terms {
        match &strip_parentheses(term).kind {
            ExprKind::Binary {
                op: BinaryOp::Eq,
                left,
                right,
            } => {
                for (column, value) in [(left, right), (right, left)] {
                    if !names_column(value, scopes)?
                        && let Some(c) = bound_column(column, scopes)?
                    {
                        fixed.push(c);
                    }
                }
            }
            ExprKind::In {
                expr,
                set: InSet::List(list),
                negated: false,
            } => {
                if let [value] = list.as_slice()
                    && !names_column(value, scopes)?
                    && let Some(c) = bound_column(expr, scopes)?
                {
                    fixed.push(c);
                }
            }
            _ => {}
        }
    }
    for column in fixed {
        let mut uses = 0;
        for term in terms {
            let mut pending = vec![*term];
            while let Some(e) = pending.pop() {
                if let ExprKind::Identifier(names) = &e.kind
                    && bind::resolve(names, scopes)? == Some(column)
                {
                    uses += 1;
                }
                pending.extend(bind::children(e));
            }
        }
        if uses > 1 {
            return Ok(true);
        }
    }
    Ok(false)
}
fn is_null_literal(e: &Expr) -> bool {
    matches!(strip_parentheses(e).kind, ExprKind::Literal(Literal::Null))
}
/// Whether `expr` holds TRUE/FALSE bound to a column: SQLite's parser turns it into a truth value
/// inside a one-element IN list (sqlite3.c:110738-110743, 175461-175466), and
/// `propagates_constant` does not count its uses.
fn bound_truth_name(expr: &Expr, scopes: &[Scope<'_>]) -> Result<bool> {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        if let ExprKind::BooleanName { name, .. } = &e.kind
            && bind::resolve(std::slice::from_ref(name), scopes)?.is_some()
        {
            return Ok(true);
        }
        pending.extend(bind::children(e));
    }
    Ok(false)
}
/// Whether `expr` holds a null test of an operand that can never be NULL, which SQLite's name
/// resolution replaces by 0 or 1 (107087-107123; sqlite3ExprCanBeNull, 111065-111087): after
/// parentheses and unary +/-, the table's rowid or a NOT NULL column.
fn never_null_test(expr: &Expr, table: &Table, scopes: &[Scope<'_>]) -> Result<bool> {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        let operand = match &e.kind {
            ExprKind::IsNull { expr, .. } => Some(&**expr),
            ExprKind::Binary {
                op: BinaryOp::Is | BinaryOp::IsNot,
                left,
                right,
            } if is_null_literal(right) => Some(&**left),
            _ => None,
        };
        if let Some(mut operand) = operand {
            while let ExprKind::Parenthesized(inner)
            | ExprKind::Unary {
                op: UnaryOp::Plus | UnaryOp::Minus,
                expr: inner,
            } = &operand.kind
            {
                operand = inner;
            }
            if local_column(operand, scopes)?.is_some_and(|c| {
                is_rowid(table, c) || table.columns.get(c).is_some_and(|c| c.not_null.is_some())
            }) {
                return Ok(true);
            }
        }
        pending.extend(bind::children(e));
    }
    Ok(false)
}
/// Whether a name bound to no column may resolve differently in SQLite. SQLite tries such a name
/// in WHERE and ORDER BY against the `AS` aliases of the query (sqlite3.c:108013) before it
/// becomes a string (DQS) or a truth value (lookupName, 106758-106847), and a whole ORDER BY term
/// takes the first `AS` alias before any column (resolveAsName, 107513-107535). Mica expands any
/// result-column name in WHERE and ORDER BY (`expand_aliases`, `order_keys`) and never TRUE/FALSE.
/// Both agree on an ORDER BY term naming one `AS` alias that no other result column shares,
/// TRUE/FALSE naming no alias, and an unbound name in a result column (resolved before the
/// aliases are, 108013).
fn alias_dependent(
    q: &SelectQuery,
    order: &[OrderingTerm],
    results: &[Field],
    scopes: &[Scope<'_>],
) -> Result<bool> {
    let aliased = |name: &str| {
        q.columns
            .iter()
            .any(|c| matches!(c, ResultColumn::Expr { alias: Some(a), .. } if same(&a.value, name)))
    };
    let mut pending: Vec<&Expr> = q.where_clause.iter().collect();
    for term in order {
        if let ExprKind::Identifier(names) = &strip_collate(&term.expr).kind
            && let [name] = names.as_slice()
            && aliased(&name.value)
        {
            let named = results.iter().filter(|f| same(&f.name, &name.value));
            if named.count() > 1 {
                return Ok(true);
            }
            continue;
        }
        pending.push(&term.expr);
    }
    while let Some(e) = pending.pop() {
        match &e.kind {
            ExprKind::Identifier(names) if bind::resolve(names, scopes)?.is_none() => {
                return Ok(true);
            }
            ExprKind::BooleanName { name, .. }
                if aliased(&name.value)
                    && bind::resolve(std::slice::from_ref(name), scopes)?.is_none() =>
            {
                return Ok(true);
            }
            _ => {}
        }
        pending.extend(bind::children(e));
    }
    Ok(false)
}
/// Whether a branch walk of `expr` (sqlite3ExprIfTrue/IfFalse: AND, OR and NOT) meets a COLLATE
/// other than at a WHERE term's root (whereClauseInsert strips that one, sqlite3.c:158981).
/// SQLite evaluates such a node as a value (113988-114000), where AND and OR evaluate both
/// operands (113018-113043), while predicate_expr looks through COLLATE and short-circuits.
fn collate_in_branch(expr: &Expr, root: bool) -> bool {
    let mut pending = vec![(expr, root)];
    while let Some((e, root)) = pending.pop() {
        match &e.kind {
            ExprKind::Parenthesized(inner) => pending.push((&**inner, root)),
            ExprKind::Collate { .. } if !root => return true,
            ExprKind::Collate { expr: inner, .. } => pending.push((&**inner, root)),
            ExprKind::Binary {
                op: BinaryOp::And,
                left,
                right,
            } => pending.extend([(&**left, root), (&**right, root)]),
            ExprKind::Binary {
                op: BinaryOp::Or,
                left,
                right,
            } => pending.extend([(&**left, false), (&**right, false)]),
            ExprKind::Unary {
                op: UnaryOp::Not,
                expr: inner,
            } => pending.push((&**inner, false)),
            _ => {}
        }
    }
    false
}
/// Whether a CASE WHEN or iif() condition in `expr` has a COLLATE in its branch walk: SQLite
/// tests it with sqlite3ExprIfFalse from its root (sqlite3.c:113493-113504).
fn collated_condition(expr: &Expr) -> bool {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        let collated = match &e.kind {
            ExprKind::Case {
                operand: None,
                branches,
                ..
            } => branches.iter().any(|(c, _)| collate_in_branch(c, false)),
            ExprKind::Function(f) if same(&f.name.value, "iif") => {
                f.args.first().is_some_and(|c| collate_in_branch(c, false))
            }
            _ => false,
        };
        if collated {
            return true;
        }
        pending.extend(bind::children(e));
    }
    false
}
/// Whether `expr` holds a `||` that names no column. sqlite3ExprCodeRunJustOnce
/// (sqlite3.c:113570-113615) evaluates such a function-free constant before the scan
/// (120815-120834), and concatenation can fail there (OP_Concat, 94327-94329).
fn constant_concat(expr: &Expr, scopes: &[Scope<'_>]) -> Result<bool> {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        if matches!(
            e.kind,
            ExprKind::Binary {
                op: BinaryOp::Concat,
                ..
            }
        ) && !names_column(e, scopes)?
        {
            return Ok(true);
        }
        pending.extend(bind::children(e));
    }
    Ok(false)
}
// Only total, side-effect-free predicates can be cached across outer iterations.
// In particular functions/subqueries and potentially failing scalar arithmetic
// remain lazy, preserving LIMIT and the rows preceding a runtime error.
fn cacheable_predicate(expr: &Expr) -> bool {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        match &e.kind {
            ExprKind::Literal(_)
            | ExprKind::Parameter(_)
            | ExprKind::Identifier(_)
            | ExprKind::BooleanName { .. }
            | ExprKind::Parenthesized(_)
            | ExprKind::Collate { .. }
            | ExprKind::IsNull { .. }
            | ExprKind::Between { .. }
            | ExprKind::Unary { .. }
            | ExprKind::In {
                set: InSet::List(_),
                ..
            } => {}
            ExprKind::Binary {
                op:
                    BinaryOp::And
                    | BinaryOp::Or
                    | BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::Is
                    | BinaryOp::IsNot,
                ..
            } => {}
            _ => return false,
        }
        pending.extend(bind::children(e));
    }
    true
}
