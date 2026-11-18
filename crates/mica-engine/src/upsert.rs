//! U5a conflict-target preparation and the explicitly supported UPSERT subset.
//! SQLite 3.45.1: sqlite3UpsertAnalyzeTarget, sqlite3.c:153460–153576.
use crate::{
    bind,
    catalog::{self, Index, Table},
    error,
    eval::Evaluator,
    query::{Field, Scope, table_fields},
};
use mica_sql::ast::*;
use mica_storage::vfs::Vfs;
use mica_types::{Error, Result};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConflictTarget {
    Any,
    Rowid,
    Index(String),
}

fn gated(reason: &str) -> Error {
    error(format!("unsupported syntax: UPSERT ON CONFLICT ({reason})"))
}

/// Canonical destination: an IPK and every unshadowed rowid spelling are one slot.
fn destination(t: &Table, name: &str) -> Option<usize> {
    t.target(name).map(|i| canonical_column(t, i))
}
fn canonical_column(t: &Table, i: usize) -> usize {
    if t.rowid_alias == Some(i) {
        t.columns.len()
    } else {
        i
    }
}

/// sqlite3Insert's ipkColumn>=0, including an explicitly supplied NULL (133437).
pub(crate) fn rowid_supplied(t: &Table, insert: &Insert) -> bool {
    match &insert.source {
        InsertSource::DefaultValues => false,
        InsertSource::Select(_) if insert.columns.is_empty() => t.rowid_alias.is_some(),
        InsertSource::Select(_) => insert
            .columns
            .iter()
            .any(|n| destination(t, &n.value) == Some(t.columns.len())),
    }
}

fn values_count(insert: &Insert) -> Option<usize> {
    if let InsertSource::Select(q) = &insert.source
        && q.compounds.is_empty()
        && q.order_by.is_empty()
        && q.limit.is_none()
        && let SelectCore::Values(rows) = &q.first
    {
        return Some(rows.len());
    }
    None
}

