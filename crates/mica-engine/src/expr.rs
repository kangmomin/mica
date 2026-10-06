//! SQLite expression semantics delegated to mica-types, with binding metadata.
use crate::{
    bind::{metadata, missing, pair_collation, resolve},
    error,
    eval::{Evaluator, FunctionEnv},
    query::{Field, Scope},
};
use mica_sql::ast::*;
use mica_storage::vfs::Vfs;
use mica_types::{
    Affinity, Collation, Result, Value, convert,
    functions::{self, Evaluation},
    ops, pattern,
};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
};

pub(crate) type Aggregates = BTreeMap<(usize, usize), Value>;
pub(crate) fn boolean(v: Option<bool>) -> Value {
    v.map_or(Value::Null, |b| Value::Integer(i64::from(b)))
}
pub(crate) fn is_null(v: &Value) -> bool {
    matches!(v, Value::Null)
}

/// One suspended node. Child/branch positions only advance, so a wide node
/// never rebuilds or rescans its dependency list after each child.
struct ExprFrame<'e> {
    node: &'e Expr,
    children: Vec<&'e Expr>,
    next: usize,
    folded: bool,
    inline_in: bool,
    metadata: Option<Field>,
    selected: Option<&'e Expr>,
    result: Option<Value>,
}
impl<'e> ExprFrame<'e> {
    fn new(node: &'e Expr, scopes: &[Scope<'_>]) -> Result<Self> {
        let folded = crate::bind::constant_false(node);
        let mut children = match &node.kind {
            ExprKind::Function(f) => f.args.iter().collect(),
            _ => crate::bind::children(node),
        };
        let mut inline_in = false;
        if let ExprKind::In {
            set: InSet::List(list),
            ..
        } = &node.kind
        {
            // sqlite3FindInIndex / sqlite3ExprCodeIN, sqlite3.c:111502-111517,
            // 112048-112141: small/nonconstant lists compare lazily. A larger
            // constant RHS is evaluated before the LHS to build its set.
            inline_in = list.len() <= 2 || !is_constant(list, scopes)?;
            if !inline_in {
                children.rotate_left(1);
            }
        }
        Ok(Self {
            node,
            children,
            next: 0,
            folded,
            inline_in,
            metadata: None,
            selected: None,
            result: None,
        })
    }
}
/// sqlite3ExprIsConstant over every expression of `list` (exprNodeIsConstant, sqlite3.c:110714-110790):
/// no column of any query (an unresolved double-quoted name is a string), no subquery, and functions
/// only when deterministic. Also sqlite3InRhsIsConstant (sqlite3.c:111237).
pub(crate) fn is_constant(list: &[Expr], scopes: &[Scope<'_>]) -> Result<bool> {
    let mut pending = list.iter().collect::<Vec<_>>();
    while let Some(expr) = pending.pop() {
        if crate::bind::constant_false(expr) {
            continue;
        }
        match &expr.kind {
            ExprKind::Identifier(names) => {
                if resolve(names, scopes)?.is_some()
                    || names.len() != 1
                    || names[0].quote != QuoteStyle::Double
                {
                    return Ok(false);
                }
            }
            ExprKind::BooleanName { name, .. }
                if resolve(std::slice::from_ref(name), scopes)?.is_some() =>
            {
                return Ok(false);
            }
            ExprKind::Function(f) => {
                let info = functions::lookup(&f.name.value, f.args.len())?;
                if !info.deterministic || info.evaluation == Evaluation::Aggregate {
                    return Ok(false);
                }
            }
            ExprKind::Subquery(_)
            | ExprKind::Exists(_)
            | ExprKind::In {
                set: InSet::Select(_) | InSet::Table(_),
                ..
            } => return Ok(false),
            _ => {}
        }
        pending.extend(crate::bind::children(expr));
    }
    Ok(true)
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn expr(
        &mut self,
        e: &Expr,
        scopes: &[Scope<'_>],
        aggs: Option<&Aggregates>,
    ) -> Result<Value> {
        let frame = self.trigger.clone();
        let scopes = crate::trigger::with_scope(scopes, frame.as_deref());
        let scopes = scopes.as_ref();
        // A legal SQLite expression can be 1,000 nodes deep. Keep that depth on
        // the heap, including the selected paths through lazy CASE/functions.
        let mut pending = vec![ExprFrame::new(e, scopes)?];
        let mut values = HashMap::new();
        while let Some(frame) = pending.last_mut() {
            if let Some(child) = self.next_dependency(frame, scopes, &mut values, aggs)? {
                pending.push(ExprFrame::new(child, scopes)?);
                continue;
            }
            let node = frame.node;
            let value = if frame.folded {
                Value::Integer(0)
            } else if let Some(result) = frame.result.take() {
                result
            } else if let Some(selected) = frame.selected {
                cached(&values, selected)?
            } else {
                self.expr_node(node, scopes, aggs, &values)?
            };
            for child in &frame.children {
                values.remove(&node_id(child));
            }
            values.insert(node_id(node), value);
            pending.pop();
        }
        values.remove(&node_id(e)).ok_or_else(crate::corrupt)
    }
    fn next_dependency<'e>(
        &mut self,
        frame: &mut ExprFrame<'e>,
        scopes: &[Scope<'_>],
        values: &mut HashMap<usize, Value>,
        aggs: Option<&Aggregates>,
    ) -> Result<Option<&'e Expr>> {
        if frame.folded {
            return Ok(None);
        }
        if let Some(selected) = frame.selected {
            return Ok((!values.contains_key(&node_id(selected))).then_some(selected));
        }
        match &frame.node.kind {
            ExprKind::Case {
                operand,
                branches,
                else_expr,
            } => {
                if let Some(operand) = operand {
                    if !values.contains_key(&node_id(operand)) {
                        return Ok(Some(operand));
                    }
                    if frame.metadata.is_none() {
                        frame.metadata = Some(self.expression_metadata(operand, scopes)?);
                    }
                }
                // sqlite3ExprCodeTarget TK_CASE (sqlite3.c:113455): each WHEN
                // is tested once, and only the chosen THEN/ELSE is evaluated.
                while let Some((condition, value)) = branches.get(frame.next) {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        values.entry(node_id(condition))
                    {
                        if operand.is_none() {
                            e.insert(self.predicate_expr(condition, scopes, aggs)?);
                        } else {
                            return Ok(Some(condition));
                        }
                    }
                    let c = cached(values, condition)?;
                    let matched = if let Some(operand) = operand {
                        ops::truth(&comparison(
                            BinaryOp::Eq,
                            &cached(values, operand)?,
                            frame.metadata.as_ref().ok_or_else(crate::corrupt)?,
                            &c,
                            &self.expression_metadata(condition, scopes)?,
                        )) == Some(true)
                    } else {
                        ops::truth(&c) == Some(true)
                    };
                    frame.next += 1;
                    if matched {
                        frame.selected = Some(value);
                        return Ok(Some(value));
                    }
                }
                frame.selected = else_expr.as_deref();
                if frame.selected.is_none() {
                    frame.result = Some(Value::Null);
                }
                Ok(frame.selected)
            }
            ExprKind::In {
                expr,
                set: InSet::List(list),
                negated,
            } if frame.inline_in => {
                if !values.contains_key(&node_id(expr)) {
                    return Ok(Some(expr));
                }
                if frame.metadata.is_none() {
                    frame.metadata = Some(self.expression_metadata(expr, scopes)?);
                }
                let left = cached(values, expr)?;
                while let Some(item) = list.get(frame.next) {
                    if !values.contains_key(&node_id(item)) {
                        return Ok(Some(item));
                    }
                    let mut right_meta = self.expression_metadata(item, scopes)?;
                    right_meta.affinity = None;
                    let comparison = comparison(
                        BinaryOp::Eq,
                        &left,
                        frame.metadata.as_ref().ok_or_else(crate::corrupt)?,
                        &cached(values, item)?,
                        &right_meta,
                    );
                    frame.next += 1;
                    match ops::truth(&comparison) {
                        Some(true) => {
                            frame.result = Some(boolean(Some(!negated)));
                            return Ok(None);
                        }
                        None => frame.result = Some(Value::Null),
                        _ => {}
                    }
                }
                frame.result.get_or_insert_with(|| boolean(Some(*negated)));
                Ok(None)
            }
            ExprKind::Function(f) => {
                match functions::lookup(&f.name.value, f.args.len())?.evaluation {
                    Evaluation::Aggregate => Ok(None),
                    Evaluation::Coalesce => {
                        while let Some(expr) = f.args.get(frame.next) {
                            if !values.contains_key(&node_id(expr)) {
                                return Ok(Some(expr));
                            }
                            frame.next += 1;
                            if !is_null(&cached(values, expr)?) {
                                frame.selected = Some(expr);
                                return Ok(None);
                            }
                        }
                        frame.result = Some(Value::Null);
                        Ok(None)
                    }
                    Evaluation::Iif => {
                        let condition = f.args.first().ok_or_else(crate::corrupt)?;
                        values.insert(
                            node_id(condition),
                            self.predicate_expr(condition, scopes, aggs)?,
                        );
                        let i = if ops::truth(&cached(values, condition)?) == Some(true) {
                            1
                        } else {
                            2
                        };
                        frame.selected = f.args.get(i);
                        Ok(frame.selected)
                    }
                    Evaluation::Eager => {
                        let child = frame.children.get(frame.next).copied();
                        frame.next += usize::from(child.is_some());
                        Ok(child)
                    }
                }
            }
            _ => {
                let child = frame.children.get(frame.next).copied();
                frame.next += usize::from(child.is_some());
                Ok(child)
            }
        }
    }
    fn expr_node(
        &mut self,
        e: &Expr,
        scopes: &[Scope<'_>],
        aggs: Option<&Aggregates>,
        cache: &HashMap<usize, Value>,
    ) -> Result<Value> {
        use ExprKind::*;
        Ok(match &e.kind {
            Literal(l) => match l {
                mica_sql::ast::Literal::Null => Value::Null,
                mica_sql::ast::Literal::Boolean(value) => Value::Integer(i64::from(*value)),
                mica_sql::ast::Literal::Number(n) => convert::numeric_literal(n, false)?,
                mica_sql::ast::Literal::String(s) => Value::text(s),
                mica_sql::ast::Literal::Blob(b) => Value::blob(b),
                mica_sql::ast::Literal::CurrentTime(_) => {
                    return Err(error("current time is not supported"));
                }
            },
            Identifier(names) => match resolve(names, scopes)? {
                Some((s, i)) => scopes[s].values.get(i).cloned().unwrap_or(Value::Null),
                None if names.len() == 1 && names[0].quote == QuoteStyle::Double => {
                    Value::text(&names[0].value)
                }
                None => return Err(missing(names)),
            },
            BooleanName { name, value } => match resolve(std::slice::from_ref(name), scopes)? {
                Some((s, i)) => scopes[s].values.get(i).cloned().unwrap_or(Value::Null),
                None => Value::Integer(i64::from(*value)),
            },
            Parameter(_) => self.value_at(e),
            Parenthesized(e) | Collate { expr: e, .. } => cached(cache, e)?,
            Unary { op, expr } => {
                if *op == UnaryOp::Minus
                    && let Literal(mica_sql::ast::Literal::Number(n)) = &expr.kind
                {
                    return convert::numeric_literal(n, true);
                }
                let value = cached(cache, expr)?;
                ops::unary(
                    match op {
                        UnaryOp::Plus => ops::UnaryOp::Plus,
                        UnaryOp::Minus => ops::UnaryOp::Minus,
                        UnaryOp::Not => ops::UnaryOp::Not,
                        UnaryOp::BitNot => ops::UnaryOp::BitNot,
                    },
                    &value,
                )
            }
            Binary { op, left, right } => {
                let l = cached(cache, left)?;
                let r = cached(cache, right)?;
                if matches!(
                    op,
                    BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Is
                        | BinaryOp::IsNot
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                ) {
                    if matches!(op, BinaryOp::Is | BinaryOp::IsNot)
                        && let Some(value) = unresolved_bool(right, scopes)?
                    {
                        let eq = ops::truth(&l) == Some(value);
                        return Ok(boolean(Some(if *op == BinaryOp::IsNot { !eq } else { eq })));
                    }
                    let lm = self.expression_metadata(left, scopes)?;
                    let rm = self.expression_metadata(right, scopes)?;
                    comparison(*op, &l, &lm, &r, &rm)
                } else {
                    let op = match op {
                        BinaryOp::Add => ops::BinaryOp::Add,
                        BinaryOp::Subtract => ops::BinaryOp::Subtract,
                        BinaryOp::Multiply => ops::BinaryOp::Multiply,
                        BinaryOp::Divide => ops::BinaryOp::Divide,
                        BinaryOp::Remainder => ops::BinaryOp::Remainder,
                        BinaryOp::BitAnd => ops::BinaryOp::BitAnd,
                        BinaryOp::BitOr => ops::BinaryOp::BitOr,
                        BinaryOp::ShiftLeft => ops::BinaryOp::ShiftLeft,
                        BinaryOp::ShiftRight => ops::BinaryOp::ShiftRight,
                        BinaryOp::And => ops::BinaryOp::And,
                        BinaryOp::Or => ops::BinaryOp::Or,
                        BinaryOp::Concat => ops::BinaryOp::Concat,
                        _ => return Err(error("unsupported operator")),
                    };
                    if op == ops::BinaryOp::Concat
                        && convert::text_bytes(&l)
                            .len()
                            .saturating_add(convert::text_bytes(&r).len())
                            > 1_000_000_000
                    {
                        return Err(mica_types::Error::new(
                            mica_types::ResultCode::TooBig,
                            "string or blob too big",
                        ));
                    }
                    ops::binary(op, &l, &r)
                }
            }
            IsNull { expr, negated } => boolean(Some(is_null(&cached(cache, expr)?) != *negated)),
            Between {
                expr,
                low,
                high,
                negated,
            } => {
                let v = cached(cache, expr)?;
                let vm = self.expression_metadata(expr, scopes)?;
                let l = cached(cache, low)?;
                let lm = self.expression_metadata(low, scopes)?;
                let h = cached(cache, high)?;
                let hm = self.expression_metadata(high, scopes)?;
                let v = ops::binary(
                    ops::BinaryOp::And,
                    &comparison(BinaryOp::Ge, &v, &vm, &l, &lm),
                    &comparison(BinaryOp::Le, &v, &vm, &h, &hm),
                );
                if *negated {
                    ops::unary(ops::UnaryOp::Not, &v)
                } else {
                    v
                }
            }
            In { expr, set, negated } => {
                let left = cached(cache, expr)?;
                let lm = self.expression_metadata(expr, scopes)?;
                if let InSet::Select(q) = set {
                    let relation = self.in_query_result(q, scopes, &lm)?;
                    return Ok(in_relation(&left, &lm, &relation, *negated));
                }
                if let InSet::Table(t) = set {
                    let relation = self.in_table_result(t, scopes, &lm)?;
                    return Ok(in_relation(&left, &lm, &relation, *negated));
                }
                let InSet::List(list) = set else {
                    return Err(crate::corrupt());
                };
                let mut values = Vec::new();
                for e in list {
                    let v = cached(cache, e)?;
                    let mut meta = self.expression_metadata(e, scopes)?;
                    meta.affinity = None;
                    values.push((v, meta));
                }
                let mut answer = Some(false);
                for (right, rm) in values {
                    let v = comparison(BinaryOp::Eq, &left, &lm, &right, &rm);
                    match ops::truth(&v) {
                        Some(true) => {
                            answer = Some(true);
                            break;
                        }
                        None => answer = None,
                        _ => {}
                    }
                }
                boolean(answer.map(|b| b != *negated))
            }
            Pattern {
                op,
                expr,
                pattern: p,
                escape,
                negated,
            } => {
                let value = cached(cache, expr)?;
                let pattern = cached(cache, p)?;
                let escape = escape.as_ref().map(|e| cached(cache, e)).transpose()?;
                if is_null(&value) || is_null(&pattern) || escape.as_ref().is_some_and(is_null) {
                    Value::Null
                } else {
                    let v = convert::text_bytes(&value);
                    let p = convert::text_bytes(&pattern);
                    let esc = escape.as_ref().map(convert::text_bytes);
                    let matched = match op {
                        PatternOp::Like => pattern::like(
                            p.as_bytes(),
                            v.as_bytes(),
                            esc.as_ref().map(|b| b.as_bytes()),
                        )?,
                        PatternOp::Glob => pattern::glob(p.as_bytes(), v.as_bytes()),
                        _ => return Err(error("pattern function is not supported")),
                    };
                    boolean(Some(matched != *negated))
                }
            }
            Case { .. } => return Err(crate::corrupt()),
            Cast { expr, type_name } => convert::cast(
                &cached(cache, expr)?,
                Affinity::from_declared_type(type_name.as_ref().map(|t| t.name.as_str())),
            ),
            Subquery(q) => self
                .subquery_result(q, scopes, 1, true, false)?
                .rows
                .first()
                .and_then(|r| r.first())
                .cloned()
                .unwrap_or(Value::Null),
            Exists(q) => boolean(Some(
                !self
                    .subquery_result(q, scopes, 2, true, false)?
                    .rows
                    .is_empty(),
            )),
            Function(f) => {
                let info = functions::lookup(&f.name.value, f.args.len())?;
                match info.evaluation {
                    Evaluation::Aggregate => aggs
                        .and_then(|a| a.get(&(e.span.start, e.span.end)))
                        .cloned()
                        .ok_or_else(|| error(format!("misuse of aggregate: {}()", f.name.value)))?,
                    Evaluation::Coalesce => {
                        let mut result = Value::Null;
                        for e in &f.args {
                            result = cached(cache, e)?;
                            if !is_null(&result) {
                                break;
                            }
                        }
                        result
                    }
                    Evaluation::Iif => {
                        let c = f
                            .args
                            .first()
                            .ok_or_else(|| error("missing function argument"))?;
                        let i = if ops::truth(&cached(cache, c)?) == Some(true) {
                            1
                        } else {
                            2
                        };
                        cached(
                            cache,
                            f.args
                                .get(i)
                                .ok_or_else(|| error("missing function argument"))?,
                        )?
                    }
                    Evaluation::Eager => {
                        let mut args = Vec::new();
                        let mut coll = None;
                        for e in &f.args {
                            args.push(cached(cache, e)?);
                            coll = coll.or(metadata(e, scopes)?.collation);
                        }
                        let context = FunctionEnv {
                            changes: self.state.changes,
                            total_changes: self.state.total_changes,
                            last_insert_rowid: self.state.last_insert_rowid,
                            collation: coll.unwrap_or(Collation::Binary),
                        };
                        functions::call_with_context(&f.name.value, &args, &context)?
                    }
                }
            }
            Row(_) => return Err(error("row value misused")),
            Raise { action, message } => {
                return self.raise(*action, message.as_ref().map(|n| n.value.as_str()));
            }
        })
    }
}
fn unresolved_bool(expr: &Expr, scopes: &[Scope<'_>]) -> Result<Option<bool>> {
    match &expr.kind {
        ExprKind::Literal(Literal::Boolean(value)) => Ok(Some(*value)),
        ExprKind::BooleanName { name, value }
            if resolve(std::slice::from_ref(name), scopes)?.is_none() =>
        {
            Ok(Some(*value))
        }
        ExprKind::Parenthesized(e) | ExprKind::Collate { expr: e, .. } => {
            unresolved_bool(e, scopes)
        }
        _ => Ok(None),
    }
}
pub(crate) fn comparison(op: BinaryOp, l: &Value, lm: &Field, r: &Value, rm: &Field) -> Value {
    let cmp = ops::compare(l, lm.affinity, r, rm.affinity, pair_collation(lm, rm));
    let b = match op {
        BinaryOp::Is | BinaryOp::IsNot => Some(
            cmp.map_or(is_null(l) && is_null(r), |c| c == Ordering::Equal)
                != (op == BinaryOp::IsNot),
        ),
        BinaryOp::Eq => cmp.map(|c| c == Ordering::Equal),
        BinaryOp::Ne => cmp.map(|c| c != Ordering::Equal),
        BinaryOp::Lt => cmp.map(|c| c == Ordering::Less),
        BinaryOp::Le => cmp.map(|c| c != Ordering::Greater),
        BinaryOp::Gt => cmp.map(|c| c == Ordering::Greater),
        BinaryOp::Ge => cmp.map(|c| c != Ordering::Less),
        _ => None,
    };
    boolean(b)
}

fn node_id(e: &Expr) -> usize {
    std::ptr::from_ref(e) as usize
}
fn cached(values: &HashMap<usize, Value>, e: &Expr) -> Result<Value> {
    values.get(&node_id(e)).cloned().ok_or_else(crate::corrupt)
}

enum PredicateTask<'a> {
    Eval(&'a Expr),
    Right(BinaryOp, &'a Expr),
    Combine(BinaryOp, Value),
    Not,
}
impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn predicate_expr(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
        aggs: Option<&Aggregates>,
    ) -> Result<Value> {
        self.condition(expr, scopes, aggs, true)
    }
    /// A branch condition. While it is evaluated, the subqueries in the operands that SQLite
    /// drops from it (`simplify_and_or`) are listed in `dropped`. `simplified` is false for a
    /// LEFT JOIN's ON terms: SQLite marks them EP_OuterON, and then no operand is ever dropped
    /// (ExprAlwaysTrue/ExprAlwaysFalse, sqlite3.c:18994-18995).
    pub(crate) fn condition(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
        aggs: Option<&Aggregates>,
        simplified: bool,
    ) -> Result<Value> {
        let mark = self.dropped.len();
        if simplified {
            simplify_and_or(expr, &mut self.dropped);
        }
        let result = self.branch(expr, scopes, aggs);
        self.dropped.truncate(mark);
        result
    }
    fn branch(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
        aggs: Option<&Aggregates>,
    ) -> Result<Value> {
        // Branch contexts use sqlite3ExprIfTrue/False (sqlite3.c:113874,114017).
        // An AND/OR used as a result value still evaluates both operands.
        let mut tasks = vec![PredicateTask::Eval(expr)];
        let mut values = Vec::new();
        while let Some(task) = tasks.pop() {
            match task {
                PredicateTask::Eval(e) => match &e.kind {
                    _ if crate::bind::constant_false(e) => values.push(Value::Integer(0)),
                    ExprKind::Binary {
                        op: op @ (BinaryOp::And | BinaryOp::Or),
                        left,
                        right,
                    } => {
                        tasks.push(PredicateTask::Right(*op, right));
                        tasks.push(PredicateTask::Eval(left));
                    }
                    ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr,
                    } => {
                        tasks.push(PredicateTask::Not);
                        tasks.push(PredicateTask::Eval(expr));
                    }
                    ExprKind::Parenthesized(e) | ExprKind::Collate { expr: e, .. } => {
                        tasks.push(PredicateTask::Eval(e))
                    }
                    _ => values.push(self.expr(e, scopes, aggs)?),
                },
                PredicateTask::Right(op, right) => {
                    let left = values.pop().ok_or_else(crate::corrupt)?;
                    if (op == BinaryOp::And && ops::truth(&left) == Some(false))
                        || (op == BinaryOp::Or && ops::truth(&left) == Some(true))
                    {
                        values.push(boolean(ops::truth(&left)));
                    } else {
                        tasks.push(PredicateTask::Combine(op, left));
                        tasks.push(PredicateTask::Eval(right));
                    }
                }
                PredicateTask::Combine(op, left) => {
                    let right = values.pop().ok_or_else(crate::corrupt)?;
                    values.push(ops::binary(
                        if op == BinaryOp::And {
                            ops::BinaryOp::And
                        } else {
                            ops::BinaryOp::Or
                        },
                        &left,
                        &right,
                    ));
                }
                PredicateTask::Not => {
                    let value = values.pop().ok_or_else(crate::corrupt)?;
                    values.push(ops::unary(ops::UnaryOp::Not, &value));
                }
            }
        }
        values.pop().ok_or_else(crate::corrupt)
    }
}

/// sqlite3ExprSimplifiedAndOr (sqlite3.c:110673-110685) applied to a branch condition without
/// evaluating anything. sqlite3ExprIfTrue/IfFalse simplify every AND/OR they code (113889,
/// 114063), so SQLite never runs the operands this drops; their subqueries are added to
/// `dropped`. Returns the node SQLite codes in place of `e`. The branch context continues
/// through NOT and IS [NOT] TRUE/FALSE (TK_NOT, TK_TRUTH). It also continues through COLLATE,
/// although SQLite codes a COLLATE operand as a value in CASE WHEN: a WHERE term
/// `(x OR 1) COLLATE BINARY` never runs x in O2, and listing more subqueries only keeps more of
/// them on the earlier plan. Mica itself still evaluates every operand as before (`branch`);
/// the list only keeps those subqueries on the plan from before ordered scans, where a reversed
/// or shortened scan would change which of their rows fails first.
fn simplify_and_or<'e>(e: &'e Expr, dropped: &mut Vec<Span>) -> &'e Expr {
    let node = unparenthesized(e);
    match &node.kind {
        ExprKind::Binary {
            op: op @ (BinaryOp::And | BinaryOp::Or),
            left,
            right,
        } => {
            let right = simplify_and_or(right, dropped);
            let left = simplify_and_or(left, dropped);
            let and = *op == BinaryOp::And;
            let (kept, gone) = if always(left, true) || always(right, false) {
                if and { (right, left) } else { (left, right) }
            } else if always(right, true) || always(left, false) {
                if and { (left, right) } else { (right, left) }
            } else {
                return node;
            };
            subqueries(gone, dropped);
            kept
        }
        ExprKind::Unary {
            op: UnaryOp::Not,
            expr,
        }
        | ExprKind::Collate { expr, .. } => {
            simplify_and_or(expr, dropped);
            node
        }
        ExprKind::Binary {
            op: BinaryOp::Is | BinaryOp::IsNot,
            left,
            right,
        } if matches!(
            unparenthesized(right).kind,
            ExprKind::BooleanName { .. } | ExprKind::Literal(Literal::Boolean(_))
        ) =>
        {
            simplify_and_or(left, dropped);
            node
        }
        _ => node,
    }
}

