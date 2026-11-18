//! Prepare-time name, arity, affinity and collation resolution.
use crate::{
    catalog::{self, same},
    error,
    eval::Evaluator,
    query::{Field, Scope},
};
use mica_sql::{
    ast::*,
    lexer::{Lexer, TokenKind},
};
use mica_storage::vfs::Vfs;
use mica_types::{
    Affinity, Collation, Result, Value,
    functions::{self, Evaluation},
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Parameters {
    pub positions: BTreeMap<usize, usize>,
    pub names: BTreeMap<String, usize>,
    pub count: usize,
}
impl Parameters {
    pub(crate) fn parse(sql: &str) -> Result<Self> {
        let mut result = Self::default();
        let mut lexer = Lexer::new(sql);
        loop {
            let t = lexer.next_token()?;
            if t.kind == TokenKind::Eof {
                break;
            }
            if t.kind != TokenKind::Parameter {
                continue;
            }
            let index = if t.text == "?" {
                result.count + 1
            } else if let Some(n) = t.text.strip_prefix('?') {
                n.parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0 && *n <= 32766)
                    .ok_or_else(|| error("variable number must be between ?1 and ?32766"))?
            } else {
                result
                    .names
                    .get(&t.text)
                    .copied()
                    .unwrap_or(result.count + 1)
            };
            if index > 32766 {
                return Err(error("too many SQL variables"));
            }
            result.count = result.count.max(index);
            result.positions.insert(t.span.start, index);
            // sqlite3.c:109678: each index retains its first parameter name.
            if t.text != "?" && !result.names.values().any(|i| *i == index) {
                result.names.entry(t.text).or_insert(index);
            }
        }
        Ok(result)
    }
}