fn update_fields(t: &Table, alias: Option<&Name>) -> Vec<Field> {
    let mut fields = table_fields(t, alias.map(|n| n.value.as_str()));
    // Name lookup tries the real table before the excluded pseudo-table
    // (106623–106652). These names are subsequently rejected by G3, but
    // preparation must not invent an ambiguity before reaching that gate.
    if catalog::same(alias.map_or(&t.name, |n| &n.value), "excluded") {
        return fields;
    }
    let mut excluded = table_fields(t, Some("excluded"));
    // TK_REGISTER pseudo-columns: declared names shadow rowid aliases, but
    // excluded has no column affinity/collation (106661–106674,108385–108432).
    for f in &mut excluded {
        f.hidden = true;
        f.schema = None;
        f.affinity = None;
        f.collation = None;
    }
    fields.extend(excluded);
    fields
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn validate_upsert(&mut self, t: &Table, insert: &Insert) -> Result<()> {
        // Called after writable_table and VALUES validation: sqlite3Insert,
        // sqlite3.c:132890,133123–133169. Even an empty source is validated.
        if t.root == 0 {
            return Err(error("cannot UPSERT a view"));
        }
        if let Some(target) = insert.upsert.first().and_then(|c| c.target.as_ref()) {
            for term in &target.terms {
                if let Some(nulls) = term.nulls {
                    return Err(error(format!(
                        "unsupported use of NULLS {}",
                        match nulls {
                            NullOrder::First => "FIRST",
                            NullOrder::Last => "LAST",
                        }
                    )));
                }
            }
        }
        // G8 precedes target analysis: target-WHERE bindings can change which
        // index SQLite prepares (153525–153528,114212–114234,91469–91480).
        if insert
            .upsert
            .iter()
            .any(|c| c.target_where_has_parameter || c.target_where_has_subquery)
        {
            return Err(gated("parameter or subquery in conflict target WHERE"));
        }
        let targets = self.analyze_upsert_targets(t, insert)?;
        let indexes = self.state.schema(t.schema).constraint_indexes(&t.name);
        let supplied = rowid_supplied(t, insert);
        let fields = update_fields(t, insert.alias.as_ref());
        let scopes = [Scope {
            fields: &fields,
            values: &[],
        }];
        for (clause, target) in insert.upsert.iter().zip(&targets) {
            // sqlite3UpsertDoUpdate is called only for emitted conflict checks:
            // rowid needs ipkColumn>=0; each unique index always emits its check.
            let emitted = match target {
                ConflictTarget::Rowid => supplied,
                ConflictTarget::Any => supplied || indexes.iter().any(|i| i.unique),
                ConflictTarget::Index(_) => true,
            };
            if emitted
                && let UpsertAction::DoUpdate {
                    assignments,
                    where_clause,
                } = &clause.action
            {
                for assignment in assignments {
                    for n in &assignment.columns {
                        if t.target(&n.value).is_none() {
                            return Err(error(format!("no such column: {}", n.value)));
                        }
                    }
                    if clause.do_update_has_row_value {
                        self.validate_upsert_assignment(assignment, &scopes)?;
                    } else {
                        self.validate_expr(&assignment.value, &scopes, false)?;
                    }
                }
                if let Some(e) = where_clause {
                    self.validate_expr(e, &scopes, false)?;
                }
            }
        }
        // G1–G7 follow SQLite's own preparation errors. They reject features
        // whose execution/statement-journal semantics are reserved for U5c.
        if insert.conflict.is_some() {
            return Err(gated("INSERT OR …"));
        }
        let Some(rows) = values_count(insert) else {
            return Err(gated("INSERT … SELECT"));
        };
        let mut seen = BTreeSet::new();
        if insert
            .columns
            .iter()
            .filter_map(|n| destination(t, &n.value))
            .any(|i| !seen.insert(i))
        {
            return Err(gated("repeated column"));
        }
        if insert.upsert.len() != 1 {
            return Err(gated("multiple ON CONFLICT clauses"));
        }
        if catalog::same(&t.name, "excluded")
            || insert
                .alias
                .as_ref()
                .is_some_and(|n| catalog::same(&n.value, "excluded"))
        {
            return Err(gated("table or alias named excluded"));
        }
        if self
            .state
            .schema(t.schema)
            .triggers
            .iter()
            .chain(&self.state.temp_catalog.triggers)
            .any(|tr| {
                tr.table_schema == t.schema
                    && catalog::same(&tr.definition.table.name.value, &t.name)
                    && matches!(
                        tr.definition.event,
                        TriggerEvent::Insert | TriggerEvent::Update(_)
                    )
            })
        {
            return Err(gated(&format!("triggers on {}", t.name)));
        }
        if t.rowid_conflict != Conflict::Abort
            || t.columns
                .iter()
                .any(|c| c.not_null.is_some_and(|p| p != Conflict::Abort))
            || indexes
                .iter()
                .any(|i| i.unique && i.conflict != Conflict::Abort)
        {
            return Err(gated("conflict policy other than ABORT"));
        }
        for clause in &insert.upsert {
            if let UpsertAction::DoUpdate { assignments, .. } = &clause.action {
                let mut seen = BTreeSet::new();
                let destinations: Vec<_> = assignments
                    .iter()
                    .flat_map(|a| &a.columns)
                    .filter_map(|n| destination(t, &n.value))
                    .collect();
                if destinations.iter().any(|i| !seen.insert(*i)) {
                    return Err(gated("repeated assignment"));
                }
                if destinations.contains(&t.columns.len()) {
                    return Err(gated("assignment to rowid"));
                }
                if clause.do_update_has_row_value {
                    return Err(gated("row-value assignment"));
                }
                if clause.do_update_has_subquery {
                    return Err(gated("subquery in DO UPDATE"));
                }
            }
        }
        self.check_upsert_settings()?;
        let target = targets.first().ok_or_else(crate::corrupt)?;
        // G7's four unconditional ABORT sources (133823–133890,125890–125913,
        // 134105–134146,134253–134334). An IPK's NOT NULL is not emitted.
        let abort_source = t
            .columns
            .iter()
            .enumerate()
            .any(|(i, c)| c.not_null.is_some() && t.rowid_alias != Some(i))
            || !t.checks.is_empty()
            || indexes.iter().any(|i| i.unique && !covers_index(target, i))
            || (matches!(target, ConflictTarget::Index(_)) && supplied);
        if rows > 1 && !abort_source {
            return Err(gated(
                "multi-row VALUES without NOT NULL, CHECK or an uncovered UNIQUE constraint",
            ));
        }
        Ok(())
    }

    fn validate_upsert_assignment(&mut self, a: &Assignment, scopes: &[Scope<'_>]) -> Result<()> {
        let value = unparenthesized(&a.value);
        let count = match &value.kind {
            ExprKind::Row(values) => {
                for e in values {
                    self.validate_expr(e, scopes, false)?;
                }
                values.len()
            }
            ExprKind::Subquery(q) => self.query(q, scopes, true)?.fields.len(),
            _ => {
                self.validate_expr(value, scopes, false)?;
                1
            }
        };
        if count != a.columns.len() {
            return Err(error(format!(
                "{} columns assigned {} values",
                a.columns.len(),
                count
            )));
        }
        Ok(())
    }

    fn check_upsert_settings(&self) -> Result<()> {
        if self.state.upsert_ignore_checks {
            return Err(gated("PRAGMA ignore_check_constraints"));
        }
        if self.state.upsert_count_changes {
            return Err(gated("PRAGMA count_changes"));
        }
        if self.state.upsert_journal_off {
            return Err(gated("PRAGMA journal_mode=OFF"));
        }
        Ok(())
    }

    fn analyze_upsert_targets(
        &mut self,
        t: &Table,
        insert: &Insert,
    ) -> Result<Vec<ConflictTarget>> {
        let fields = table_fields(t, insert.alias.as_ref().map(|n| n.value.as_str()));
        let scopes = [Scope {
            fields: &fields,
            values: &[],
        }];
        let index_fields = table_fields(t, None);
        let index_scopes = [Scope {
            fields: &index_fields,
            values: &[],
        }];
        let indexes = self.state.schema(t.schema).constraint_indexes(&t.name);
        let mut result = Vec::new();
        for (position, clause) in insert.upsert.iter().enumerate() {
            let Some(target) = &clause.target else {
                result.push(ConflictTarget::Any);
                continue;
            };
            for term in &target.terms {
                self.validate_upsert_target(&term.expr, &scopes)?;
            }
            if let Some(e) = &target.where_clause {
                self.validate_upsert_target(e, &scopes)?;
            }
            if target.terms.len() == 1
                && let Some(term) = target.terms.first()
                && resolved_column(&term.expr, &scopes)?
                    .is_some_and(|i| canonical_column(t, i) == t.columns.len())
            {
                result.push(ConflictTarget::Rowid);
                continue;
            }
            let terms = target
                .terms
                .iter()
                .map(|term| normalized(&term.expr, t, &scopes, &self.sql))
                .collect::<Result<Vec<_>>>()?;
            let predicate = target
                .where_clause
                .as_ref()
                .map(|e| normalized(e, t, &scopes, &self.sql))
                .transpose()?
                .flatten();
            let mut matched = None;
            for index in indexes
                .iter()
                .filter(|i| i.unique && i.terms.len() == terms.len())
            {
                if let Some(e) = &index.predicate {
                    let index_predicate = normalized(e, t, &index_scopes, &index.sql)?;
                    if predicate
                        .as_ref()
                        .zip(index_predicate.as_ref())
                        .is_none_or(|(a, b)| compare(a, b) != 0)
                    {
                        continue;
                    }
                }
                let mut all = true;
                for (i, term) in index.terms.iter().enumerate() {
                    // CREATE INDEX classifies a column after stripping all
                    // outer COLLATE nodes (124768–124802). AnalyzeTarget then
                    // rebuilds that key with exactly one COLLATE (153547–153550).
                    let mut bare = unparenthesized(&term.expr);
                    while let ExprKind::Collate { expr, .. } = &bare.kind {
                        bare = unparenthesized(expr);
                    }
                    let column = resolved_column(bare, &index_scopes)?.is_some();
                    let key_expr = if column { bare } else { &term.expr };
                    let Some(mut key) = normalized(key_expr, t, &index_scopes, &index.sql)? else {
                        all = false;
                        break;
                    };
                    // sqlite3.c:153533–153551: wrap only keys with no outer COLLATE.
                    if !matches!(key.kind, ExprKind::Collate { .. }) {
                        let collation = index
                            .spec
                            .fields
                            .get(i)
                            .ok_or_else(crate::corrupt)?
                            .collation;
                        key = Expr {
                            span: Span::default(),
                            kind: ExprKind::Collate {
                                expr: Box::new(key),
                                collation: Name {
                                    value: format!("{collation:?}").to_ascii_lowercase(),
                                    quote: QuoteStyle::Bare,
                                    span: Span::default(),
                                },
                            },
                        };
                    }
                    // Deliberately not a bijection: UNIQUE(a,a) can match (a,b).
                    if !terms.iter().flatten().any(|term| compare(term, &key) < 2) {
                        all = false;
                        break;
                    }
                }
                if all {
                    matched = Some(ConflictTarget::Index(index.name.clone()));
                    break;
                }
            }
            result.push(matched.ok_or_else(|| {
                let prefix = if insert.upsert.len() == 1 {
                    String::new()
                } else {
                    let n = position + 1;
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
                    format!("{n}{suffix} ")
                };
                error(format!(
                    "{prefix}ON CONFLICT clause does not match any PRIMARY KEY or UNIQUE constraint"
                ))
            })?);
        }
        Ok(result)
    }
}

fn covers_index(target: &ConflictTarget, index: &Index) -> bool {
    matches!(target, ConflictTarget::Any)
        || matches!(target, ConflictTarget::Index(name) if catalog::same(name, &index.name))
}
fn unparenthesized(mut expr: &Expr) -> &Expr {
    while let ExprKind::Parenthesized(inner) = &expr.kind {
        expr = inner;
    }
    expr
}
fn resolved_column(expr: &Expr, scopes: &[Scope<'_>]) -> Result<Option<usize>> {
    let names = match &unparenthesized(expr).kind {
        ExprKind::Identifier(names) => names.as_slice(),
        ExprKind::BooleanName { name, .. } => std::slice::from_ref(name),
        _ => return Ok(None),
    };
    Ok(bind::resolve(names, scopes)?.map(|(_, i)| i))
}

/// Normalize source locations and resolved column identities without evaluating
/// target terms. EP_IntValue (109263–109290) only canonicalizes unsigned i32
/// literals; large integers and real literals retain their exact token spelling.
fn normalized(expr: &Expr, t: &Table, scopes: &[Scope<'_>], sql: &str) -> Result<Option<Expr>> {
    let expr = unparenthesized(expr);
    if let Some(i) = resolved_column(expr, scopes)? {
        return Ok(Some(catalog::name_expr(
            &canonical_column(t, i).to_string(),
        )));
    }
    if matches!(
        expr.kind,
        ExprKind::Subquery(_)
            | ExprKind::Exists(_)
            | ExprKind::In {
                set: InSet::Select(_) | InSet::Table(_),
                ..
            }
    ) {
        return Ok(None);
    }
    // The engine deliberately retains some parse.y sugar in its AST. Lower
    // it only for UPSERT identity, without changing ordinary expression trees.
    // parse.y: IS NULL (175384–175408), NOT BETWEEN (175435–175443),
    // constant single-element IN (175446–175490), LIKE/GLOB (175341–175367).
    if let ExprKind::In {
        expr: left,
        set: InSet::List(list),
        negated,
    } = &expr.kind
        && let [right] = list.as_slice()
        && parser_constant(right)
        && !matches!(unparenthesized(left).kind, ExprKind::Row(_))
    {
        let Some(left) = normalized(left, t, scopes, sql)? else {
            return Ok(None);
        };
        // sqlite3ExprIsConstant resolves TRUE/FALSE during parsing, even when
        // a table has a column with that name (110738–110744).
        let Some(right) = normalized(right, t, &[], sql)? else {
            return Ok(None);
        };
        let right = node(ExprKind::Unary {
            op: UnaryOp::Plus,
            expr: Box::new(right),
        });
        let result = node(ExprKind::Binary {
            op: BinaryOp::Eq,
            left: Box::new(left),
            right: Box::new(right),
        });
        return Ok(Some(if *negated { negate(result) } else { result }));
    }
    let mut e = expr.clone();
    e.span = Span::default();
    if let Some((operand, negated)) = null_test(expr) {
        e.kind = if can_be_null(operand, t, scopes)? {
            ExprKind::IsNull {
                expr: Box::new(operand.clone()),
                negated,
            }
        } else {
            // resolveExprStep's NOT NULL strength reduction (107093–107125).
            ExprKind::Literal(Literal::Number(u8::from(negated).to_string()))
        };
    }
    if let ExprKind::Pattern {
        op,
        expr,
        pattern,
        escape,
        negated,
    } = &e.kind
    {
        let name = match op {
            PatternOp::Like => "like",
            PatternOp::Glob => "glob",
            PatternOp::Match => "match",
            PatternOp::Regexp => "regexp",
        };
        let mut args = vec![(**pattern).clone(), (**expr).clone()];
        args.extend(escape.as_deref().cloned());
        let call = node(ExprKind::Function(FunctionCall {
            name: Name {
                value: name.into(),
                quote: QuoteStyle::Bare,
                span: Span::default(),
            },
            distinct: false,
            explicit_all: false,
            star: false,
            args,
            order_by: Vec::new(),
            filter: None,
        }));
        e = if *negated { negate(call) } else { call };
    }
    if let ExprKind::Between { negated, .. } | ExprKind::In { negated, .. } = &mut e.kind
        && *negated
    {
        // NOT IN wraps the whole IN expression too (parse.y, 175484).
        *negated = false;
        e = negate(e);
    }
    match &mut e.kind {
        ExprKind::Identifier(names)
            if names.len() == 1 && names.first().is_some_and(|n| n.quote == QuoteStyle::Double) =>
        {
            e.kind = ExprKind::Literal(Literal::String(
                names.first().ok_or_else(crate::corrupt)?.value.clone(),
            ));
        }
        ExprKind::BooleanName { name, .. } => {
            // TRUEFALSE token spelling is significant (114314–114323).
            name.quote = QuoteStyle::Bare;
            name.span = Span::default();
        }
        ExprKind::Literal(Literal::Boolean(value)) => {
            e.kind = ExprKind::BooleanName {
                name: Name {
                    value: if *value { "true" } else { "false" }.into(),
                    quote: QuoteStyle::Bare,
                    span: Span::default(),
                },
                value: *value,
            };
        }
        ExprKind::Literal(Literal::Blob(bytes)) => {
            // Blob tokens compare by spelling, not decoded bytes (114319).
            if let Some(token) = expr.span.text(sql) {
                *bytes = token.as_bytes().to_vec();
            }
        }
        ExprKind::Literal(Literal::Number(n)) => {
            if let Some(i) = small_integer(n) {
                *n = i.to_string();
            }
        }
        ExprKind::Collate { collation, .. } => {
            collation.value.make_ascii_lowercase();
            collation.quote = QuoteStyle::Bare;
            collation.span = Span::default();
        }
        ExprKind::Cast {
            type_name: Some(name),
            ..
        } => {
            // The general parser canonicalizes built-in type names for schema
            // output. ExprCompare instead uses the original dequoted token.
            if let Some(raw) = name.span.text(sql) {
                let mut lexer = mica_sql::lexer::Lexer::new(raw);
                let token = lexer.next_token()?;
                name.name = if matches!(
                    token.kind,
                    mica_sql::lexer::TokenKind::Identifier(_) | mica_sql::lexer::TokenKind::String
                ) {
                    token.dequoted()
                } else {
                    raw.to_owned()
                };
            }
            name.span = Span::default();
        }
        ExprKind::Function(f) => {
            f.name.value.make_ascii_lowercase();
            f.name.quote = QuoteStyle::Bare;
            f.name.span = Span::default();
            f.explicit_all = false;
        }
        _ => {}
    }
    let mut comparable = true;
    bind::rewrite_children(&mut e, |child| {
        if let Some(normal) = normalized(child, t, scopes, sql)? {
            *child = normal;
        } else {
            comparable = false;
        }
        Ok(())
    })?;
    Ok(comparable.then_some(e))
}
fn small_integer(n: &str) -> Option<i32> {
    if let Some(hex) = n.strip_prefix("0x").or_else(|| n.strip_prefix("0X")) {
        i32::from_str_radix(hex, 16).ok()
    } else {
        n.parse::<i32>().ok().filter(|i| *i >= 0)
    }
}
/// sqlite3ExprCompare's 0/exact, 1/outer-COLLATE, 2/different convention
/// (114273–114359). Child comparisons must be exact; only the root tolerates
/// an extra COLLATE. In particular two explicit different collations differ.
fn compare(a: &Expr, b: &Expr) -> u8 {
    let int = |e: &Expr| match &e.kind {
        ExprKind::Literal(Literal::Number(n)) => small_integer(n),
        _ => None,
    };
    if int(a).is_some() || int(b).is_some() {
        return if int(a) == int(b) { 0 } else { 2 };
    }
    match (&a.kind, &b.kind) {
        (ExprKind::Collate { .. }, ExprKind::Collate { .. }) => {}
        (ExprKind::Collate { expr, .. }, _) if compare(expr, b) < 2 => return 1,
        (_, ExprKind::Collate { expr, .. }) if compare(a, expr) < 2 => return 1,
        _ => {}
    }
    if crate::query::expr_equivalent(a, b) {
        0
    } else {
        2
    }
}

/// One supported handler carried by the INSERT destination through streaming
/// and materialized VALUES sources; it never opens a nested DML counter boundary.
pub(crate) struct PreparedUpsert {
    target: ConflictTarget,
    clause: Upsert,
    rowid_supplied: bool,
    fields: Vec<Field>,
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn prepare_upsert_row(
        &mut self,
        t: &Table,
        insert: &Insert,
    ) -> Result<Option<PreparedUpsert>> {
        let Some(clause) = insert.upsert.first() else {
            return Ok(None);
        };
        let target = self
            .analyze_upsert_targets(t, insert)?
            .into_iter()
            .next()
            .ok_or_else(crate::corrupt)?;
        Ok(Some(PreparedUpsert {
            target,
            clause: clause.clone(),
            rowid_supplied: rowid_supplied(t, insert),
            fields: update_fields(t, insert.alias.as_ref()),
        }))
    }

    pub(crate) fn upsert_candidate(
        &mut self,
        t: &Table,
        row: &mut [mica_types::Value],
        upsert: &PreparedUpsert,
    ) -> Result<bool> {
        if !self.row_constraints(t, row, Some(Conflict::Abort), None, true)? {
            return Ok(false);
        }
        // Target index first, then rowid, then every remaining index, including
        // nonunique expression indexes (134000–134054,134253–134334,134533).
        let indexes = self.state.schema(t.schema).constraint_indexes(&t.name);
        let mut affinity_applied = !t.checks.is_empty();
        if let ConflictTarget::Index(name) = &upsert.target {
            let index = indexes
                .iter()
                .find(|i| catalog::same(&i.name, name))
                .ok_or_else(crate::corrupt)?;
            self.affinity(t, row);
            affinity_applied = true;
            if let Some(victim) = self.upsert_index_conflict(t, index, row, None)? {
                return self.upsert_action(t, row, upsert, victim);
            }
        }
        if upsert.rowid_supplied {
            let id = row_id(row)?;
            if self.read_row(t, id)?.is_some() {
                if matches!(upsert.target, ConflictTarget::Any | ConflictTarget::Rowid) {
                    return self.upsert_action(t, row, upsert, id);
                }
                let column = t
                    .rowid_alias
                    .and_then(|i| t.columns.get(i))
                    .map_or("rowid", |c| c.name.as_str());
                return self.violation(
                    Conflict::Abort,
                    format!("UNIQUE constraint failed: {}.{column}", t.name),
                );
            }
        }
        for index in &indexes {
            if matches!(&upsert.target, ConflictTarget::Index(name) if catalog::same(name, &index.name))
            {
                continue;
            }
            if !affinity_applied {
                // Even a false partial predicate sees affinity first (134271).
                self.affinity(t, row);
                affinity_applied = true;
            }
            if let Some(victim) = self.upsert_index_conflict(t, index, row, None)? {
                if covers_index(&upsert.target, index) {
                    return self.upsert_action(t, row, upsert, victim);
                }
                return self.violation(Conflict::Abort, crate::dml::unique_message(t, index));
            }
        }
        // sqlite3CompleteInsertion, 134575–134582: fallback for no CHECK/index.
        if !affinity_applied {
            self.affinity(t, row);
        }
        Ok(true)
    }

    fn upsert_index_conflict(
        &mut self,
        t: &Table,
        index: &Index,
        row: &[mica_types::Value],
        old: Option<i64>,
    ) -> Result<Option<i64>> {
        use mica_storage::btree::SeekOp;
        // index_key preserves partial-predicate-before-key order and errors.
        let Some(key) = self.index_key(t, index, row)? else {
            return Ok(None);
        };
        if !index.unique || key.iter().any(crate::expr::is_null) {
            return Ok(None);
        }
        let mut cursor = self
            .state
            .database(t.schema)
            .index_cursor(index.root, &index.spec)?;
        let mut valid = self
            .state
            .database(t.schema)
            .seek_index(&mut cursor, &key, SeekOp::Eq)?;
        while valid {
            let mut actual = Vec::new();
            self.state
                .database(t.schema)
                .index_key(&mut cursor, &mut actual)?;
            if index.spec.compare_prefix(&key, &actual) != std::cmp::Ordering::Equal {
                break;
            }
            let id = self.state.database(t.schema).rowid(&mut cursor)?;
            if old != Some(id) {
                return Ok(Some(id));
            }
            valid = self.state.database(t.schema).next(&mut cursor)?;
        }
        Ok(None)
    }

    fn upsert_action(
        &mut self,
        t: &Table,
        candidate: &[mica_types::Value],
        upsert: &PreparedUpsert,
        victim: i64,
    ) -> Result<bool> {
        use mica_types::{Affinity, Value, ops};
        let UpsertAction::DoUpdate {
            assignments,
            where_clause,
        } = &upsert.clause.action
        else {
            return Ok(false);
        };
        let old = self.read_row(t, victim)?.ok_or_else(crate::corrupt)?;
        let mut values = old.clone();
        // OP_RealAffinity restores integer representations only; text remains
        // text until the INSERT's normal affinity point (153675–153679).
        values.extend(candidate.iter().enumerate().map(|(i, value)| {
            if t.columns
                .get(i)
                .is_some_and(|c| c.affinity == Affinity::Real)
                && let Value::Integer(n) = value
            {
                Value::Real(*n as f64)
            } else {
                value.clone()
            }
        }));
        let scopes = [Scope {
            fields: &upsert.fields,
            values: &values,
        }];
        // sqlite3Update: WHERE first, then SET in table-column order, all
        // against the same old-row snapshot (152946–152959).
        if let Some(e) = where_clause
            && ops::truth(&self.predicate_expr(e, &scopes, None)?) != Some(true)
        {
            return Ok(false);
        }
        let mut row = old;
        let mut assigned = BTreeSet::new();
        for (i, _) in t.columns.iter().enumerate() {
            if let Some(a) = assignments.iter().find(|a| {
                a.columns
                    .first()
                    .is_some_and(|n| t.target(&n.value) == Some(i))
            }) {
                *row.get_mut(i).ok_or_else(crate::corrupt)? = self.expr(&a.value, &scopes, None)?;
                assigned.insert(i);
            }
        }
        self.affinity(t, &mut row);
        // DO UPDATE is always ABORT (153681–153682), with UPDATE's column
        // mask and normal index order, never the INSERT's target-first order.
        if !self.row_constraints(t, &mut row, Some(Conflict::Abort), Some(&assigned), false)? {
            return Ok(false);
        }
        for index in self.state.schema(t.schema).constraint_indexes(&t.name) {
            if index_updated(t, &index, &assigned)?
                && self
                    .upsert_index_conflict(t, &index, &row, Some(victim))?
                    .is_some()
            {
                return self.violation(Conflict::Abort, crate::dml::unique_message(t, &index));
            }
        }
        self.rewrite_row_masked(t, victim, &row, Some(&assigned))?;
        self.change_count = self.change_count.saturating_add(1);
        // Updating (even to identical values) counts once; it never changes
        // last_insert_rowid. The caller consumes the INSERT candidate.
        Ok(false)
    }
}

fn row_id(row: &[mica_types::Value]) -> Result<i64> {
    match row.last() {
        Some(mica_types::Value::Integer(id)) => Ok(*id),
        _ => Err(crate::corrupt()),
    }
}

/// sqlite3ExprReferencesUpdatedColumn (133582) uses referenced columns, not
/// the column to which a CHECK was attached. Rowid is immutable in U5a.
pub(crate) fn references_updated(
    expr: &Expr,
    t: &Table,
    assigned: &BTreeSet<usize>,
) -> Result<bool> {
    let fields = table_fields(t, None);
    let scopes = [Scope {
        fields: &fields,
        values: &[],
    }];
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        if let Some((operand, _)) = null_test(e)
            && !can_be_null(operand, t, &scopes)?
        {
            continue;
        }
        if let Some(i) = resolved_column(e, &scopes)?
            && assigned.contains(&i)
        {
            return Ok(true);
        }
        pending.extend(bind::children(e));
    }
    Ok(false)
}

/// indexColumnIsBeingUpdated / indexWhereClauseMightChange (152099,152129).
pub(crate) fn index_updated(t: &Table, index: &Index, assigned: &BTreeSet<usize>) -> Result<bool> {
    for term in &index.terms {
        if references_updated(&term.expr, t, assigned)? {
            return Ok(true);
        }
    }
    index
        .predicate
        .as_ref()
        .map_or(Ok(false), |e| references_updated(e, t, assigned))
}

fn node(kind: ExprKind) -> Expr {
    Expr {
        kind,
        span: Span::default(),
    }
}
fn negate(expr: Expr) -> Expr {
    node(ExprKind::Unary {
        op: UnaryOp::Not,
        expr: Box::new(expr),
    })
}
fn null_test(expr: &Expr) -> Option<(&Expr, bool)> {
    match &unparenthesized(expr).kind {
        ExprKind::IsNull { expr, negated } => Some((expr, *negated)),
        ExprKind::Binary {
            op: BinaryOp::Is | BinaryOp::IsNot,
            left,
            right,
        } if matches!(
            unparenthesized(right).kind,
            ExprKind::Literal(Literal::Null)
        ) =>
        {
            Some((
                left,
                matches!(
                    unparenthesized(expr).kind,
                    ExprKind::Binary {
                        op: BinaryOp::IsNot,
                        ..
                    }
                ),
            ))
        }
        _ => None,
    }
}
/// sqlite3ExprCanBeNull, 111065–111088. No runtime evaluation is permitted.
fn can_be_null(expr: &Expr, t: &Table, scopes: &[Scope<'_>]) -> Result<bool> {
    let mut expr = unparenthesized(expr);
    while let ExprKind::Unary {
        op: UnaryOp::Plus | UnaryOp::Minus,
        expr: inner,
    } = &expr.kind
    {
        expr = unparenthesized(inner);
    }
    if let Some(i) = resolved_column(expr, scopes)? {
        return Ok(canonical_column(t, i) != t.columns.len()
            && t.columns.get(i).is_none_or(|c| c.not_null.is_none()));
    }
    // Unresolved double-quoted identifiers become TK_STRING during lookup
    // (106812–106845), before the nullability reduction runs.
    if matches!(&expr.kind, ExprKind::Identifier(names)
        if names.len() == 1 && names.first().is_some_and(|n| n.quote == QuoteStyle::Double))
    {
        return Ok(false);
    }
    // resolveExprStep walks the operand before reducing its parent NULL test
    // (sqlite3.c:107113–107125). A reduced inner test is an integer literal.
    if let Some((operand, _)) = null_test(expr)
        && !can_be_null(operand, t, scopes)?
    {
        return Ok(false);
    }
    Ok(!matches!(
        expr.kind,
        ExprKind::Literal(Literal::Number(_) | Literal::String(_) | Literal::Blob(_))
    ))
}
/// Before name resolution, function calls have no EP_ConstFunc flag. This is
/// parse.y's single-IN test, not the runtime constant-function classification.
fn parser_constant(expr: &Expr) -> bool {
    let mut pending = vec![expr];
    while let Some(e) = pending.pop() {
        if matches!(
            e.kind,
            ExprKind::Identifier(_)
                | ExprKind::Function(_)
                | ExprKind::Exists(_)
                | ExprKind::Subquery(_)
                | ExprKind::In {
                    set: InSet::Select(_) | InSet::Table(_),
                    ..
                }
        ) {
            return false;
        }
        pending.extend(bind::children(e));
    }
    true
}