/// ExprAlwaysTrue/ExprAlwaysFalse (sqlite3.c:18994-18995): an integer literal that fits in 32
/// bits carries EP_IsTrue or EP_IsFalse (sqlite3ExprAlloc, 109288), and so does a TRUE/FALSE
/// keyword. A TRUE/FALSE that names a column counts as well, which only keeps more subqueries
/// on the earlier plan.
fn always(e: &Expr, truth: bool) -> bool {
    match &unparenthesized(e).kind {
        ExprKind::Literal(Literal::Number(n)) => matches!(
            mica_types::convert::numeric_literal(n, false),
            Ok(Value::Integer(v)) if (0..=i64::from(i32::MAX)).contains(&v) && (v != 0) == truth
        ),
        ExprKind::Literal(Literal::Boolean(b)) | ExprKind::BooleanName { value: b, .. } => {
            *b == truth
        }
        _ => false,
    }
}

fn unparenthesized(mut e: &Expr) -> &Expr {
    while let ExprKind::Parenthesized(inner) = &e.kind {
        e = inner;
    }
    e
}

/// The subqueries of `e` (scalar, EXISTS and IN), not looking inside them.
fn subqueries(e: &Expr, out: &mut Vec<Span>) {
    let mut pending = vec![e];
    while let Some(e) = pending.pop() {
        match &e.kind {
            ExprKind::Subquery(q) | ExprKind::Exists(q) => out.push(q.span),
            ExprKind::In {
                set: InSet::Select(q),
                ..
            } => out.push(q.span),
            _ => {}
        }
        pending.extend(crate::bind::children(e));
    }
}

fn in_relation(
    left: &Value,
    meta: &Field,
    input: &crate::query::InRelation,
    negated: bool,
) -> Value {
    let relation = &input.relation;
    let default = Field::unnamed();
    let right_meta = relation.comparison_field().unwrap_or(&default);
    // exprINAffinity/SRT_Set, sqlite3.c:111558,111738: the same affinity
    // applies to every arm's value when the compound RHS set is materialized.
    let affinity = relation.compound_affinity(meta);
    let converted_left = affinity.map(|a| convert::apply_affinity(left, a));
    let left = converted_left.as_ref().unwrap_or(left);
    let mut answer = Some(false);
    for row in &relation.rows {
        let right = row.first().unwrap_or(&Value::Null);
        let converted_right = affinity.map(|a| convert::apply_affinity(right, a));
        let right = converted_right.as_ref().unwrap_or(right);
        match ops::truth(&comparison(BinaryOp::Eq, left, meta, right, right_meta)) {
            Some(true) => {
                answer = Some(true);
                break;
            }
            None if is_null(left) || input.null_on_miss != Some(false) => answer = None,
            _ => {}
        }
    }
    boolean(answer.map(|value| value != negated))
}
