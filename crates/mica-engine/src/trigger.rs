//! Stored row programs share the caller's statement savepoints and conflict policy.
use crate::{
    catalog::{Column, Schema, Table, Trigger, same},
    error,
    eval::Evaluator,
    query::{Field, Scope, table_fields},
};
use mica_sql::ast::*;
use mica_storage::vfs::Vfs;
use mica_types::{Affinity, Error, Result, ResultCode, Value, ops};
use std::rc::Rc;

pub(crate) struct TriggerFrame {
    fields: Vec<Field>,
    values: Vec<Value>,
}
impl TriggerFrame {
    fn new(table: &Table, old: Option<&[Value]>, new: Option<&[Value]>) -> Self {
        let mut fields = Vec::new();
        let mut values = Vec::new();
        for (alias, row) in [("old", old), ("new", new)] {
            let Some(row) = row else { continue };
            let mut part = table_fields(table, Some(alias));
            if table.root == 0 {
                part.truncate(table.columns.len());
            }
            for (i, field) in part.iter_mut().enumerate() {
                // sqlite3.c:106689-106714: TK_TRIGGER has affinity only for rowid.
                // Its declared collation is retained (108385-108432).
                field.affinity =
                    (field.rowid || table.rowid_alias == Some(i)).then_some(Affinity::Integer);
                field.hidden = true;
                field.schema = None;
            }
            // OP_RealAffinity, sqlite3.c:94634: view pseudo-columns convert
            // integers only; numeric text and every other affinity stay intact.
            values.extend(row.iter().take(part.len()).enumerate().map(|(i, value)| {
                if table.root == 0
                    && table
                        .columns
                        .get(i)
                        .is_some_and(|c| c.affinity == Affinity::Real)
                    && let Value::Integer(n) = value
                {
                    Value::Real(*n as f64)
                } else {
                    value.clone()
                }
            }));
            fields.extend(part);
        }
        Self { fields, values }
    }
}

pub(crate) fn with_scope<'a>(
    scopes: &'a [Scope<'a>],
    frame: Option<&'a TriggerFrame>,
) -> std::borrow::Cow<'a, [Scope<'a>]> {
    if let Some(frame) = frame
        && !scopes
            .iter()
            .any(|s| std::ptr::eq(s.fields, frame.fields.as_slice()))
    {
        let mut result = scopes.to_vec();
        result.push(Scope {
            fields: &frame.fields,
            values: &frame.values,
        });
        std::borrow::Cow::Owned(result)
    } else {
        std::borrow::Cow::Borrowed(scopes)
    }
}