pub(crate) fn resolve(names: &[Name], scopes: &[Scope<'_>]) -> Result<Option<(usize, usize)>> {
    let Some(name) = names.last() else {
        return Ok(None);
    };
    let qualifier = names.iter().rev().nth(1).map(|n| n.value.as_str());
    let schema = names.iter().rev().nth(2).map(|n| n.value.as_str());
    for (depth, scope) in scopes.iter().enumerate() {
        let matches = |f: &Field| {
            qualifier.is_none_or(|q| f.table.as_deref().is_some_and(|t| same(t, q)))
                && schema.is_none_or(|s| f.schema.is_some_and(|db| same(s, db.name())))
        };
        let mut found = None;
        for (i, f) in scope.fields.iter().enumerate() {
            if !f.rowid
                && same(&f.name, &name.value)
                && matches(f)
                && (qualifier.is_some() || !f.hidden)
            {
                if found.is_some() {
                    return Err(error(format!(
                        "ambiguous column name: {}",
                        names
                            .iter()
                            .map(|n| n.value.as_str())
                            .collect::<Vec<_>>()
                            .join(".")
                    )));
                }
                found = Some(i);
            }
        }
        if found.is_none() && catalog::is_rowid(&name.value) {
            for (i, f) in scope.fields.iter().enumerate() {
                if f.rowid && matches(f) && (qualifier.is_some() || !f.hidden) {
                    if found.is_some() {
                        return Err(error(format!("no such column: {}", name.value)));
                    }
                    found = Some(i);
                }
            }
        }
        if let Some(i) = found {
            return Ok(Some((depth, i)));
        }
    }
    Ok(None)
}

pub(crate) fn missing(names: &[Name]) -> mica_types::Error {
    error(format!(
        "no such column: {}",
        names
            .iter()
            .map(|n| n.value.as_str())
            .collect::<Vec<_>>()
            .join(".")
    ))
}

pub(crate) fn metadata(expr: &Expr, scopes: &[Scope<'_>]) -> Result<Field> {
    let mut field = Field::unnamed();
    match &expr.kind {
        ExprKind::Identifier(names) => {
            if let Some((s, i)) = resolve(names, scopes)? {
                return Ok(scopes[s].fields[i].clone());
            }
        }
        ExprKind::BooleanName { name, .. } => {
            if let Some((s, i)) = resolve(std::slice::from_ref(name), scopes)? {
                return Ok(scopes[s].fields[i].clone());
            }
        }
        ExprKind::Parenthesized(e) => return metadata(e, scopes),
        ExprKind::Collate { expr: e, collation } => {
            field = metadata(e, scopes)?;
            field.collation = Some(catalog::collation(&collation.value)?);
            field.explicit_collation = true;
        }
        ExprKind::Cast { expr: e, type_name } => {
            field.affinity = Some(Affinity::from_declared_type(
                type_name.as_ref().map(|t| t.name.as_str()),
            ));
            field.declared = field.affinity.map(|a| {
                match a {
                    Affinity::Integer => "INT",
                    Affinity::Real => "REAL",
                    Affinity::Numeric => "NUM",
                    Affinity::Text => "TEXT",
                    Affinity::Blob => "BLOB",
                }
                .into()
            });
            let inner = metadata(e, scopes)?;
            field.collation = inner.collation;
            field.explicit_collation = inner.explicit_collation;
        }
        ExprKind::Unary {
            op: UnaryOp::Plus,
            expr: e,
        } => {
            // sqlite3ExprCollSeq, sqlite3.c:108604: only unary + carries
            // inherited collation. Explicit COLLATE is handled below for all ops.
            let inner = metadata(e, scopes)?;
            field.collation = inner.collation;
            field.explicit_collation = inner.explicit_collation;
        }
        _ => {}
    }
    if let Some(c) = catalog::explicit_collation(expr)? {
        field.collation = Some(c);
        field.explicit_collation = true;
    }
    Ok(field)
}

pub(crate) fn pair_collation(a: &Field, b: &Field) -> Collation {
    if a.explicit_collation {
        a.collation.unwrap_or(Collation::Binary)
    } else if b.explicit_collation {
        b.collation.unwrap_or(Collation::Binary)
    } else {
        a.collation.or(b.collation).unwrap_or(Collation::Binary)
    }
}

pub(crate) fn children(expr: &Expr) -> Vec<&Expr> {
    match &expr.kind {
        ExprKind::Unary { expr, .. }
        | ExprKind::Collate { expr, .. }
        | ExprKind::IsNull { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Parenthesized(expr) => vec![expr],
        ExprKind::Binary { left, right, .. } => vec![left, right],
        ExprKind::Between {
            expr, low, high, ..
        } => vec![expr, low, high],
        ExprKind::In { expr, set, .. } => {
            let mut v = vec![expr.as_ref()];
            if let InSet::List(list) = set {
                v.extend(list.iter());
            }
            v
        }
        ExprKind::Pattern {
            expr,
            pattern,
            escape,
            ..
        } => {
            let mut v = vec![expr.as_ref(), pattern.as_ref()];
            v.extend(escape.as_deref());
            v
        }
        ExprKind::Case {
            operand,
            branches,
            else_expr,
        } => {
            let mut v = Vec::new();
            v.extend(operand.as_deref());
            for (a, b) in branches {
                v.push(a);
                v.push(b);
            }
            v.extend(else_expr.as_deref());
            v
        }
        ExprKind::Function(f) => {
            let mut v: Vec<_> = f.args.iter().collect();
            v.extend(f.order_by.iter().map(|t| &t.expr));
            v.extend(f.filter.as_deref());
            v
        }
        ExprKind::Row(v) => v.iter().collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn aggregates<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) -> Result<()> {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        if constant_false(expr) {
            continue;
        }
        if let ExprKind::Function(f) = &expr.kind
            && functions::lookup(&f.name.value, f.args.len())?.evaluation == Evaluation::Aggregate
        {
            out.push(expr);
            continue;
        }
        pending.extend(children(expr).into_iter().rev());
    }
    Ok(())
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn validate_expr(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
        allow_aggregate: bool,
    ) -> Result<()> {
        self.validate_expr_context(expr, scopes, allow_aggregate, !self.resolution_only)
    }

    /// UPSERT targets are resolved but never emitted as scalar expressions
    /// (sqlite3UpsertAnalyzeTarget, sqlite3.c:153489–153491).
    pub(crate) fn validate_upsert_target(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
    ) -> Result<()> {
        let previous = self.resolution_only;
        self.resolution_only = true;
        let result = self.validate_expr(expr, scopes, false);
        self.resolution_only = previous;
        result
    }

    fn validate_expr_context(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
        allow_aggregate: bool,
        scalar: bool,
    ) -> Result<()> {
        let frame = self.trigger.clone();
        let scopes = crate::trigger::with_scope(scopes, frame.as_deref());
        let scopes = scopes.as_ref();
        let mut pending = vec![(expr, allow_aggregate)];
        while let Some((expr, allow_aggregate)) = pending.pop() {
            if constant_false(expr) {
                continue;
            }
            match &expr.kind {
                ExprKind::Identifier(names) => {
                    if resolve(names, scopes)?.is_none()
                        && !(names.len() == 1 && names[0].quote == QuoteStyle::Double)
                    {
                        return Err(missing(names));
                    }
                }
                ExprKind::BooleanName { name, .. } => {
                    resolve(std::slice::from_ref(name), scopes)?;
                }
                ExprKind::Pattern {
                    op: PatternOp::Glob,
                    escape: Some(_),
                    ..
                } => {
                    // sqlite3ResolveExprNames, sqlite3.c:107319: ESCAPE adds
                    // a third argument to GLOB, which accepts exactly two.
                    return Err(error("wrong number of arguments to function GLOB()"));
                }
                ExprKind::Function(f) => {
                    let info = functions::lookup(&f.name.value, f.args.len())?;
                    if info.evaluation == Evaluation::Aggregate {
                        if !allow_aggregate {
                            return Err(error(format!(
                                "misuse of aggregate function {}()",
                                f.name.value
                            )));
                        }
                        if f.distinct && f.args.len() != 1 {
                            return Err(error(
                                "DISTINCT aggregates must have exactly one argument",
                            ));
                        }
                    } else if f.filter.is_some() {
                        return Err(error(format!(
                            "FILTER may not be used with non-aggregate {}()",
                            f.name.value
                        )));
                    }
                    pending.extend(children(expr).into_iter().rev().map(|e| {
                        (
                            e,
                            allow_aggregate && info.evaluation != Evaluation::Aggregate,
                        )
                    }));
                    continue;
                }
                ExprKind::Exists(q) => {
                    self.query(q, scopes, true)?;
                }
                ExprKind::Subquery(q) => {
                    let relation = self.query(q, scopes, true)?;
                    if scalar && relation.fields.len() != 1 {
                        return Err(error(format!(
                            "sub-select returns {} columns - expected 1",
                            relation.fields.len()
                        )));
                    }
                }
                ExprKind::In { set, .. } => match set {
                    InSet::Select(q) => {
                        let r = self.query(q, scopes, true)?;
                        if scalar && r.fields.len() != 1 {
                            return Err(error(format!(
                                "sub-select returns {} columns - expected 1",
                                r.fields.len()
                            )));
                        }
                    }
                    InSet::Table(t) => {
                        let r = self.table_source(t, None, scopes, true)?;
                        let count = r.fields.iter().filter(|f| !f.rowid).count();
                        if scalar && count != 1 {
                            return Err(error(format!(
                                "sub-select returns {count} columns - expected 1"
                            )));
                        }
                    }
                    _ => {}
                },
                ExprKind::Collate { collation, .. } if scalar => {
                    catalog::collation(&collation.value)?;
                }
                ExprKind::Raise { .. } if self.trigger.is_none() => {
                    return Err(error("RAISE() may only be used within a trigger-program"));
                }
                ExprKind::Row(_) if scalar => return Err(error("row value misused")),
                ExprKind::Binary {
                    op: BinaryOp::JsonExtract | BinaryOp::JsonExtractText,
                    ..
                } => return Err(error("JSON extraction is not supported")),
                _ => {}
            }
            pending.extend(
                children(expr)
                    .into_iter()
                    .rev()
                    .map(|e| (e, allow_aggregate)),
            );
        }
        Ok(())
    }

    pub(crate) fn expression_metadata(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
    ) -> Result<Field> {
        if self.resolution_only {
            // SELECT projections still need source names for nested resolution,
            // but their comparison collations are not emitted (153489–153491).
            return match &expr.kind {
                ExprKind::Identifier(_) | ExprKind::BooleanName { .. } => metadata(expr, scopes),
                ExprKind::Parenthesized(e) | ExprKind::Collate { expr: e, .. } => {
                    self.expression_metadata(e, scopes)
                }
                _ => Ok(Field::unnamed()),
            };
        }
        let frame = self.trigger.clone();
        let scopes = crate::trigger::with_scope(scopes, frame.as_deref());
        let scopes = scopes.as_ref();
        match &expr.kind {
            ExprKind::Subquery(q) => {
                let relation = self.query(q, scopes, true)?;
                let mut field = relation
                    .comparison_field()
                    .cloned()
                    .unwrap_or_else(Field::unnamed);
                // sqlite3ExprAffinity/CollSeq, sqlite3.c:108389,108583:
                // scalar SELECT keeps rightmost affinity, but has no collation.
                field.collation = None;
                field.explicit_collation = false;
                Ok(field)
            }
            ExprKind::Parenthesized(e) => self.expression_metadata(e, scopes),
            ExprKind::Collate { expr: e, collation } => {
                let mut f = self.expression_metadata(e, scopes)?;
                f.collation = Some(catalog::collation(&collation.value)?);
                f.explicit_collation = true;
                Ok(f)
            }
            _ => metadata(expr, scopes),
        }
    }
    pub(crate) fn value_at(&self, expr: &Expr) -> Value {
        self.params
            .positions
            .get(&expr.span.start)
            .and_then(|i| self.bindings.get(i - 1))
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// `known` is `expression_metadata(expr, scopes)` when the caller already has it: its
    /// affinity is reused for the node reached through parentheses and COLLATE, so a scalar
    /// subquery is not described again (each extra describe multiplies per nesting level).
    pub(crate) fn expression_data_type(
        &mut self,
        expr: &Expr,
        scopes: &[Scope<'_>],
        known: Option<&Field>,
    ) -> Result<u8> {
        // sqlite3ExprDataType, sqlite3.c:108443-108502. These are possible
        // classes, not the storage class observed in any particular row.
        let mut pending = vec![(expr, known)];
        let mut mask = 0;
        while let Some((e, known)) = pending.pop() {
            mask |= match &e.kind {
                // expression_metadata keeps the operand's affinity through both.
                ExprKind::Parenthesized(expr) | ExprKind::Collate { expr, .. } => {
                    pending.push((expr, known));
                    0
                }
                ExprKind::Unary {
                    op: UnaryOp::Plus,
                    expr,
                } => {
                    pending.push((expr, None));
                    0
                }
                ExprKind::Literal(Literal::Null) => 0,
                ExprKind::Literal(Literal::String(_)) => 2,
                ExprKind::Literal(Literal::Blob(_)) => 4,
                ExprKind::Binary {
                    op: BinaryOp::Concat,
                    ..
                } => 6,
                ExprKind::Function(_)
                | ExprKind::Parameter(_)
                | ExprKind::Pattern { negated: false, .. } => 7,
                ExprKind::BooleanName { name, .. }
                    if resolve(std::slice::from_ref(name), scopes)?.is_none() =>
                {
                    1
                }
                ExprKind::Identifier(_)
                | ExprKind::BooleanName { .. }
                | ExprKind::Subquery(_)
                | ExprKind::Cast { .. } => {
                    let affinity = match known {
                        Some(f) => f.affinity,
                        None => self.expression_metadata(e, scopes)?.affinity,
                    };
                    match affinity {
                        Some(Affinity::Integer | Affinity::Real | Affinity::Numeric) => 5,
                        Some(Affinity::Text) => 6,
                        _ => 7,
                    }
                }
                ExprKind::Case {
                    branches,
                    else_expr,
                    ..
                } => {
                    pending.extend(branches.iter().map(|(_, value)| (value, None)));
                    pending.extend(else_expr.as_deref().map(|e| (e, None)));
                    0
                }
                _ => 1,
            };
        }
        Ok(mask)
    }
}

pub(crate) fn rewrite_children(
    expr: &mut Expr,
    mut rewrite: impl FnMut(&mut Expr) -> Result<()>,
) -> Result<()> {
    match &mut expr.kind {
        ExprKind::Unary { expr, .. }
        | ExprKind::Collate { expr, .. }
        | ExprKind::IsNull { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Parenthesized(expr) => rewrite(expr)?,
        ExprKind::Binary { left, right, .. } => {
            rewrite(left)?;
            rewrite(right)?;
        }
        ExprKind::Between {
            expr, low, high, ..
        } => {
            rewrite(expr)?;
            rewrite(low)?;
            rewrite(high)?;
        }
        ExprKind::In { expr, set, .. } => {
            rewrite(expr)?;
            if let InSet::List(list) = set {
                for e in list {
                    rewrite(e)?;
                }
            }
        }
        ExprKind::Pattern {
            expr,
            pattern,
            escape,
            ..
        } => {
            rewrite(expr)?;
            rewrite(pattern)?;
            if let Some(e) = escape {
                rewrite(e)?;
            }
        }
        ExprKind::Case {
            operand,
            branches,
            else_expr,
        } => {
            if let Some(e) = operand {
                rewrite(e)?;
            }
            for (a, b) in branches {
                rewrite(a)?;
                rewrite(b)?;
            }
            if let Some(e) = else_expr {
                rewrite(e)?;
            }
        }
        ExprKind::Function(f) => {
            for e in &mut f.args {
                rewrite(e)?;
            }
            for t in &mut f.order_by {
                rewrite(&mut t.expr)?;
            }
            if let Some(e) = &mut f.filter {
                rewrite(e)?;
            }
        }
        ExprKind::Row(v) => {
            for e in v {
                rewrite(e)?;
            }
        }
        _ => {}
    }
    Ok(())
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn validate_stored_expr(
        &self,
        expr: &Expr,
        context: &str,
        deterministic: bool,
    ) -> Result<()> {
        // sqlite3.c:107018,107253,107439 (sqlite3ResolveNotValid).
        let mut pending = vec![expr];
        while let Some(e) = pending.pop() {
            match &e.kind {
                ExprKind::Parameter(_) => {
                    return Err(error(format!("parameters prohibited in {context}")));
                }
                ExprKind::Subquery(_)
                | ExprKind::Exists(_)
                | ExprKind::In {
                    set: InSet::Select(_) | InSet::Table(_),
                    ..
                } => return Err(error(format!("subqueries prohibited in {context}"))),
                ExprKind::Function(f)
                    if deterministic
                        && !functions::lookup(&f.name.value, f.args.len())?.deterministic =>
                {
                    return Err(error(format!(
                        "non-deterministic functions prohibited in {context}"
                    )));
                }
                _ => {}
            }
            pending.extend(children(e));
        }
        Ok(())
    }
}
pub(crate) fn constant_default(expr: &Expr) -> bool {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        match &e.kind {
            ExprKind::Identifier(_)
            | ExprKind::Parameter(_)
            | ExprKind::Subquery(_)
            | ExprKind::Exists(_)
            | ExprKind::Raise { .. }
            | ExprKind::In {
                set: InSet::Select(_) | InSet::Table(_),
                ..
            } => return false,
            _ => pending.extend(children(e)),
        }
    }
    true
}

pub(crate) fn constant_false(expr: &Expr) -> bool {
    // sqlite3.c:109471: an integer-zero operand folds an AND before binding.
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        match &e.kind {
            ExprKind::Literal(Literal::Boolean(false)) => return true,
            ExprKind::Literal(Literal::Number(n))
                if matches!(
                    mica_types::convert::numeric_literal(n, false),
                    Ok(Value::Integer(0))
                ) =>
            {
                return true;
            }
            ExprKind::Binary {
                op: BinaryOp::And,
                left,
                right,
            } => {
                pending.push(left);
                pending.push(right);
            }
            ExprKind::Parenthesized(e) => pending.push(e),
            _ => {}
        }
    }
    false
}
