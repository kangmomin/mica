//! Per-execution evaluator shared by binding, expressions, relational and write operations.
use crate::{ConnectionState, bind::Parameters};
use mica_storage::vfs::Vfs;
use mica_types::datetime::{DateTimeContext, LocalTime};
use mica_types::{Collation, Value, functions::FunctionContext};
use std::{cell::Cell, rc::Rc};

pub(crate) struct Evaluator<'a, V: Vfs> {
    pub time_vfs: Rc<V>,
    pub current_time: &'a Cell<i64>,
    pub date_time_context: DateTimeContext,
    pub state: &'a mut ConnectionState<V>,
    pub sql: String,
    pub params: &'a Parameters,
    pub bindings: &'a [Value],
    pub reads: bool,
    pub depth: usize,
    pub partial_results: bool,
    pub schema_context: Option<crate::catalog::Schema>,
    pub trigger: Option<std::rc::Rc<crate::trigger::TriggerFrame>>,
    pub active_triggers: Vec<(crate::catalog::Schema, String)>,
    pub trigger_conflict: Option<mica_sql::ast::Conflict>,
    pub ignore_trigger: bool,
    pub change_count: i64,
    pub read_only: bool,
    /// UPSERT conflict targets resolve nested queries without scalar code generation.
    pub resolution_only: bool,
    pub subqueries: Vec<crate::query::CachedSubquery>,
    pub descriptions: Vec<crate::query::QueryDescription>,
    pub read_tables: Vec<(crate::catalog::Schema, u32)>,
    pub view_path: Vec<(String, mica_sql::ast::Span)>,
}