pub(crate) fn update_event(update: &Update) -> TriggerEvent {
    TriggerEvent::Update(
        update
            .assignments
            .iter()
            .flat_map(|a| a.columns.iter().cloned())
            .collect(),
    )
}
fn event_matches(trigger: &TriggerEvent, event: &TriggerEvent) -> bool {
    match (trigger, event) {
        (TriggerEvent::Insert, TriggerEvent::Insert)
        | (TriggerEvent::Delete, TriggerEvent::Delete) => true,
        (TriggerEvent::Update(of), TriggerEvent::Update(changed)) => {
            of.is_empty()
                || of
                    .iter()
                    .any(|a| changed.iter().any(|b| same(&a.value, &b.value)))
        }
        _ => false,
    }
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn matching_triggers(
        &self,
        schema: Schema,
        table: &str,
        event: &TriggerEvent,
    ) -> Vec<Trigger> {
        let applies = |t: &&Trigger| {
            t.table_schema == schema
                && same(&t.definition.table.name.value, table)
                && event_matches(&t.definition.event, event)
                && self
                    .state
                    .schema(t.schema)
                    .object(&t.definition.name.name.value, ObjectKind::Trigger)
                    .is_none_or(|e| e.unsupported.is_none())
        };
        // sqlite3.c:150559-150591: external TEMP programs precede the table's list.
        let mut result: Vec<_> = if schema == Schema::Main {
            self.state
                .temp_catalog
                .trigger_order
                .iter()
                .rev()
                .filter_map(|n| {
                    self.state
                        .temp_catalog
                        .triggers
                        .iter()
                        .find(|t| same(&t.definition.name.name.value, n))
                })
                .filter(applies)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        result.extend(
            self.state
                .schema(schema)
                .triggers
                .iter()
                .rev()
                .filter(applies)
                .cloned(),
        );
        result
    }
    pub(crate) fn validate_trigger(&mut self, c: &CreateTrigger) -> Result<(Schema, Schema)> {
        if c.temporary && c.name.schema.is_some() {
            return Err(error("temporary trigger may not have qualified name"));
        }
        crate::check_schema(&c.name)?;
        let initial = self.object_schema(&c.table, ObjectKind::Table)?;
        let schema = c
            .name
            .schema
            .as_ref()
            .map(|n| Schema::parse(&n.value))
            .transpose()?
            .unwrap_or(if c.temporary || initial == Some(Schema::Temp) {
                Schema::Temp
            } else {
                Schema::Main
            });
        if schema == Schema::Temp {
            self.state.open_temp()?;
        }
        self.state
            .schema(schema)
            .check_storage_write(&c.name.name.value)?;
        if schema == Schema::Main
            && let Some(db) = &c.table.schema
            && !same(&db.value, "main")
        {
            return Err(error(format!(
                "trigger {} cannot reference objects in database {}",
                c.name.name.value, db.value
            )));
        }
        let mut target = c.table.clone();
        if schema == Schema::Main && target.schema.is_none() {
            target.schema = Some(Name {
                value: "main".into(),
                quote: QuoteStyle::Bare,
                span: Span::default(),
            });
        }
        let target_schema = self
            .object_schema(&target, ObjectKind::Table)?
            .or_else(|| self.schema_table(&target))
            .ok_or_else(|| {
                error(format!(
                    "no such table: {}",
                    if target.schema.is_none() {
                        format!("main.{}", target.name.value)
                    } else {
                        self.table_name(&target)
                    }
                ))
            })?;
        self.state
            .schema(target_schema)
            .check_read(&target.name.value)?;
        crate::statement::reject_reserved(&c.name.name.value)?;
        if self
            .state
            .schema(schema)
            .object(&c.name.name.value, ObjectKind::Trigger)
            .is_some()
        {
            if !c.if_not_exists {
                return Err(error(format!(
                    "trigger {} already exists",
                    c.name
                        .name
                        .span
                        .text(&self.sql)
                        .unwrap_or(&c.name.name.value)
                )));
            }
            return Ok((schema, target_schema));
        }
        if self.schema_table(&target).is_some() {
            return Err(error("cannot create trigger on system table"));
        }
        let view = self
            .state
            .schema(target_schema)
            .table(&target.name.value)
            .is_none();
        if view && c.time != TriggerTime::InsteadOf {
            return Err(error(format!(
                "cannot create {} trigger on view: {}",
                if c.time == TriggerTime::Before {
                    "BEFORE"
                } else {
                    "AFTER"
                },
                self.table_name(&c.table)
            )));
        }
        if !view && c.time == TriggerTime::InsteadOf {
            return Err(error(format!(
                "cannot create INSTEAD OF trigger on table: {}",
                self.table_name(&c.table)
            )));
        }
        if self.params.count != 0 {
            return Err(error("trigger cannot use variables"));
        }
        for stmt in &c.body {
            let (target, indexed) = match &stmt.kind {
                StmtKind::Insert(i) => (Some(&i.table), None),
                StmtKind::Update(u) => (Some(&u.table), u.indexed.as_ref()),
                StmtKind::Delete(d) => (Some(&d.table), d.indexed.as_ref()),
                _ => (None, None),
            };
            if target.is_some_and(|n| n.schema.is_some()) {
                return Err(error(
                    "qualified table names are not allowed on INSERT, UPDATE, and DELETE statements within triggers",
                ));
            }
            if let Some(indexed) = indexed {
                return Err(error(format!(
                    "the {} clause is not allowed on UPDATE or DELETE statements within triggers",
                    if matches!(indexed, Indexed::By(_)) {
                        "INDEXED BY"
                    } else {
                        "NOT INDEXED"
                    }
                )));
            }
            if schema == Schema::Main {
                validate_body_schema(stmt, &c.name.name.value)?;
            }
        }
        if schema == Schema::Main
            && let Some(e) = &c.when
        {
            validate_trigger_expr(e, &c.name.name.value)?;
        }
        Ok((schema, target_schema))
    }
    pub(crate) fn create_trigger(&mut self, stmt: &Stmt, c: &CreateTrigger) -> Result<()> {
        let (schema, _) = self.validate_trigger(c)?;
        if c.if_not_exists
            && self
                .state
                .schema(schema)
                .object(&c.name.name.value, ObjectKind::Trigger)
                .is_some()
        {
            return Ok(());
        }
        self.initialize_schema(schema)?;
        let sql = mica_sql::schema_sql(&self.sql, stmt)?;
        let table_schema = self.validate_trigger(c)?.1;
        let table = self
            .state
            .schema(table_schema)
            .object(&c.table.name.value, ObjectKind::Table)
            .ok_or_else(crate::corrupt)?
            .name
            .clone();
        self.schema_entry(schema, "trigger", &c.name.name.value, &table, 0, Some(&sql))?;
        self.bump_schema(schema)
    }
    pub(crate) fn view_table(&mut self, name: &QualifiedName, schema: Schema) -> Result<Table> {
        let columns = self
            .table_source(name, None, &[], true)?
            .fields
            .into_iter()
            .map(|f| Column {
                name: f.name,
                declared: f.declared.unwrap_or_default(),
                affinity: f.affinity.unwrap_or(Affinity::Blob),
                collation: f.collation.unwrap_or_default(),
                default: None,
                not_null: None,
                primary: 0,
            })
            .collect();
        Ok(Table {
            schema,
            name: name.name.value.clone(),
            root: 0,
            columns,
            rowid_alias: None,
            rowid_conflict: Conflict::Abort,
            autoincrement: false,
            checks: Vec::new(),
            sql: String::new(),
        })
    }
    pub(crate) fn validate_dml_triggers(
        &mut self,
        table: &Table,
        event: &TriggerEvent,
    ) -> Result<()> {
        let nulls = vec![Value::Null; table.columns.len() + 1];
        for trigger in self.matching_triggers(table.schema, &table.name, event) {
            let id = (
                trigger.schema,
                trigger.definition.name.name.value.to_ascii_lowercase(),
            );
            if self.active_triggers.contains(&id) {
                continue;
            }
            let old = (!matches!(event, TriggerEvent::Insert)).then_some(nulls.as_slice());
            let new = (!matches!(event, TriggerEvent::Delete)).then_some(nulls.as_slice());
            self.with_trigger(&trigger, table, old, new, true)?;
        }
        Ok(())
    }
    pub(crate) fn validate_replace_triggers(
        &mut self,
        table: &Table,
        conflict: Option<Conflict>,
    ) -> Result<()> {
        let policy = self.trigger_conflict.or(conflict);
        if self.state.recursive_triggers
            && (policy == Some(Conflict::Replace)
                || (policy.is_none()
                    && (table.rowid_conflict == Conflict::Replace
                        || self
                            .state
                            .schema(table.schema)
                            .indexes(&table.name)
                            .iter()
                            .any(|i| i.conflict == Conflict::Replace))))
        {
            // sqlite3GenerateConstraintChecks, sqlite3.c:134067-134085.
            self.validate_dml_triggers(table, &TriggerEvent::Delete)?;
        }
        Ok(())
    }
    pub(crate) fn fire_triggers(
        &mut self,
        table: &Table,
        event: &TriggerEvent,
        time: TriggerTime,
        old: Option<&[Value]>,
        new: Option<&[Value]>,
    ) -> Result<bool> {
        for trigger in self.matching_triggers(table.schema, &table.name, event) {
            if trigger.definition.time != time {
                continue;
            }
            let id = (
                trigger.schema,
                trigger.definition.name.name.value.to_ascii_lowercase(),
            );
            // OP_Program sqlite3.c:99831-99846 suppresses an already active trigger
            // regardless of its ON CONFLICT variant when recursion is disabled.
            if !self.state.recursive_triggers && self.active_triggers.contains(&id) {
                continue;
            }
            if !self.with_trigger(&trigger, table, old, new, false)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn with_trigger(
        &mut self,
        trigger: &Trigger,
        table: &Table,
        old: Option<&[Value]>,
        new: Option<&[Value]>,
        describe: bool,
    ) -> Result<bool> {
        if self.active_triggers.len() >= 64 {
            return Err(error("too many levels of trigger recursion"));
        }
        let id = (
            trigger.schema,
            trigger.definition.name.name.value.to_ascii_lowercase(),
        );
        self.active_triggers.push(id);
        let frame = self
            .trigger
            .replace(Rc::new(TriggerFrame::new(table, old, new)));
        let sql = std::mem::replace(&mut self.sql, trigger.sql.clone());
        let context = self.schema_context;
        self.schema_context = (trigger.schema == Schema::Main).then_some(Schema::Main);
        // OP_Once flags reset on each trigger invocation (sqlite3.c:99925-99926).
        let cache = std::mem::take(&mut self.subqueries);
        let path = std::mem::take(&mut self.view_path);
        let changes = self.state.changes;
        let rowid = self.state.last_insert_rowid;
        let result = (|| {
            if let Some(e) = &trigger.definition.when {
                if describe {
                    self.validate_expr(e, &[], false)?;
                } else if ops::truth(&self.predicate_expr(e, &[], None)?) != Some(true) {
                    return Ok(());
                }
            }
            for stmt in &trigger.definition.body {
                if describe {
                    self.validate_statement(stmt)?;
                } else {
                    match &stmt.kind {
                        StmtKind::Select(q) => {
                            self.query(q, &[], false)?;
                        }
                        StmtKind::Insert(_) | StmtKind::Update(_) | StmtKind::Delete(_) => {
                            self.run_dml(&stmt.kind)?
                        }
                        _ => return Err(error("statement is not allowed in a trigger")),
                    }
                }
            }
            Ok(())
        })();
        self.subqueries = cache;
        self.view_path = path;
        self.state.changes = changes;
        self.state.last_insert_rowid = rowid;
        self.schema_context = context;
        self.sql = sql;
        self.trigger = frame;
        self.active_triggers.pop();
        if self.ignore_trigger {
            self.ignore_trigger = false;
            // OP_Halt sqlite3.c:93814-93833 jumps to the caller's next-row label.
            return Ok(false);
        }
        result.map(|()| true)
    }
    pub(crate) fn raise(&mut self, action: Conflict, message: Option<&str>) -> Result<Value> {
        if self.trigger.is_none() {
            return Err(error("RAISE() may only be used within a trigger-program"));
        }
        if action == Conflict::Ignore {
            // Private control unwind, consumed by the closest trigger frame above.
            self.ignore_trigger = true;
            return Err(Error::new(ResultCode::Abort, "trigger ignored row"));
        }
        self.state.failure_conflict = action;
        Err(Error::new(ResultCode::Constraint, message.unwrap_or("")))
    }
    pub(crate) fn run_dml(&mut self, kind: &StmtKind) -> Result<()> {
        let count = std::mem::replace(&mut self.change_count, 0);
        let policy = self.trigger_conflict;
        self.trigger_conflict = match kind {
            StmtKind::Insert(i) => policy.or(i.conflict),
            StmtKind::Update(u) => policy.or(u.conflict),
            _ => None,
        };
        let result = match kind {
            StmtKind::Insert(i) => self.insert(i),
            StmtKind::Update(u) => self.update(u),
            StmtKind::Delete(d) => self.delete(d),
            _ => Err(crate::corrupt()),
        };
        let changed = std::mem::replace(&mut self.change_count, count);
        self.trigger_conflict = policy;
        let keep = result.is_ok() || self.state.failure_conflict == Conflict::Fail;
        self.state.changes = if keep { changed } else { 0 };
        // sqlite3.c:87119-87125,87754-87766: completed trigger statements count
        // even if their caller later aborts; an interrupted trigger step does not.
        if result.is_ok() || (keep && self.trigger.is_none()) {
            self.state.total_changes = self.state.total_changes.saturating_add(changed);
        }
        result
    }
}

fn validate_trigger_expr(expr: &Expr, name: &str) -> Result<()> {
    let select = Select {
        first: SelectCore::Values(vec![vec![expr.clone()]]),
        compounds: Vec::new(),
        order_by: Vec::new(),
        limit: None,
        span: Span::default(),
    };
    crate::ddl::validate_schema_select(&select, "trigger", name)
}
fn validate_body_schema(stmt: &Stmt, name: &str) -> Result<()> {
    match &stmt.kind {
        StmtKind::Select(q) => crate::ddl::validate_schema_select(q, "trigger", name)?,
        StmtKind::Insert(i) => {
            if let InsertSource::Select(q) = &i.source {
                crate::ddl::validate_schema_select(q, "trigger", name)?;
            }
        }
        StmtKind::Update(u) => {
            for a in &u.assignments {
                validate_trigger_expr(&a.value, name)?;
            }
            if let Some(e) = &u.where_clause {
                validate_trigger_expr(e, name)?;
            }
        }
        StmtKind::Delete(d) => {
            if let Some(e) = &d.where_clause {
                validate_trigger_expr(e, name)?;
            }
        }
        _ => {}
    }
    Ok(())
}
