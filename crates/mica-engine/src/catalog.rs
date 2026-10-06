//! Schema decoded from root page one. Catalog values are rebuilt after DDL/rollback.

use crate::error;
use mica_sql::ast::*;
use mica_storage::{
    btree::{Btree, KeyField, KeySpec},
    record,
};
use mica_types::{Affinity, Collation, Result, Value, convert};

/// SQLITE_MAX_COLUMN in the default SQLite 3.45.1 build (sqlite3.c:13733).
pub(crate) const MAX_COLUMNS: usize = 2000;

/// The implicit schema table definition (sqlite3InitOne, sqlite3.c:141004).
pub(crate) const SCHEMA_COLUMNS: [(&str, &str); 5] = [
    ("type", "TEXT"),
    ("name", "TEXT"),
    ("tbl_name", "TEXT"),
    ("rootpage", "INT"),
    ("sql", "TEXT"),
];

pub(crate) fn check_column_count(count: usize, context: &str) -> Result<()> {
    if count > MAX_COLUMNS {
        return Err(error(format!("too many columns in {context}")));
    }
    Ok(())
}

/// Database identity is independent of root page numbers and object names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Schema {
    #[default]
    Main,
    Temp,
}
impl Schema {
    pub(crate) const ALL: [Self; 2] = [Self::Main, Self::Temp];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Temp => "temp",
        }
    }
    pub(crate) fn slot(self) -> usize {
        match self {
            Self::Main => 0,
            Self::Temp => 1,
        }
    }
    pub(crate) fn parse(name: &str) -> Result<Self> {
        if same(name, "main") {
            Ok(Self::Main)
        } else if same(name, "temp") {
            Ok(Self::Temp)
        } else {
            Err(error(format!("unknown database {name}")))
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Column {
    pub name: String,
    pub declared: String,
    pub affinity: Affinity,
    pub collation: Collation,
    pub default: Option<Expr>,
    pub not_null: Option<Conflict>,
    pub primary: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Table {
    pub schema: Schema,
    pub name: String,
    pub root: u32,
    pub columns: Vec<Column>,
    pub rowid_alias: Option<usize>,
    pub rowid_conflict: Conflict,
    pub autoincrement: bool,
    pub checks: Vec<(Expr, String)>,
    pub sql: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Index {
    pub schema: Schema,
    pub name: String,
    pub table: String,
    pub root: u32,
    pub terms: Vec<OrderingTerm>,
    pub spec: KeySpec,
    pub unique: bool,
    pub conflict: Conflict,
    // Position in the autoindex list after each declaration's REPLACE reordering.
    pub constraint_order: usize,
    pub origin: &'static str,
    pub predicate: Option<Expr>,
    pub sql: String,
}

#[derive(Clone, Debug)]
pub(crate) struct View {
    pub schema: Schema,
    pub name: String,
    pub columns: Vec<String>,
    pub select: Select,
    pub sql: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Trigger {
    pub schema: Schema,
    pub table_schema: Schema,
    pub definition: CreateTrigger,
    pub sql: String,
}

impl Trigger {
    fn loaded(schema: Schema, definition: CreateTrigger, sql: &str) -> Self {
        let table_schema = definition
            .table
            .schema
            .as_ref()
            .and_then(|name| Schema::parse(&name.value).ok())
            .unwrap_or(schema);
        Self {
            schema,
            table_schema,
            definition,
            sql: sql.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub rowid: i64,
    pub kind: String,
    pub name: String,
    pub table: String,
    pub root: u32,
    pub sql: Option<String>,
    /// Original schema rows stay intact even when their implementation is unavailable.
    pub unsupported: Option<String>,
}

impl Entry {
    pub(crate) fn autoincrement(&self) -> bool {
        let Some(sql) = &self.sql else { return false };
        let mut lexer = mica_sql::lexer::Lexer::new(sql);
        while let Ok(token) = lexer.next_token() {
            if token.is("AUTOINCREMENT") {
                return true;
            }
            if token.kind == mica_sql::lexer::TokenKind::Eof {
                break;
            }
        }
        false
    }
    pub(crate) fn unsupported_error(&self) -> Option<mica_types::Error> {
        self.unsupported
            .as_ref()
            .map(|reason| error(format!("unsupported {} {}: {reason}", self.kind, self.name)))
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Catalog {
    schema: Schema,
    pub tables: Vec<Table>,
    pub indexes: Vec<Index>,
    pub views: Vec<View>,
    pub triggers: Vec<Trigger>,
    pub trigger_order: Vec<String>,
    trigger_buckets: usize,
    pub entries: Vec<Entry>,
    pub write_block: Option<String>,
}

pub(crate) fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The effective record format after SQLite's header truncation and validation.
pub(crate) fn schema_format(db: &mut (impl Btree + ?Sized)) -> Result<u32> {
    // sqlite3InitOne, sqlite3.c:140994-141001 stores file_format in u8,
    // treats zero as format 1, and rejects formats newer than 4.
    let format = u32::from(db.meta(mica_storage::btree::Meta::SchemaFormat)? as u8).max(1);
    if format > 4 {
        return Err(error("unsupported file format"));
    }
    Ok(format)
}

// sqlite3_exec's schema callback exposes nullable, NUL-terminated text values.
fn schema_text(value: Option<&Value>) -> Option<String> {
    let value = value.filter(|v| !matches!(v, Value::Null))?;
    let bytes = convert::text_bytes(value);
    let bytes = bytes
        .as_bytes()
        .split(|b| *b == 0)
        .next()
        .unwrap_or_default();
    Some(String::from_utf8_lossy(bytes).into_owned())
}
fn schema_error(name: Option<&str>, detail: &str) -> mica_types::Error {
    // corruptSchema, sqlite3.c:140699-140703. Keep the object and prepare error.
    let mut message = format!("malformed database schema ({})", name.unwrap_or("?"));
    if !detail.is_empty() {
        message.push_str(" - ");
        message.push_str(detail);
    }
    mica_types::Error::new(mica_types::ResultCode::Corrupt, message)
}
fn schema_root(value: Option<&Value>) -> Option<u32> {
    let text = schema_text(value)?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // sqlite3GetUInt32, sqlite3.c:35685-35694: exactly 2^32 is accepted and
    // converted to zero; larger values fail. Match the pinned oracle's boundary.
    let root = text.parse::<u64>().ok()?;
    (root <= 4294967296).then_some(root as u32)
}

fn schema_table_definition(
    create: &CreateTable,
    sql: &str,
    root: u32,
    features: &SchemaFeatures,
    schema: Schema,
) -> Result<(Table, Vec<Index>, Option<String>)> {
    let mut definition = create.clone();
    let mut opaque = None;
    let TableBody::Columns {
        columns,
        constraints,
    } = &mut definition.body
    else {
        return Err(error(""));
    };
    // sqlite3LocateCollSeq permits an absent collation during init. Substitute
    // metadata only for structural validation; the object remains non-executable.
    let mut coll = |name: &mut Name| {
        if collation(&name.value).is_err() {
            opaque.get_or_insert_with(|| format!("no such collation sequence: {}", name.value));
            name.value = "BINARY".into();
        }
    };
    for column in columns.iter_mut() {
        for constraint in &mut column.constraints {
            // sqlite3ExprIsConstantOrFunction eCode=5, sqlite3.c:110704–110710,
            // 122306–122308: only pre-existing MAIN defaults replace parameters.
            if schema != Schema::Temp
                && let ColumnConstraintKind::Default(expr) = &mut constraint.kind
            {
                null_default_parameters(expr)?;
            }
            if let ColumnConstraintKind::Collate(name) = &mut constraint.kind {
                coll(name);
            }
        }
    }
    for constraint in constraints {
        if let TableConstraintKind::PrimaryKey { columns, .. }
        | TableConstraintKind::Unique { columns, .. } = &mut constraint.kind
        {
            for term in columns {
                let mut expr = &mut term.expr;
                loop {
                    match &mut expr.kind {
                        ExprKind::Parenthesized(e) => expr = e,
                        ExprKind::Collate { collation, .. } => {
                            coll(collation);
                            break;
                        }
                        _ => break,
                    }
                }
            }
        }
    }
    let (table, mut indexes) =
        table_definition_impl(&definition, sql, root, !features.without_rowid)?;
    if features.without_rowid {
        if table.autoincrement {
            return Err(error("AUTOINCREMENT not allowed on WITHOUT ROWID tables"));
        }
        if !table.columns.iter().any(|c| c.primary != 0) {
            return Err(error(format!(
                "PRIMARY KEY missing on table {}",
                table.name
            )));
        }
        for index in &mut indexes {
            if index.origin == "pk" {
                index.root = root;
            }
        }
    }
    for column in &table.columns {
        if let Some(expr) = &column.default
            && !crate::bind::constant_default(expr)
        {
            return Err(error(format!(
                "default value of column [{}] is not constant",
                column.name
            )));
        }
        if features.strict {
            if column.declared.is_empty() {
                return Err(error(format!(
                    "missing datatype for {}.{}",
                    table.name, column.name
                )));
            }
            if !["INT", "INTEGER", "REAL", "TEXT", "BLOB", "ANY"]
                .iter()
                .any(|t| same(t, &column.declared))
            {
                return Err(error(format!(
                    "unknown datatype for {}.{}: \"{}\"",
                    table.name, column.name, column.declared
                )));
            }
        }
    }
    for (expr, _) in &table.checks {
        schema_expression(expr, &table, "CHECK constraints")?;
    }
    if let TableBody::Columns { columns, .. } = &create.body {
        for column in columns {
            for constraint in &column.constraints {
                if let ColumnConstraintKind::Generated { expr, .. } = &constraint.kind {
                    schema_expression(expr, &table, "generated columns")?;
                }
            }
        }
    }
    Ok((table, indexes, opaque))
}

fn null_default_parameters(expr: &mut Expr) -> Result<()> {
    if matches!(expr.kind, ExprKind::Parameter(_)) {
        expr.kind = ExprKind::Literal(Literal::Null);
    }
    crate::bind::rewrite_children(expr, null_default_parameters)
}

fn schema_expression(expr: &Expr, table: &Table, context: &str) -> Result<()> {
    // sqlite3ResolveExprNames / sqlite3ResolveNotValid (sqlite3.c:107018,
    // 107253,107439): resolve columns and restricted expressions during init;
    // function/collation availability is deferred until program compilation.
    let mut fields = crate::query::table_fields(table, None);
    // lookupName, sqlite3.c:106728-106737: the rowid names resolve in CHECK constraints and
    // partial-index WHERE clauses, not in index expressions or generated columns.
    if context != "CHECK constraints" && context != "partial index WHERE clauses" {
        fields.truncate(table.columns.len());
    }
    let scopes = [crate::query::Scope {
        fields: &fields,
        values: &[],
    }];
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        if crate::bind::constant_false(expr) {
            continue;
        }
        match &expr.kind {
            ExprKind::Function(f) if context != "CHECK constraints" => {
                // init.busy suppresses only unknown functions, not known arity
                // errors. Still visit the arguments of unknown functions.
                // sqlite3.c:107239–107258,107311–107317.
                match mica_types::functions::lookup(&f.name.value, f.args.len()) {
                    Ok(info) if !info.deterministic => {
                        return Err(error(format!(
                            "non-deterministic functions prohibited in {context}"
                        )));
                    }
                    Err(e)
                        if !e.message.starts_with("no such function:")
                            && context != "generated columns" =>
                    {
                        return Err(e);
                    }
                    _ => {}
                }
            }
            ExprKind::Identifier(names)
                if crate::bind::resolve(names, &scopes)?.is_none()
                    && !(names.len() == 1 && names[0].quote == QuoteStyle::Double) =>
            {
                return Err(crate::bind::missing(names));
            }
            ExprKind::Parameter(_) => {
                return Err(error(format!("parameters prohibited in {context}")));
            }
            ExprKind::Subquery(_)
            | ExprKind::Exists(_)
            | ExprKind::In {
                set: InSet::Select(_) | InSet::Table(_),
                ..
            } => return Err(error(format!("subqueries prohibited in {context}"))),
            _ => {}
        }
        pending.extend(crate::bind::children(expr));
    }
    Ok(())
}

pub(crate) fn collation(name: &str) -> Result<Collation> {
    Collation::from_name(name).ok_or_else(|| error(format!("no such collation sequence: {name}")))
}

pub(crate) fn name_expr(name: &str) -> Expr {
    Expr {
        kind: ExprKind::Identifier(vec![Name {
            value: name.into(),
            quote: QuoteStyle::Bare,
            span: Span::default(),
        }]),
        span: Span::default(),
    }
}

pub(crate) fn column_name(expr: &Expr) -> Option<&str> {
    match &expr.kind {
        ExprKind::Identifier(names) => names.last().map(|n| n.value.as_str()),
        ExprKind::Collate { expr, .. } | ExprKind::Parenthesized(expr) => column_name(expr),
        _ => None,
    }
}

pub(crate) fn explicit_collation(expr: &Expr) -> Result<Option<Collation>> {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match &expr.kind {
            ExprKind::Collate { collation: c, .. } => return Ok(Some(collation(&c.value)?)),
            // sqlite3ExprCollSeq, sqlite3.c:108617-108643: EP_Collate
            // propagates through expression operands and function arguments,
            // but not through a SELECT, aggregate ORDER BY, or FILTER.
            ExprKind::Function(f) => pending.extend(f.args.iter().rev()),
            ExprKind::Pattern {
                expr,
                pattern,
                escape,
                ..
            } => {
                pending.extend(escape.as_deref());
                pending.push(expr);
                pending.push(pattern);
            }
            _ => pending.extend(crate::bind::children(expr).into_iter().rev()),
        }
    }
    Ok(None)
}

/// The collation an index term declares: only a COLLATE at the top of the term counts, not one
/// nested in an expression (sqlite3.c:124799-124812); otherwise a plain column's own collation.
pub(crate) fn term_collation(expr: &Expr) -> Result<Option<Collation>> {
    match &expr.kind {
        ExprKind::Collate { collation: c, .. } => Ok(Some(collation(&c.value)?)),
        ExprKind::Parenthesized(e) => term_collation(e),
        _ => Ok(None),
    }
}

impl Table {
    /// Expand a physical table record, including ADD COLUMN defaults and the
    /// hidden rowid. Stored values retain their types except OP_RealAffinity.
    pub(crate) fn record_values(&self, rowid: i64, mut values: Vec<Value>) -> Result<Vec<Value>> {
        values.truncate(self.columns.len());
        while values.len() < self.columns.len() {
            let column = self.columns.get(values.len()).ok_or_else(crate::corrupt)?;
            values.push(omitted_column_value(column)?);
        }
        for (i, (value, column)) in values.iter_mut().zip(&self.columns).enumerate() {
            if self.rowid_alias == Some(i) {
                *value = Value::Integer(rowid);
            } else if column.affinity == Affinity::Real
                && let Value::Integer(n) = value
            {
                // OP_RealAffinity, sqlite3.c:94634: restore stored integers,
                // without converting numeric-looking stored TEXT or BLOB.
                *value = Value::Real(*n as f64);
            }
        }
        values.push(Value::Integer(rowid));
        Ok(values)
    }
    pub(crate) fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| same(&c.name, name))
    }
    pub(crate) fn target(&self, name: &str) -> Option<usize> {
        self.column_index(name)
            .or_else(|| is_rowid(name).then_some(self.columns.len()))
    }
}

/// sqlite3ColumnDefault (sqlite3.c:152063-152080) supplies a missing field
/// using sqlite3ValueFromExpr with the column's affinity, not INSERT evaluation.
fn omitted_column_value(column: &Column) -> Result<Value> {
    column
        .default
        .as_ref()
        .map_or(Ok(Value::Null), |expr| default_value(expr, column.affinity))
}

fn unparenthesized(mut expr: &Expr) -> &Expr {
    while let ExprKind::Parenthesized(inner) = &expr.kind {
        expr = inner;
    }
    expr
}

fn default_value(expr: &Expr, affinity: Affinity) -> Result<Value> {
    let mut expr = unparenthesized(expr);
    while let ExprKind::Unary {
        op: UnaryOp::Plus,
        expr: inner,
    } = &expr.kind
    {
        expr = unparenthesized(inner);
    }
    let mut negative = false;
    if let ExprKind::Unary {
        op: UnaryOp::Minus,
        expr: inner,
    } = &expr.kind
        && matches!(
            unparenthesized(inner).kind,
            ExprKind::Literal(Literal::Number(_))
        )
    {
        negative = true;
        expr = unparenthesized(inner);
    }
    let value = match &expr.kind {
        ExprKind::Literal(Literal::Number(token)) => {
            // sqlite3.c:109273-109289,83938-83966: only nonnegative i32
            // integer tokens have EP_IntValue. Other numbers start as token
            // text, preserving e.g. TEXT DEFAULT 1.00 and large hex literals.
            let small = if let Some(hex) = token
                .strip_prefix("0x")
                .or_else(|| token.strip_prefix("0X"))
            {
                u32::from_str_radix(hex, 16)
                    .ok()
                    .and_then(|n| i32::try_from(n).ok())
            } else {
                token.parse::<i32>().ok()
            };
            let value = small.map_or_else(
                || Value::text(&format!("{}{token}", if negative { "-" } else { "" })),
                |n| {
                    Value::Integer(if negative {
                        -i64::from(n)
                    } else {
                        i64::from(n)
                    })
                },
            );
            return Ok(convert::apply_affinity(
                &value,
                if affinity == Affinity::Blob {
                    Affinity::Numeric
                } else {
                    affinity
                },
            ));
        }
        ExprKind::Literal(Literal::String(text)) => Value::text(text),
        ExprKind::Literal(Literal::Blob(bytes)) => Value::blob(bytes),
        ExprKind::BooleanName { value, .. } => Value::Integer(i64::from(*value)),
        ExprKind::Cast { expr, type_name } => {
            let cast = Affinity::from_declared_type(type_name.as_ref().map(|t| t.name.as_str()));
            convert::cast(&default_value(expr, cast)?, cast)
        }
        ExprKind::Unary {
            op: UnaryOp::Minus,
            expr,
        } => {
            // sqlite3.c:83978-83997: nested negation uses MemNumerify.
            match convert::cast(&default_value(expr, affinity)?, Affinity::Numeric) {
                Value::Integer(n) => n
                    .checked_neg()
                    .map_or(Value::Real(-(n as f64)), Value::Integer),
                Value::Real(n) => Value::real(-n),
                _ => Value::Null,
            }
        }
        // ValueFromExpr cannot supply a default for a nonliteral expression.
        _ => Value::Null,
    };
    Ok(convert::apply_affinity(&value, affinity))
}
pub(crate) fn is_rowid(name: &str) -> bool {
    ["rowid", "oid", "_rowid_"].iter().any(|n| same(n, name))
}

impl Catalog {
    pub(crate) fn rebind_temp_triggers(&mut self, old: &Self) -> Result<()> {
        for trigger in &mut self.triggers {
            let name = &trigger.definition.table;
            let rowid = self
                .entries
                .iter()
                .find(|e| e.kind == "trigger" && same(&e.name, &trigger.definition.name.name.value))
                .map(|e| e.rowid)
                .ok_or_else(crate::corrupt)?;
            trigger.table_schema = if let Some(previous) = old.triggers.iter().find(|t| {
                same(
                    &t.definition.name.name.value,
                    &trigger.definition.name.name.value,
                ) && t.sql == trigger.sql
                    && old.entries.iter().any(|e| {
                        e.kind == "trigger"
                            && same(&e.name, &t.definition.name.name.value)
                            && e.rowid == rowid
                    })
            }) {
                previous.table_schema
            } else if let Some(schema) = &name.schema {
                Schema::parse(&schema.value)?
            } else {
                // sqlite3InitCallback / sqlite3BeginTrigger, sqlite3.c:150673-150686:
                // schema SQL is re-parsed in rowid order. A later TEMP object
                // cannot shadow the trigger's original main-schema target.
                if self.entries.iter().any(|e| {
                    e.rowid < rowid
                        && matches!(e.kind.as_str(), "table" | "view")
                        && same(&e.name, &name.name.value)
                }) {
                    Schema::Temp
                } else {
                    Schema::Main
                }
            };
        }
        self.refresh_trigger_order(old);
        Ok(())
    }
    pub(crate) fn refresh_trigger_order(&mut self, old: &Self) {
        // sqlite3.c:36558-36645,36769-36778: retain the TEMP trigHash list
        // through insert/delete. sqlite3TriggerList reverses this list for main.
        self.trigger_order = old
            .trigger_order
            .iter()
            .filter(|n| {
                self.triggers
                    .iter()
                    .any(|t| same(&t.definition.name.name.value, n))
            })
            .cloned()
            .collect();
        self.trigger_buckets = if self.trigger_order.is_empty() {
            0
        } else {
            old.trigger_buckets
        };
        for trigger in &self.triggers {
            let name = &trigger.definition.name.name.value;
            if self.trigger_order.iter().any(|n| same(n, name)) {
                continue;
            }
            let count = self.trigger_order.len().saturating_add(1);
            if count >= 10 && count > self.trigger_buckets.saturating_mul(2) {
                // O2's default SQLITE_MALLOC_SOFT_LIMIT=1024 and 16-byte buckets.
                let buckets = count.saturating_mul(2).min(64);
                if buckets != self.trigger_buckets {
                    self.trigger_buckets = buckets;
                    for entry in std::mem::take(&mut self.trigger_order) {
                        hash_insert(&mut self.trigger_order, entry, buckets);
                    }
                }
            }
            hash_insert(&mut self.trigger_order, name.clone(), self.trigger_buckets);
        }
    }
    pub(crate) fn table(&self, name: &str) -> Option<&Table> {
        self.tables.iter().find(|t| same(&t.name, name))
    }
    pub(crate) fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.kind != "trigger" && same(&e.name, name))
    }
    pub(crate) fn object(&self, name: &str, kind: ObjectKind) -> Option<&Entry> {
        self.entries.iter().find(|e| {
            same(&e.name, name)
                && match kind {
                    ObjectKind::Table | ObjectKind::View => e.kind == "table" || e.kind == "view",
                    ObjectKind::Index => e.kind == "index",
                    ObjectKind::Trigger => e.kind == "trigger",
                }
        })
    }
    pub(crate) fn indexes(&self, table: &str) -> Vec<Index> {
        self.indexes
            .iter()
            .filter(|i| same(&i.table, table))
            .cloned()
            .collect()
    }
    pub(crate) fn constraint_indexes(&self, table: &str) -> Vec<Index> {
        // sqlite3CreateIndex, sqlite3.c:125032-125061: new named indexes
        // precede the autoindex list, whose declaration-time order is retained.
        let mut indexes = self.indexes(table);
        indexes.reverse();
        indexes.sort_by_key(|i| (i.origin != "c", i.constraint_order));
        indexes
    }
    pub(crate) fn check_read(&self, name: &str) -> Result<()> {
        if let Some(err) = self.entry(name).and_then(Entry::unsupported_error) {
            return Err(err);
        }
        Ok(())
    }
    pub(crate) fn check_write(&self, name: &str) -> Result<()> {
        self.check_read(name)?;
        self.check_storage_write(name)?;
        self.check_shadow_write(name)?;
        if let Some(e) = self.entries.iter().find(|e| {
            matches!(e.kind.as_str(), "index" | "trigger")
                && same(&e.table, name)
                && e.unsupported.is_some()
                && (e.kind != "trigger"
                    || self
                        .triggers
                        .iter()
                        .find(|t| same(&t.definition.name.name.value, &e.name))
                        .is_none_or(|t| t.table_schema == self.schema))
        }) {
            return Err(error(format!(
                "table {name} is read-only: unsupported {} {}: {}",
                e.kind,
                e.name,
                e.unsupported.as_deref().unwrap_or_default()
            )));
        }
        Ok(())
    }
    pub(crate) fn check_storage_write(&self, name: &str) -> Result<()> {
        if let Some(reason) = &self.write_block {
            return Err(error(format!("object {name} is read-only: {reason}")));
        }
        Ok(())
    }
    pub(crate) fn check_shadow_write(&self, name: &str) -> Result<()> {
        // sqlite3.c:123070-123082 checks this prefix before xShadowName.
        // [Assumption] Without a module's xShadowName, reserve every matching
        // suffix conservatively; unrelated tables sharing the prefix are read-only.
        if let Some(owner) = self.entries.iter().find(|e| {
            e.kind == "table"
                && e.root == 0
                && name
                    .to_ascii_lowercase()
                    .starts_with(&format!("{}_", e.name.to_ascii_lowercase()))
        }) {
            return Err(error(format!(
                "table {name} is read-only: virtual table {} owns its shadow storage",
                owner.name
            )));
        }
        Ok(())
    }
    pub(crate) fn load(
        db: &mut (impl Btree + ?Sized),
        schema: Schema,
        page_count: u32,
    ) -> Result<Self> {
        let mut catalog = Self {
            schema,
            ..Self::default()
        };
        let format = schema_format(db)?;
        // sqlite3InitOne, sqlite3.c:140955-140957: only the low two bits
        // select the encoding, and zero defaults to UTF-8.
        let encoding = db.meta(mica_storage::btree::Meta::TextEncoding)? & 3;
        if matches!(encoding, 2 | 3) {
            catalog.write_block =
                Some("UTF-16 database encoding is not supported for execution".into());
        }
        let mut implicit = Vec::<Index>::new();
        let mut dependencies = Vec::new();
        // sqlite3InitCallback, sqlite3.c:140763-140838: classify by CREATE SQL,
        // or resolve an automatic index by name. Never dispatch on the raw type.
        for (rowid, values) in read_records(db, 1)? {
            let name = schema_text(values.get(1));
            let fail = |detail: &str| schema_error(name.as_deref(), detail);
            if matches!(values.get(3), None | Some(Value::Null)) {
                return Err(fail(""));
            }
            let sql = schema_text(values.get(4));
            let automatic = sql.as_deref().is_none_or(str::is_empty);
            if name.is_none()
                || (!automatic
                    && !sql.as_deref().is_some_and(|s| {
                        s.as_bytes()
                            .get(..2)
                            .is_some_and(|s| s.eq_ignore_ascii_case(b"cr"))
                    }))
            {
                return Err(fail(""));
            }
            let mut entry = Entry {
                rowid,
                kind: schema_text(values.first()).unwrap_or_default(),
                name: name.clone().unwrap_or_default(),
                table: schema_text(values.get(2)).unwrap_or_default(),
                root: 0,
                sql: sql.clone(),
                unsupported: None,
            };
            if automatic {
                let Some(index) = implicit.iter_mut().find(|i| same(&i.name, &entry.name)) else {
                    return Err(fail("orphan index"));
                };
                let root = schema_root(values.get(3))
                    .filter(|r| *r >= 2 && *r <= page_count)
                    .ok_or_else(|| fail("invalid rootpage"))?;
                if catalog.indexes.iter().any(|i| {
                    i.root == root && same(&i.table, &index.table) && !same(&i.name, &index.name)
                }) {
                    return Err(fail("invalid rootpage"));
                }
                index.root = root;
                entry.root = root;
                entry.kind = "index".into();
                entry.table = index.table.clone();
                entry.unsupported = catalog
                    .entry(&entry.table)
                    .and_then(|e| e.unsupported.clone());
                catalog.indexes.retain(|i| !same(&i.name, &index.name));
                catalog.indexes.push(index.clone());
                catalog.entries.push(entry);
                continue;
            }
            entry.root = schema_root(values.get(3))
                .filter(|r| *r <= page_count || page_count == 0)
                .ok_or_else(|| fail("invalid rootpage"))?;
            let sql = sql.as_deref().unwrap_or_default();
            let (stmt, features) = Stmt::parse_schema(sql)
                .map_err(|err| fail(&err.message))?
                .ok_or_else(|| fail(""))?;
            let (kind, object, table) = match &stmt.kind {
                StmtKind::CreateTable(c) => ("table", &c.name.name.value, &c.name.name.value),
                StmtKind::CreateView(c) => ("view", &c.name.name.value, &c.name.name.value),
                StmtKind::CreateIndex(c) => ("index", &c.name.name.value, &c.table.value),
                StmtKind::CreateTrigger(c) => ("trigger", &c.name.name.value, &c.table.name.value),
                _ => return Err(fail("")),
            };
            // sqlite3CheckObjectName (121609-121645) compares all three columns.
            // sqlite3StartTable (121794-121798) renames root 1 to sqlite_master.
            if !same(&entry.kind, kind)
                || !same(&entry.name, object)
                || !same(&entry.table, table)
                || (entry.root == 1 && matches!(kind, "table" | "view"))
            {
                return Err(fail(""));
            }
            entry.kind = kind.into();
            entry.table = table.clone();
            if catalog
                .entries
                .iter()
                .any(|e| same(&e.name, &entry.name) && (e.kind == "trigger") == (kind == "trigger"))
            {
                return Err(fail(&format!("{kind} {} already exists", entry.name)));
            }
            let capability = supported_definition(&stmt);
            entry.unsupported = features
                .unsupported
                .clone()
                .or_else(|| capability.as_ref().err().map(|e| e.message.clone()));
            if let Ok(names) = capability {
                dependencies.push((entry.rowid, names));
            }
            match &stmt.kind {
                StmtKind::CreateTable(c) if !features.virtual_table => {
                    if matches!(c.body, TableBody::AsSelect(_)) {
                        return Err(fail(""));
                    }
                    let (mut table, mut indexes, missing_collation) =
                        schema_table_definition(c, sql, entry.root, &features, schema)
                            .map_err(|err| fail(&err.message))?;
                    table.schema = schema;
                    entry.unsupported = entry.unsupported.or(missing_collation);
                    for index in &mut indexes {
                        index.schema = schema;
                    }
                    if matches!(encoding, 2 | 3) {
                        entry.unsupported = catalog.write_block.clone();
                    }
                    implicit.extend(indexes);
                    catalog.tables.push(table);
                }
                StmtKind::CreateTable(_) => {}
                StmtKind::CreateView(v) => catalog.views.push(View {
                    schema,
                    name: v.name.name.value.clone(),
                    columns: v.columns.iter().map(|n| n.value.clone()).collect(),
                    select: *v.select.clone(),
                    sql: sql.into(),
                }),
                StmtKind::CreateTrigger(c) => {
                    if schema != Schema::Temp
                        && !catalog.entries.iter().any(|e| {
                            matches!(e.kind.as_str(), "table" | "view")
                                && same(&e.name, &c.table.name.value)
                        })
                    {
                        return Err(fail(&format!(
                            "no such table: {}.{}",
                            schema.name(),
                            c.table.name.value
                        )));
                    }
                    if let Some(owner) = catalog.entry(&c.table.name.value) {
                        // sqlite3BeginTrigger, sqlite3.c:150739-150754.
                        if owner.kind == "view" && c.time != TriggerTime::InsteadOf {
                            let time = if c.time == TriggerTime::Before {
                                "BEFORE"
                            } else {
                                "AFTER"
                            };
                            return Err(fail(&format!(
                                "cannot create {time} trigger on view: {}",
                                c.table.name.value
                            )));
                        }
                        if owner.kind == "table" && c.time == TriggerTime::InsteadOf {
                            return Err(fail(&format!(
                                "cannot create INSTEAD OF trigger on table: {}",
                                c.table.name.value
                            )));
                        }
                    }
                    catalog
                        .triggers
                        .push(Trigger::loaded(schema, c.clone(), sql));
                }
                StmtKind::CreateIndex(c) => {
                    let table = catalog.table(&c.table.value).ok_or_else(|| {
                        fail(&format!(
                            "no such table: {}.{}",
                            schema.name(),
                            c.table.value
                        ))
                    })?;
                    for term in &c.columns {
                        schema_expression(&term.expr, table, "index expressions")
                            .map_err(|err| fail(&err.message))?;
                    }
                    if let Some(expr) = &c.where_clause {
                        schema_expression(expr, table, "partial index WHERE clauses")
                            .map_err(|err| fail(&err.message))?;
                    }
                    if catalog
                        .indexes
                        .iter()
                        .any(|i| i.root == entry.root && same(&i.table, &table.name))
                    {
                        return Err(fail("invalid rootpage"));
                    }
                    entry.unsupported = entry.unsupported.or_else(|| {
                        catalog
                            .entry(&table.name)
                            .and_then(|e| e.unsupported.clone())
                    });
                    match index_definition(c, table, sql, entry.root) {
                        Ok(index) => catalog.indexes.push(index),
                        Err(err) if err.message.starts_with("no such collation sequence:") => {
                            entry.unsupported = Some(err.message);
                        }
                        Err(err) => return Err(fail(&err.message)),
                    }
                }
                _ => return Err(fail("")),
            }
            catalog.entries.push(entry);
        }
        // SQLite retains constraints whose automatic-index rows are missing;
        // their root stays zero, and accessing that b-tree diagnoses corruption.
        for index in implicit {
            if !catalog.indexes.iter().any(|i| same(&i.name, &index.name)) {
                catalog.indexes.push(index);
            }
        }
        for index in &mut catalog.indexes {
            // fileformat2 §1.3.10: DESC fields are effective only in format 4.
            if format < 4 {
                for f in &mut index.spec.fields {
                    f.descending = false;
                }
            }
        }
        // Propagate failures through stored programs, including triggers that
        // write a table whose indexes or other triggers cannot be maintained.
        loop {
            let mut changed = false;
            for (id, names) in &dependencies {
                let Some(e) = catalog.entries.iter().find(|e| e.rowid == *id) else {
                    continue;
                };
                if e.unsupported.is_some() || !matches!(e.kind.as_str(), "view" | "trigger") {
                    continue;
                }
                let failure = names.iter().find_map(|name| {
                    if e.kind == "trigger" {
                        catalog.check_write(name).err()
                    } else {
                        catalog.check_read(name).err()
                    }
                });
                if let Some(failure) = failure {
                    if let Some(e) = catalog.entries.iter_mut().find(|e| e.rowid == *id) {
                        e.unsupported = Some(failure.message);
                    }
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        catalog.views.retain(|v| {
            !catalog
                .entries
                .iter()
                .any(|e| e.kind == "view" && same(&e.name, &v.name) && e.unsupported.is_some())
        });
        Ok(catalog)
    }
}

pub(crate) fn read_records(
    db: &mut (impl Btree + ?Sized),
    root: u32,
) -> Result<Vec<(i64, Vec<Value>)>> {
    let mut cursor = RecordCursor::open(db, root)?;
    let mut rows = Vec::new();
    while let Some(row) = cursor.next(db)? {
        rows.push(row);
    }
    Ok(rows)
}

/// A record scan owns its cursor and payload buffer, never a database borrow.
/// Advance only on the next pull: LIMIT must not read past its last output row.
pub(crate) struct RecordCursor<C> {
    cursor: C,
    encoding: u32,
    bytes: Vec<u8>,
    started: bool,
    done: bool,
}
impl<C> RecordCursor<C> {
    pub(crate) fn open(db: &mut (impl Btree<Cursor = C> + ?Sized), root: u32) -> Result<Self> {
        let encoding = db.meta(mica_storage::btree::Meta::TextEncoding)? & 3;
        Ok(Self {
            cursor: db.table_cursor(root)?,
            encoding,
            bytes: Vec::new(),
            started: false,
            done: false,
        })
    }

    pub(crate) fn next(
        &mut self,
        db: &mut (impl Btree<Cursor = C> + ?Sized),
    ) -> Result<Option<(i64, Vec<Value>)>> {
        if self.done {
            return Ok(None);
        }
        let valid = if self.started {
            db.next(&mut self.cursor)?
        } else {
            self.started = true;
            db.first(&mut self.cursor)?
        };
        if !valid {
            self.done = true;
            return Ok(None);
        }
        let rowid = db.rowid(&mut self.cursor)?;
        db.payload(&mut self.cursor, &mut self.bytes)?;
        let mut values = decode_record(&self.bytes)?;
        if matches!(self.encoding, 2 | 3) {
            // fileformat2 §1.3.13 / sqlite3.c:140927-140966: sqlite_schema uses the
            // database encoding too. Decode metadata even if execution is opaque.
            for value in &mut values {
                if let Value::Text(bytes) = value {
                    let units = bytes.as_bytes().chunks_exact(2).map(|b| {
                        if self.encoding == 2 {
                            u16::from_le_bytes([b[0], b[1]])
                        } else {
                            u16::from_be_bytes([b[0], b[1]])
                        }
                    });
                    let text: String = char::decode_utf16(units)
                        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                        .collect();
                    *value = Value::text(&text);
                }
            }
        }
        Ok(Some((rowid, values)))
    }
}

pub(crate) fn decode_record(bytes: &[u8]) -> Result<Vec<Value>> {
    // OP_Column (sqlite3.c:95518-95530,95650-95666): an empty payload/header has no stored columns;
    // columns are supplied by their DEFAULT or NULL, including short file reads.
    if bytes.is_empty() || bytes.first() == Some(&0) {
        return Ok(Vec::new());
    }
    record::decode(bytes).map_err(crate::pager::database_error)
}

/// Check executable features without binding names (SQLite defers view/trigger binding).
/// A parsed function or UPDATE FROM is not necessarily executable by Mica.
fn supported_definition(stmt: &Stmt) -> Result<Vec<String>> {
    enum Node<'a> {
        Stmt(&'a Stmt),
        Select(&'a Select),
        From(&'a FromItem),
        Expr(&'a Expr),
    }
    let mut pending = vec![Node::Stmt(stmt)];
    let mut dependencies = Vec::new();
    while let Some(node) = pending.pop() {
        match node {
            Node::Stmt(stmt) => match &stmt.kind {
                StmtKind::CreateTable(c) => {
                    if let TableBody::Columns {
                        columns,
                        constraints,
                    } = &c.body
                    {
                        for c in columns {
                            for constraint in &c.constraints {
                                match &constraint.kind {
                                    ColumnConstraintKind::Default(e)
                                    | ColumnConstraintKind::Check(e) => pending.push(Node::Expr(e)),
                                    _ => {}
                                }
                            }
                        }
                        for c in constraints {
                            if let TableConstraintKind::Check { expr, .. } = &c.kind {
                                pending.push(Node::Expr(expr));
                            }
                        }
                    }
                }
                StmtKind::CreateIndex(c) => {
                    pending.extend(c.columns.iter().map(|t| Node::Expr(&t.expr)));
                    pending.extend(c.where_clause.iter().map(Node::Expr));
                }
                StmtKind::CreateView(c) => pending.push(Node::Select(&c.select)),
                StmtKind::CreateTrigger(c) => {
                    pending.extend(c.body.iter().map(Node::Stmt));
                    pending.extend(c.when.iter().map(Node::Expr));
                }
                StmtKind::Select(q) => pending.push(Node::Select(q)),
                StmtKind::Insert(i) => {
                    dependencies.push(i.table.name.value.clone());
                    if let InsertSource::Select(q) = &i.source {
                        pending.push(Node::Select(q));
                    }
                }
                StmtKind::Update(u) => {
                    dependencies.push(u.table.name.value.clone());
                    if !u.from.is_empty() {
                        return Err(error("UPDATE FROM is not supported"));
                    }
                    for a in &u.assignments {
                        if a.columns.len() != 1 {
                            return Err(error("row-value assignments are not supported"));
                        }
                        pending.push(Node::Expr(&a.value));
                    }
                    pending.extend(u.where_clause.iter().map(Node::Expr));
                }
                StmtKind::Delete(d) => {
                    dependencies.push(d.table.name.value.clone());
                    pending.extend(d.where_clause.iter().map(Node::Expr));
                }
                _ => {}
            },
            Node::Select(q) => {
                for core in std::iter::once(&q.first).chain(q.compounds.iter().map(|(_, c)| c)) {
                    match core {
                        SelectCore::Values(rows) => {
                            pending.extend(rows.iter().flatten().map(Node::Expr))
                        }
                        SelectCore::Select(q) => {
                            pending.extend(q.from.iter().map(Node::From));
                            pending.extend(q.columns.iter().filter_map(|c| match c {
                                ResultColumn::Expr { expr, .. } => Some(Node::Expr(expr)),
                                _ => None,
                            }));
                            pending.extend(
                                q.where_clause
                                    .iter()
                                    .chain(q.having.iter())
                                    .chain(q.group_by.iter())
                                    .map(Node::Expr),
                            );
                        }
                    }
                }
                pending.extend(q.order_by.iter().map(|t| Node::Expr(&t.expr)));
                if let Some(limit) = &q.limit {
                    pending.push(Node::Expr(&limit.count));
                    pending.extend(limit.offset.iter().map(Node::Expr));
                }
            }
            Node::From(item) => {
                match &item.source {
                    TableSource::Subquery(q) => pending.push(Node::Select(q)),
                    TableSource::Group(items) => pending.extend(items.iter().map(Node::From)),
                    TableSource::Table(n) => dependencies.push(n.name.value.clone()),
                }
                if let Some(JoinConstraint::On(e)) = &item.constraint {
                    pending.push(Node::Expr(e));
                }
            }
            Node::Expr(e) => {
                match &e.kind {
                    ExprKind::Function(f) => {
                        mica_types::functions::lookup(&f.name.value, f.args.len())?;
                    }
                    ExprKind::Row(_) => {
                        return Err(error("row-value expressions are not supported"));
                    }
                    ExprKind::Pattern {
                        op: PatternOp::Regexp | PatternOp::Match,
                        ..
                    } => {
                        return Err(error("MATCH and REGEXP are not supported"));
                    }
                    ExprKind::Binary {
                        op: BinaryOp::JsonExtract | BinaryOp::JsonExtractText,
                        ..
                    } => return Err(error("JSON extraction is not supported")),
                    ExprKind::Collate { collation: c, .. } => {
                        collation(&c.value)?;
                    }
                    ExprKind::Subquery(q)
                    | ExprKind::Exists(q)
                    | ExprKind::In {
                        set: InSet::Select(q),
                        ..
                    } => pending.push(Node::Select(q)),
                    ExprKind::In {
                        set: InSet::Table(n),
                        ..
                    } => dependencies.push(n.name.value.clone()),
                    _ => {}
                }
                pending.extend(crate::bind::children(e).into_iter().map(Node::Expr));
            }
        }
    }
    Ok(dependencies)
}

pub(crate) fn table_definition(
    create: &CreateTable,
    sql: &str,
    root: u32,
) -> Result<(Table, Vec<Index>)> {
    table_definition_impl(create, sql, root, true)
}

fn table_definition_impl(
    create: &CreateTable,
    sql: &str,
    root: u32,
    rowid_table: bool,
) -> Result<(Table, Vec<Index>)> {
    let TableBody::Columns {
        columns,
        constraints,
    } = &create.body
    else {
        return Err(error("CREATE TABLE AS SELECT requires resolved columns"));
    };
    let mut table = Table {
        schema: Schema::Main,
        name: create.name.name.value.clone(),
        root,
        columns: Vec::new(),
        rowid_alias: None,
        rowid_conflict: Conflict::Abort,
        autoincrement: false,
        checks: Vec::new(),
        sql: sql.into(),
    };
    let mut keys: Vec<(Vec<OrderingTerm>, Option<Conflict>, bool, bool)> = Vec::new();
    let mut primary_seen = false;
    for def in columns {
        // sqlite3AddColumn, sqlite3.c:122071-122074: stop before extending
        // the definition, including when re-parsing a stored schema.
        if table.columns.len() == MAX_COLUMNS {
            return Err(error(format!("too many columns on {}", table.name)));
        }
        if table.column_index(&def.name.value).is_some() {
            return Err(error(format!("duplicate column name: {}", def.name.value)));
        }
        let declared = def.type_name.as_ref().map_or("", |t| t.name.as_str());
        let mut column = Column {
            name: def.name.value.clone(),
            declared: declared.into(),
            affinity: Affinity::from_declared_type(def.type_name.as_ref().map(|t| t.name.as_str())),
            collation: Collation::Binary,
            default: None,
            not_null: None,
            primary: 0,
        };
        for constraint in &def.constraints {
            match &constraint.kind {
                ColumnConstraintKind::Default(expr) => column.default = Some(expr.clone()),
                ColumnConstraintKind::Collate(c) => column.collation = collation(&c.value)?,
                ColumnConstraintKind::NotNull(c) => {
                    column.not_null = Some(c.unwrap_or(Conflict::Abort))
                }
                ColumnConstraintKind::Check(expr) => table.checks.push((
                    expr.clone(),
                    check_name(constraint.name.as_ref(), expr, sql),
                )),
                ColumnConstraintKind::PrimaryKey {
                    order,
                    conflict,
                    autoincrement,
                } => {
                    if primary_seen {
                        return Err(error(format!(
                            "table \"{}\" has more than one primary key",
                            table.name
                        )));
                    }
                    primary_seen = true;
                    table.autoincrement = *autoincrement;
                    keys.push((
                        vec![OrderingTerm {
                            expr: name_expr(&column.name),
                            order: *order,
                            nulls: None,
                        }],
                        *conflict,
                        true,
                        *order == Some(SortOrder::Desc),
                    ));
                }
                ColumnConstraintKind::Unique(conflict) => keys.push((
                    vec![OrderingTerm {
                        expr: name_expr(&column.name),
                        order: None,
                        nulls: None,
                    }],
                    *conflict,
                    false,
                    false,
                )),
                ColumnConstraintKind::References(reference) if reference.columns.len() > 1 => {
                    // sqlite3CreateForeignKey, sqlite3.c:124184-124191. %T
                    // preserves the referenced table token's original quotes.
                    return Err(error(format!(
                        "foreign key on {} should reference only one column of table {}",
                        column.name,
                        reference
                            .table
                            .span
                            .text(sql)
                            .unwrap_or(&reference.table.value)
                    )));
                }
                _ => {}
            }
        }
        table.columns.push(column);
    }
    for constraint in constraints {
        match &constraint.kind {
            TableConstraintKind::PrimaryKey {
                columns,
                conflict,
                autoincrement,
            } => {
                if primary_seen {
                    return Err(error(format!(
                        "table \"{}\" has more than one primary key",
                        table.name
                    )));
                }
                primary_seen = true;
                table.autoincrement = *autoincrement;
                keys.push((columns.clone(), *conflict, true, false));
            }
            TableConstraintKind::Unique { columns, conflict } => {
                keys.push((columns.clone(), *conflict, false, false))
            }
            TableConstraintKind::Check { expr, .. } => table.checks.push((
                expr.clone(),
                check_name(constraint.name.as_ref(), expr, sql),
            )),
            TableConstraintKind::ForeignKey { columns, reference } => {
                // sqlite3CreateForeignKey, sqlite3.c:124193-124239. Parent
                // existence/key compatibility is deferred until enforcement.
                if !reference.columns.is_empty() && reference.columns.len() != columns.len() {
                    return Err(error(
                        "number of columns in foreign key does not match the number of columns in the referenced table",
                    ));
                }
                for name in columns {
                    if table.column_index(&name.value).is_none() {
                        return Err(error(format!(
                            "unknown column \"{}\" in foreign key definition",
                            name.value
                        )));
                    }
                }
            }
            _ => {}
        }
    }
    let mut indexes: Vec<Index> = Vec::new();
    let mut declared_conflicts: Vec<Option<Conflict>> = Vec::new();
    let mut constraint_order: Vec<usize> = Vec::new();
    for (terms, conflict, primary, desc_column) in keys {
        // sqlite3CreateIndex / sqlite3ExprListCheckLength, sqlite3.c:124693.
        check_column_count(terms.len(), "index")?;
        let mut positions = Vec::new();
        for term in &terms {
            let name = column_name(&term.expr).ok_or_else(|| {
                error("expressions prohibited in PRIMARY KEY and UNIQUE constraints")
            })?;
            positions.push(
                table
                    .column_index(name)
                    .ok_or_else(|| error(format!("no such column: {name}")))?,
            );
        }
        if primary {
            for (n, i) in positions.iter().enumerate() {
                table.columns[*i].primary = n + 1;
            }
            // sqlite3.c:122455: exact INTEGER and non-DESC column PK aliases rowid.
            if rowid_table
                && positions.len() == 1
                && same(&table.columns[positions[0]].declared, "INTEGER")
                && !desc_column
            {
                table.rowid_alias = positions.first().copied();
                table.rowid_conflict = conflict.unwrap_or(Conflict::Abort);
                continue;
            }
        }
        let spec = index_spec(&table, &terms)?;
        if let Some(existing_position) = indexes.iter().position(|i| {
            i.terms.len() == terms.len()
                && i.terms.iter().zip(&terms).all(|(a, b)| {
                    column_name(&a.expr)
                        .zip(column_name(&b.expr))
                        .is_some_and(|(a, b)| same(a, b))
                })
                && i.spec
                    .fields
                    .iter()
                    .zip(&spec.fields)
                    .all(|(a, b)| a.collation == b.collation)
        }) {
            let existing = &mut indexes[existing_position];
            if declared_conflicts[existing_position].is_some()
                && conflict.is_some()
                && declared_conflicts[existing_position] != conflict
            {
                return Err(error("conflicting ON CONFLICT clauses specified"));
            }
            if declared_conflicts[existing_position].is_none() && conflict.is_some() {
                declared_conflicts[existing_position] = conflict;
                existing.conflict = conflict.unwrap_or(Conflict::Abort);
            }
            if primary {
                existing.origin = "pk";
            }
            // An existing default policy can become REPLACE. Reorder at this
            // declaration, not later using the statement's OR policy.
            constraint_order.sort_by_key(|i| indexes[*i].conflict == Conflict::Replace);
            continue;
        }
        indexes.push(Index {
            schema: table.schema,
            name: format!("sqlite_autoindex_{}_{}", table.name, indexes.len() + 1),
            table: table.name.clone(),
            root: 0,
            terms,
            spec,
            unique: true,
            conflict: conflict.unwrap_or(Conflict::Abort),
            constraint_order: 0,
            origin: if primary { "pk" } else { "u" },
            predicate: None,
            sql: sql.into(),
        });
        declared_conflicts.push(conflict);
        constraint_order.insert(0, indexes.len() - 1);
        constraint_order.sort_by_key(|i| indexes[*i].conflict == Conflict::Replace);
    }
    for (order, position) in constraint_order.into_iter().enumerate() {
        if let Some(index) = indexes.get_mut(position) {
            index.constraint_order = order;
        }
    }
    // sqlite3.c:122439-122457, sqlite3AddPrimaryKey: only an INTEGER
    // rowid alias may request AUTOINCREMENT (column PRIMARY KEY DESC cannot).
    if table.autoincrement && table.rowid_alias.is_none() {
        return Err(error(
            "AUTOINCREMENT is only allowed on an INTEGER PRIMARY KEY",
        ));
    }
    Ok((table, indexes))
}

fn check_name(name: Option<&Name>, expr: &Expr, sql: &str) -> String {
    name.map_or_else(
        || expr.span.text(sql).unwrap_or("").trim().into(),
        |n| n.value.clone(),
    )
}

pub(crate) fn index_spec(table: &Table, terms: &[OrderingTerm]) -> Result<KeySpec> {
    let mut fields = Vec::new();
    for t in terms {
        let inherited = column_name(&t.expr)
            .and_then(|n| table.column_index(n))
            .map(|i| table.columns[i].collation);
        fields.push(KeyField {
            collation: term_collation(&t.expr)?
                .or(inherited)
                .unwrap_or(Collation::Binary),
            descending: t.order == Some(SortOrder::Desc),
        });
    }
    Ok(KeySpec { fields })
}

pub(crate) fn index_definition(
    c: &CreateIndex,
    table: &Table,
    sql: &str,
    root: u32,
) -> Result<Index> {
    check_column_count(c.columns.len(), "index")?;
    Ok(Index {
        schema: table.schema,
        name: c.name.name.value.clone(),
        table: table.name.clone(),
        root,
        terms: c.columns.clone(),
        spec: index_spec(table, &c.columns)?,
        unique: c.unique,
        conflict: Conflict::Abort,
        constraint_order: 0,
        origin: "c",
        predicate: c.where_clause.clone(),
        sql: sql.into(),
    })
}

pub(crate) fn hash_insert(order: &mut Vec<String>, name: String, buckets: usize) {
    let hash = |name: &str| {
        name.bytes().fold(0u32, |h, c| {
            h.wrapping_add(u32::from(c.to_ascii_lowercase()))
                .wrapping_mul(0x9e3779b1)
        })
    };
    let position = if buckets == 0 {
        0
    } else {
        let bucket = hash(&name) as usize % buckets;
        order
            .iter()
            .position(|n| hash(n) as usize % buckets == bucket)
            .unwrap_or(0)
    };
    order.insert(position, name);
}

#[cfg(test)]
mod datetime_tests {
    use super::*;

    #[test]
    fn stored_default_parameters_are_null_only_in_main() {
        // O2 writable_schema control is in tests/fixtures/datetime.py.
        let sql = "CREATE TABLE t(x DEFAULT (date(?)))";
        let (stmt, features) = Stmt::parse_schema(sql).unwrap().unwrap();
        let StmtKind::CreateTable(create) = stmt.kind else {
            panic!("table");
        };
        let (table, _, _) =
            schema_table_definition(&create, sql, 2, &features, Schema::Main).unwrap();
        let expr = table.columns[0].default.as_ref().unwrap();
        assert!(crate::bind::constant_default(expr));
        let err = schema_table_definition(&create, sql, 2, &features, Schema::Temp)
            .err()
            .unwrap();
        assert_eq!(err.message, "default value of column [x] is not constant");
    }
}
