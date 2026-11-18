//! Statement transaction boundaries and prepare-time validation.
use crate::{
    ConnectionState,
    bind::Parameters,
    catalog::{self, Schema},
    check_schema, error,
    eval::Evaluator,
    query::{Field, Relation, Scope, table_fields},
};
use mica_sql::ast::*;
use mica_storage::{btree::Btree, vfs::Vfs};
use mica_types::{Result, ResultCode, Value};
use std::cell::Cell;

impl<V: Vfs> ConnectionState<V> {
    pub(crate) fn describe(
        &mut self,
        stmt: &Stmt,
        sql: &str,
        params: &Parameters,
        bindings: &[Value],
    ) -> Result<(Vec<Field>, bool)> {
        self.autoincrement.clear();
        self.statement_multi_write = false;
        self.statement_may_abort = false;
        if needs_schema(stmt) {
            self.begin_reads()?;
            if !self.schema_loaded {
                self.load_main_catalog()?;
                self.schema_loaded = true;
            }
        }
        let current_time = Cell::new(0);
        let time_vfs = self.pager.borrow().vfs();
        let mut eval = Evaluator {
            time_vfs,
            current_time: &current_time,
            date_time_context: Default::default(),
            state: self,
            sql: sql.into(),
            params,
            bindings,
            reads: false,
            depth: 0,
            partial_results: false,
            schema_context: None,
            trigger: None,
            active_triggers: Vec::new(),
            trigger_conflict: None,
            ignore_trigger: false,
            change_count: 0,
            read_only: matches!(stmt.kind, StmtKind::Select(_)),
            resolution_only: false,
            subqueries: Vec::new(),
            descriptions: Vec::new(),
            read_tables: Vec::new(),
            view_path: Vec::new(),
        };
        let result = eval.validate_statement(stmt);
        let reads = eval.reads;
        if !self.explicit_transaction {
            self.commit_databases()?;
        }
        result
            .map(|fields| (fields, reads))
            .map_err(crate::pager::database_error)
    }
    pub(crate) fn execute(
        &mut self,
        stmt: &Stmt,
        sql: &str,
        params: &Parameters,
        bindings: &[Value],
        current_time: &Cell<i64>,
    ) -> Result<(Relation, bool)> {
        let (fields, reads) = self.describe(stmt, sql, params, bindings)?;
        match stmt.kind {
            StmtKind::Begin(mode) => {
                if self.explicit_transaction {
                    return Err(error("cannot start a transaction within a transaction"));
                }
                if mode != TransactionMode::Deferred {
                    self.db.begin_write()?;
                }
                self.explicit_transaction = true;
                return Ok((Relation::default(), false));
            }
            StmtKind::Commit => {
                if !self.explicit_transaction {
                    return Err(error("cannot commit - no transaction is active"));
                }
                self.commit_databases()?;
                self.explicit_transaction = false;
                return Ok((Relation::default(), false));
            }
            StmtKind::Rollback => {
                if !self.explicit_transaction {
                    return Err(error("cannot rollback - no transaction is active"));
                }
                self.rollback_databases()?;
                self.explicit_transaction = false;
                if self.schema_loaded {
                    self.reload()?;
                }
                return Ok((Relation::default(), false));
            }
            _ => {}
        }
        if needs_schema(stmt) {
            self.begin_reads()?;
        }
        // The in-memory catalog is reloaded from sqlite_schema after statements that can change
        // it; INSERT/UPDATE/DELETE cannot (SQLite reloads only when the schema cookie changes).
        let mut schema_change = matches!(
            stmt.kind,
            StmtKind::CreateTable(_)
                | StmtKind::CreateIndex(_)
                | StmtKind::CreateView(_)
                | StmtKind::CreateTrigger(_)
                | StmtKind::Reindex(_)
                | StmtKind::Drop { .. }
        );
        self.statement_savepoints.fill(None);
        self.failure_conflict = Conflict::Abort;
        let time_vfs = self.pager.borrow().vfs();
        let mut eval = Evaluator {
            time_vfs,
            current_time,
            date_time_context: Default::default(),
            state: self,
            sql: sql.into(),
            params,
            bindings,
            reads,
            depth: 0,
            partial_results: matches!(stmt.kind, StmtKind::Select(_)),
            schema_context: None,
            trigger: None,
            active_triggers: Vec::new(),
            trigger_conflict: None,
            ignore_trigger: false,
            change_count: 0,
            read_only: matches!(stmt.kind, StmtKind::Select(_)),
            resolution_only: false,
            subqueries: Vec::new(),
            descriptions: Vec::new(),
            read_tables: Vec::new(),
            view_path: Vec::new(),
        };
        let result = eval
            .autoincrement_begin()
            .and_then(|()| match &stmt.kind {
                StmtKind::Select(q) => eval.query(q, &[], false),
                StmtKind::CreateTable(c) => {
                    eval.create_table(stmt, c).map(|()| Relation::default())
                }
                StmtKind::CreateIndex(c) => {
                    eval.create_index(stmt, c).map(|()| Relation::default())
                }
                StmtKind::CreateView(c) => eval.create_view(stmt, c).map(|()| Relation::default()),
                StmtKind::Drop {
                    object,
                    name,
                    if_exists,
                } => eval
                    .drop_object(*object, name, *if_exists)
                    .map(|()| Relation::default()),
                StmtKind::Insert(_) | StmtKind::Update(_) | StmtKind::Delete(_) => {
                    eval.run_dml(&stmt.kind).map(|()| Relation::default())
                }
                StmtKind::CreateTrigger(c) => {
                    eval.create_trigger(stmt, c).map(|()| Relation::default())
                }
                StmtKind::Pragma(p) => eval.pragma(p, false),
                StmtKind::Reindex(n) => eval
                    .reindex(n.as_ref(), false)
                    .map(|()| Relation::default()),
                _ => Err(error("statement is not supported")),
            })
            .and_then(|relation| {
                eval.autoincrement_end()?;
                Ok(relation)
            });
        let reads = eval.reads;
        let keep = result.is_ok() || self.failure_conflict == Conflict::Fail;
        if !keep && self.failure_conflict == Conflict::Rollback {
            // The whole transaction is undone, including any DDL that ran before this statement.
            self.rollback_databases()?;
            self.explicit_transaction = false;
            schema_change = true;
        } else {
            for schema in Schema::ALL {
                if let Some(sp) = self.statement_savepoints[schema.slot()].take() {
                    if !keep {
                        self.database(schema).rollback_to(sp)?;
                    }
                    self.database(schema).release(sp)?;
                }
            }
        }
        if !self.explicit_transaction {
            if keep {
                self.commit_databases()?;
            } else {
                self.rollback_databases()?;
            }
        }
        if schema_change {
            self.reload()?;
        } else if result.is_ok()
            && matches!(&stmt.kind, StmtKind::Pragma(p) if p.value.is_some()
                && catalog::same(&p.name.name.value, "schema_version"))
        {
            // OP_SetCookie (sqlite3.c:96723-96727) invalidates the schema;
            // raw cookie writes do not prepare sqlite_schema immediately.
            self.schema_loaded = false;
        }
        result
            .map(|mut relation| {
                relation.failure = relation.failure.map(crate::pager::database_error);
                if relation.fields.is_empty() {
                    relation.fields = fields;
                }
                (relation, reads)
            })
            .map_err(crate::pager::database_error)
    }
    fn load_main_catalog(&mut self) -> Result<()> {
        use mica_storage::pager::Pager;
        let count = self.pager.borrow_mut().page_count()?;
        self.catalog = catalog::Catalog::load(&mut self.db, Schema::Main, count)
            .map_err(crate::pager::database_error)?;
        if self.pager.borrow_mut().page_count()? != 0 {
            let page = self.pager.borrow_mut().read(1)?;
            if page.get(52..56).is_some_and(|bytes| bytes != [0, 0, 0, 0]) {
                self.catalog.write_block =
                    Some("auto-vacuum page relocation is not supported".into());
            }
        }
        Ok(())
    }
    fn reload(&mut self) -> Result<()> {
        self.begin_reads()?;
        self.load_main_catalog()?;
        let count = self.schema_pager(Schema::Temp).page_count()?;
        let mut temp = catalog::Catalog::load(&mut self.temp_db, Schema::Temp, count)?;
        temp.rebind_temp_triggers(&self.temp_catalog)?;
        self.temp_catalog = temp;
        if !self.explicit_transaction {
            self.commit_databases()?;
        }
        Ok(())
    }
}