pub(crate) struct FunctionEnv<'a, V: Vfs> {
    pub time_vfs: &'a V,
    pub current_time: &'a Cell<i64>,
    pub date_time_context: DateTimeContext,
    pub changes: i64,
    pub total_changes: i64,
    pub last_insert_rowid: i64,
    pub collation: Collation,
}
impl<V: Vfs> FunctionContext for FunctionEnv<'_, V> {
    fn current_time(&self) -> mica_types::Result<i64> {
        // sqlite3StmtCurrentTime, sqlite3.c:90910–90923: cache every successful
        // nonzero value, including negatives; failed or zero reads are retried.
        if self.current_time.get() == 0 {
            self.current_time
                .set(self.time_vfs.current_time().unwrap_or(0));
        }
        Ok(self.current_time.get())
    }
    fn local_time(&self, unix_seconds: i64) -> mica_types::Result<LocalTime> {
        self.time_vfs.local_time(unix_seconds)
    }
    fn date_time_context(&self) -> DateTimeContext {
        self.date_time_context
    }
    fn changes(&self) -> i64 {
        self.changes
    }
    fn total_changes(&self) -> i64 {
        self.total_changes
    }
    fn last_insert_rowid(&self) -> i64 {
        self.last_insert_rowid
    }
    fn collation(&self) -> Collation {
        self.collation
    }
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn function_env(&self, collation: Collation) -> FunctionEnv<'_, V> {
        FunctionEnv {
            time_vfs: self.time_vfs.as_ref(),
            current_time: self.current_time,
            date_time_context: self.date_time_context,
            changes: self.state.changes,
            total_changes: self.state.total_changes,
            last_insert_rowid: self.state.last_insert_rowid,
            collation,
        }
    }

    /// Restore purity restrictions on both success and error, including nested
    /// expressions; DEFAULT and trigger bodies retain the enclosing normal mode.
    pub(crate) fn with_date_time_context<T>(
        &mut self,
        context: DateTimeContext,
        evaluate: impl FnOnce(&mut Self) -> mica_types::Result<T>,
    ) -> mica_types::Result<T> {
        let previous = std::mem::replace(&mut self.date_time_context, context);
        let result = evaluate(self);
        self.date_time_context = previous;
        result
    }
    pub(crate) fn check_writable(
        &self,
        schema: crate::catalog::Schema,
        name: &str,
    ) -> mica_types::Result<()> {
        self.state.schema(schema).check_write(name)?;
        for trigger in &self.state.temp_catalog.triggers {
            if trigger.table_schema == schema
                && crate::catalog::same(&trigger.definition.table.name.value, name)
                && let Some(e) = self.state.temp_catalog.object(
                    &trigger.definition.name.name.value,
                    mica_sql::ast::ObjectKind::Trigger,
                )
                && let Some(reason) = &e.unsupported
            {
                return Err(crate::error(format!(
                    "table {name} is read-only: unsupported trigger {}: {reason}",
                    e.name
                )));
            }
        }
        Ok(())
    }
    pub(crate) fn object_schema(
        &self,
        name: &mica_sql::ast::QualifiedName,
        kind: mica_sql::ast::ObjectKind,
    ) -> mica_types::Result<Option<crate::catalog::Schema>> {
        use crate::catalog::Schema;
        let explicit = match &name.schema {
            Some(n) => match Schema::parse(&n.value) {
                Ok(s) => Some(s),
                Err(_) => return Ok(None),
            },
            None => None,
        };
        let choices = if let Some(s) = explicit.or(self.schema_context) {
            vec![s]
        } else {
            vec![Schema::Temp, Schema::Main]
        };
        // sqlite3.c:120908-120919: normal lookup searches the connection's temp schema first.
        Ok(choices.into_iter().find(|&s| {
            self.state
                .schema(s)
                .object(&name.name.value, kind)
                .is_some()
        }))
    }
    pub(crate) fn schema_table(
        &self,
        name: &mica_sql::ast::QualifiedName,
    ) -> Option<crate::catalog::Schema> {
        use crate::catalog::{Schema, same};
        let n = &name.name.value;
        let explicit = match &name.schema {
            Some(n) => Some(Schema::parse(&n.value).ok()?),
            None => None,
        };
        if same(n, "sqlite_temp_schema") || same(n, "sqlite_temp_master") {
            return (explicit.unwrap_or(Schema::Temp) == Schema::Temp).then_some(Schema::Temp);
        }
        (same(n, "sqlite_schema") || same(n, "sqlite_master"))
            .then_some(explicit.or(self.schema_context).unwrap_or(Schema::Main))
    }
    pub(crate) fn create_schema(
        &mut self,
        name: &mica_sql::ast::QualifiedName,
        temporary: bool,
    ) -> mica_types::Result<crate::catalog::Schema> {
        use crate::catalog::Schema;
        let explicit = name
            .schema
            .as_ref()
            .map(|n| Schema::parse(&n.value))
            .transpose()?;
        if temporary && explicit.is_some_and(|s| s != Schema::Temp) {
            return Err(crate::error("temporary table name must be unqualified"));
        }
        let schema = explicit.unwrap_or(if temporary {
            Schema::Temp
        } else {
            Schema::Main
        });
        if schema == Schema::Temp {
            self.state.open_temp()?;
        }
        Ok(schema)
    }
    pub(crate) fn index_schema(
        &self,
        create: &mica_sql::ast::CreateIndex,
    ) -> mica_types::Result<crate::catalog::Schema> {
        use mica_sql::ast::{ObjectKind, QualifiedName};
        let name = QualifiedName {
            schema: create.name.schema.clone(),
            name: create.table.clone(),
            span: create.table.span,
        };
        if let Some(schema) = self.object_schema(&name, ObjectKind::Table)? {
            return Ok(schema);
        }
        if create
            .name
            .schema
            .as_ref()
            .is_some_and(|n| n.value.eq_ignore_ascii_case("temp"))
            && self
                .state
                .catalog
                .object(&create.table.value, ObjectKind::Table)
                .is_some()
        {
            // sqlite3.c:124543-124578: a TEMP index cannot attach to a main table.
            return Err(crate::error(format!(
                "cannot create a TEMP index on non-TEMP table \"{}\"",
                create.table.value
            )));
        }
        Err(crate::error(format!(
            "no such table: {}.{}",
            create
                .name
                .schema
                .as_ref()
                .map_or("main", |n| n.value.as_str()),
            create.table.value
        )))
    }

    pub(crate) fn lookup_table(
        &self,
        name: &mica_sql::ast::QualifiedName,
    ) -> mica_types::Result<Option<crate::catalog::Table>> {
        let Some(schema) = self.object_schema(name, mica_sql::ast::ObjectKind::Table)? else {
            return Ok(None);
        };
        self.state.schema(schema).check_read(&name.name.value)?;
        Ok(self.state.schema(schema).table(&name.name.value).cloned())
    }
    pub(crate) fn table_name(&self, name: &mica_sql::ast::QualifiedName) -> String {
        name.schema
            .as_ref()
            .map(|n| n.value.as_str())
            .or(self.schema_context.map(|s| s.name()))
            .map_or_else(
                || name.name.value.clone(),
                |s| format!("{s}.{}", name.name.value),
            )
    }
}