/// sqlite3.c:sqlite3ReadSchema / sqlite3LocateTable: constant expressions and
/// connection-local pragmas do not inspect the database, even after a schema error.
fn needs_schema(stmt: &Stmt) -> bool {
    let select = match &stmt.kind {
        StmtKind::Select(q) => q,
        StmtKind::Begin(_) | StmtKind::Commit | StmtKind::Rollback => {
            return false;
        }
        StmtKind::Pragma(p) => {
            // PragTyp_HEADER_VALUE, sqlite3.c:139956: these inspect header
            // cookies without preparing the schema, even if it is corrupt.
            if catalog::same(&p.name.name.value, "user_version")
                || catalog::same(&p.name.name.value, "schema_version")
            {
                return false;
            }
            return crate::pragma::reads_database(&p.name.name.value);
        }
        _ => return true,
    };
    enum Node<'a> {
        Select(&'a Select),
        From(&'a FromItem),
        Expr(&'a Expr),
    }
    let mut pending = vec![Node::Select(select)];
    while let Some(node) = pending.pop() {
        match node {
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
                    TableSource::Table(_) => return true,
                    TableSource::Subquery(q) => pending.push(Node::Select(q)),
                    TableSource::Group(items) => pending.extend(items.iter().map(Node::From)),
                }
                if let Some(JoinConstraint::On(e)) = &item.constraint {
                    pending.push(Node::Expr(e));
                }
            }
            Node::Expr(e) => {
                match &e.kind {
                    ExprKind::In {
                        set: InSet::Table(_),
                        ..
                    } => return true,
                    ExprKind::Subquery(q)
                    | ExprKind::Exists(q)
                    | ExprKind::In {
                        set: InSet::Select(q),
                        ..
                    } => pending.push(Node::Select(q)),
                    _ => {}
                }
                pending.extend(crate::bind::children(e).into_iter().map(Node::Expr));
            }
        }
    }
    false
}
impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn validate_statement(&mut self, stmt: &Stmt) -> Result<Vec<Field>> {
        if stmt.explain.is_some() {
            return Err(error("EXPLAIN is not supported"));
        }
        match &stmt.kind {
            StmtKind::Select(q) => return Ok(self.query(q, &[], true)?.fields),
            StmtKind::CreateTable(c) => {
                let schema = self.create_schema(&c.name, c.temporary)?;
                if self.check_create_name(schema, &c.name.name, "table", c.if_not_exists)? {
                    return Ok(Vec::new());
                }
                match &c.body {
                    TableBody::Columns { .. } => {
                        let (mut table, _) = catalog::table_definition(c, &self.sql, 0)?;
                        table.schema = schema;
                        let fields = table_fields(&table, None);
                        let scopes = [Scope {
                            fields: &fields,
                            values: &[],
                        }];
                        for (expr, _) in &table.checks {
                            self.validate_stored_expr(expr, "CHECK constraints", false)?;
                            self.validate_expr(expr, &scopes, false)?;
                        }
                        for column in &table.columns {
                            if let Some(e) = &column.default
                                && !crate::bind::constant_default(e)
                            {
                                return Err(error(format!(
                                    "default value of column [{}] is not constant",
                                    column.name
                                )));
                            }
                        }
                    }
                    TableBody::AsSelect(q) => {
                        self.query(q, &[], true)?;
                    }
                }
            }
            StmtKind::CreateIndex(c) => {
                check_schema(&c.name)?;
                let schema = self.index_schema(c)?;
                self.state.schema(schema).check_read(&c.table.value)?;
                if self
                    .state
                    .schema(schema)
                    .views
                    .iter()
                    .any(|v| catalog::same(&v.name, &c.table.value))
                {
                    return Err(error("views may not be indexed"));
                }
                let t = self
                    .state
                    .schema(schema)
                    .table(&c.table.value)
                    .cloned()
                    .ok_or_else(|| error(format!("no such table: main.{}", c.table.value)))?;
                self.check_writable(schema, &c.table.value)?;
                if self.check_create_name(schema, &c.name.name, "index", c.if_not_exists)? {
                    return Ok(Vec::new());
                }
                catalog::check_column_count(c.columns.len(), "index")?;
                let fields = table_fields(&t, None);
                let scopes = [Scope {
                    fields: &fields,
                    values: &[],
                }];
                // lookupName, sqlite3.c:106728-106737: the rowid names resolve in a partial-index
                // WHERE clause (NC_PartIdx) but not in an index expression (NC_IdxExpr).
                let term_scopes = [Scope {
                    fields: fields.get(..t.columns.len()).ok_or_else(crate::corrupt)?,
                    values: &[],
                }];
                for term in &c.columns {
                    self.validate_stored_expr(&term.expr, "index expressions", true)?;
                    self.validate_expr(&term.expr, &term_scopes, false)?;
                }
                if let Some(e) = &c.where_clause {
                    self.validate_stored_expr(e, "partial index WHERE clauses", true)?;
                    self.validate_expr(e, &scopes, false)?;
                }
            }
            StmtKind::CreateView(c) => {
                if self.params.count != 0 {
                    return Err(error("parameters are not allowed in views"));
                }
                let schema = self.create_schema(&c.name, c.temporary)?;
                if !self.check_create_name(schema, &c.name.name, "view", c.if_not_exists)?
                    && schema == Schema::Main
                {
                    crate::ddl::validate_schema_select(&c.select, "view", &c.name.name.value)?;
                }
                // SQLite defers resolution of a view body until it is referenced.
            }
            StmtKind::Drop {
                object,
                name,
                if_exists,
            } => {
                let kind = match object {
                    ObjectKind::Table => "table",
                    ObjectKind::Index => "index",
                    ObjectKind::View => "view",
                    ObjectKind::Trigger => "trigger",
                };
                if let Some(e) = self
                    .object_schema(name, *object)?
                    .and_then(|s| self.state.schema(s).object(&name.name.value, *object))
                {
                    if let Some(schema) = self.object_schema(name, *object)? {
                        self.check_drop(schema, e)?;
                    }
                    if e.kind != kind {
                        return Err(error(format!(
                            "use DROP {} to delete {} {}",
                            e.kind.to_ascii_uppercase(),
                            e.kind,
                            e.name
                        )));
                    }
                    if e.kind == "index" && e.sql.is_none() {
                        return Err(error(
                            "index associated with UNIQUE or PRIMARY KEY constraint cannot be dropped",
                        ));
                    }
                } else if !if_exists {
                    return Err(error(format!("no such {kind}: {}", self.table_name(name))));
                }
            }
            StmtKind::Insert(i) => {
                let t = self.writable_table(&i.table, &TriggerEvent::Insert)?;
                self.register_autoincrement(&t)?;
                self.register_insert_journal(&t, i);
                let targets = if i.columns.is_empty() {
                    t.columns.len()
                } else {
                    for n in &i.columns {
                        if t.target(&n.value).is_none() {
                            return Err(error(format!(
                                "table {} has no column named {}",
                                t.name, n.value
                            )));
                        }
                    }
                    i.columns.len()
                };
                if let InsertSource::Select(q) = &i.source {
                    let count = if let Some(row) = crate::dml::single_values(&i.source) {
                        for expr in row {
                            self.validate_expr(expr, &[], false)?;
                        }
                        row.len()
                    } else {
                        self.query(q, &[], true)?.fields.len()
                    };
                    if count != targets {
                        return Err(error(if i.columns.is_empty() {
                            format!(
                                "table {} has {} columns but {} values were supplied",
                                t.name, targets, count
                            )
                        } else {
                            format!("{count} values for {targets} columns")
                        }));
                    }
                } else if !i.columns.is_empty() {
                    // sqlite3Insert, sqlite3.c:133123-133126: DEFAULT VALUES
                    // supplies zero expressions when an explicit list is present.
                    return Err(error(format!("0 values for {targets} columns")));
                }
                if !i.upsert.is_empty() {
                    self.validate_upsert(&t, i)?;
                }
                self.validate_dml_triggers(&t, &TriggerEvent::Insert)?;
                self.validate_replace_triggers(&t, i.conflict)?;
            }
            StmtKind::Update(u) => {
                self.state.statement_multi_write = true;
                let t = self.writable_table(&u.table, &crate::trigger::update_event(u))?;
                if !u.from.is_empty() {
                    return Err(error("UPDATE FROM is not supported"));
                }
                let fields = table_fields(&t, u.alias.as_ref().map(|n| n.value.as_str()));
                let scopes = [Scope {
                    fields: &fields,
                    values: &[],
                }];
                for a in &u.assignments {
                    for n in &a.columns {
                        if t.target(&n.value).is_none() {
                            return Err(error(format!("no such column: {}", n.value)));
                        }
                    }
                    if a.columns.len() != 1 {
                        return Err(error("row-value assignments are not supported"));
                    }
                    self.validate_expr(&a.value, &scopes, false)?;
                }
                if let Some(e) = &u.where_clause {
                    self.validate_expr(e, &scopes, false)?;
                }
                self.validate_dml_triggers(&t, &crate::trigger::update_event(u))?;
                self.validate_replace_triggers(&t, u.conflict)?;
            }
            StmtKind::Delete(d) => {
                self.state.statement_multi_write = true;
                let t = self.writable_table(&d.table, &TriggerEvent::Delete)?;
                let fields = table_fields(&t, d.alias.as_ref().map(|n| n.value.as_str()));
                let scopes = [Scope {
                    fields: &fields,
                    values: &[],
                }];
                if let Some(e) = &d.where_clause {
                    self.validate_expr(e, &scopes, false)?;
                }
                self.validate_dml_triggers(&t, &TriggerEvent::Delete)?;
            }
            StmtKind::Pragma(p) => return Ok(self.pragma(p, true)?.fields),
            StmtKind::CreateTrigger(c) => {
                self.validate_trigger(c)?;
            }
            StmtKind::Reindex(n) => self.reindex(n.as_ref(), true)?,
            _ => {}
        }
        Ok(Vec::new())
    }
    fn check_create_name(
        &self,
        schema: Schema,
        name: &Name,
        requested: &str,
        if_not_exists: bool,
    ) -> Result<bool> {
        self.state.schema(schema).check_storage_write(&name.value)?;
        reject_reserved(&name.value)?;
        let Some(existing) = self
            .state
            .schema(schema)
            .entries
            .iter()
            .find(|e| e.kind != "trigger" && catalog::same(&e.name, &name.value))
        else {
            return Ok(false);
        };
        // sqlite3.c:121854-121868,124629-124643: table/view and index clashes
        // are never suppressed across namespaces by IF NOT EXISTS.
        let message = if requested == "index" {
            if existing.kind == "index" {
                if if_not_exists {
                    return Ok(true);
                }
                format!("index {} already exists", name.value)
            } else {
                format!("there is already a table named {}", name.value)
            }
        } else if existing.kind == "index" {
            format!("there is already an index named {}", name.value)
        } else {
            if if_not_exists {
                return Ok(true);
            }
            format!(
                "{} {} already exists",
                existing.kind,
                name.span.text(&self.sql).unwrap_or(&name.value)
            )
        };
        Err(error(message))
    }
    pub(crate) fn writable_table(
        &mut self,
        name: &QualifiedName,
        event: &TriggerEvent,
    ) -> Result<catalog::Table> {
        if let Some(t) = self.lookup_table(name)? {
            self.check_writable(t.schema, &t.name)?;
            return Ok(t);
        }
        if let Some(schema) = self.object_schema(name, ObjectKind::View)? {
            self.check_writable(schema, &name.name.value)?;
            if !self
                .matching_triggers(schema, &name.name.value, event)
                .is_empty()
            {
                return self.view_table(name, schema);
            }
            return Err(error(format!(
                "cannot modify {} because it is a view",
                name.name.value
            )));
        }
        if [
            "sqlite_schema",
            "sqlite_master",
            "sqlite_temp_schema",
            "sqlite_temp_master",
        ]
        .iter()
        .any(|n| catalog::same(n, &name.name.value))
        {
            return Err(error(format!(
                "table {} may not be modified",
                name.name.value
            )));
        }
        Err(error(format!("no such table: {}", self.table_name(name))))
    }
}
pub(crate) fn reject_reserved(name: &str) -> Result<()> {
    if name
        .get(..7)
        .is_some_and(|n| n.eq_ignore_ascii_case("sqlite_"))
    {
        return Err(crate::Error::new(
            ResultCode::Error,
            format!("object name reserved for internal use: {name}"),
        ));
    }
    Ok(())
}
