//! Catalog mutations share the surrounding statement savepoint with their B-trees.
use crate::{
    catalog::{self, Schema},
    error,
    eval::Evaluator,
};
use mica_sql::ast::*;
use mica_storage::{
    btree::{Meta, SeekOp, TreeKind},
    record,
    vfs::Vfs,
};
use mica_types::{Result, Value};

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn check_drop(&self, schema: Schema, entry: &catalog::Entry) -> Result<()> {
        self.state.schema(schema).check_storage_write(&entry.name)?;
        if entry.kind == "table" {
            self.state.schema(schema).check_shadow_write(&entry.name)?;
        }
        if entry.kind == "table" && catalog::same(&entry.name, "sqlite_sequence") {
            return Err(error("table sqlite_sequence may not be dropped"));
        }
        // sqlite3.c:123910-123996: a virtual table's xDestroy owns its shadow
        // storage. Generic B-tree deletion cannot reproduce that operation.
        if entry.kind == "table" && entry.root == 0 {
            return Err(error(format!(
                "cannot drop table {}: virtual table storage is not supported",
                entry.name
            )));
        }
        if entry.kind == "table" && entry.root > 1 {
            let page = self.state.schema_pager(schema).read(entry.root)?;
            if matches!(page.first(), Some(2 | 10)) {
                return Err(error(format!(
                    "cannot drop table {}: WITHOUT ROWID page reclamation is not supported",
                    entry.name
                )));
            }
        }
        if matches!(entry.kind.as_str(), "index" | "trigger") {
            let owner = self
                .state
                .schema(schema)
                .triggers
                .iter()
                .find(|t| {
                    entry.kind == "trigger"
                        && catalog::same(&t.definition.name.name.value, &entry.name)
                })
                .map_or(schema, |t| t.table_schema);
            self.check_writable(owner, &entry.table)?;
        }
        Ok(())
    }
    pub(crate) fn create_table(&mut self, stmt: &Stmt, c: &CreateTable) -> Result<()> {
        let schema = self.create_schema(&c.name, c.temporary)?;
        if self
            .state
            .schema(schema)
            .entry(&c.name.name.value)
            .is_some()
            && c.if_not_exists
        {
            return Ok(());
        }
        if let TableBody::AsSelect(q) = &c.body {
            let mut relation = self.query(q, &[], false)?;
            crate::query::unique_names(&mut relation.fields);
            let columns: Vec<_> = relation
                .fields
                .iter()
                .map(|f| {
                    (
                        f.name.clone(),
                        f.affinity.unwrap_or(mica_types::Affinity::Blob),
                    )
                })
                .collect();
            let sql = mica_sql::schema_sql_ctas(&c.name.name.value, &columns);
            let sql = sql?;
            let Some((
                Stmt {
                    kind: StmtKind::CreateTable(definition),
                    ..
                },
                _,
            )) = mica_sql::parse_one(&sql)?
            else {
                return Err(crate::corrupt());
            };
            self.initialize_schema(schema)?;
            let root = self.state.database(schema).create_tree(TreeKind::Table)?;
            let (mut table, _) = catalog::table_definition(&definition, &sql, root)?;
            table.schema = schema;
            self.schema_entry(schema, "table", &table.name, &table.name, root, Some(&sql))?;
            for (i, mut row) in relation.rows.into_iter().enumerate() {
                let rowid = i64::try_from(i)
                    .ok()
                    .and_then(|i| i.checked_add(1))
                    .ok_or_else(|| {
                        crate::Error::new(crate::ResultCode::Full, "database or disk is full")
                    })?;
                for (value, col) in row.iter_mut().zip(&table.columns) {
                    *value = mica_types::convert::apply_affinity(value, col.affinity);
                }
                row.push(Value::Integer(rowid));
                self.write_row(&table, rowid, &row)?;
            }
            return self.bump_schema(schema);
        }
        self.initialize_schema(schema)?;
        let root = self.state.database(schema).create_tree(TreeKind::Table)?;
        let sql = mica_sql::schema_sql(&self.sql, stmt)?;
        let (table, indexes) = catalog::table_definition(c, &self.sql, root)?;
        self.schema_entry(
            schema,
            "table",
            &c.name.name.value,
            &c.name.name.value,
            root,
            Some(&sql),
        )?;
        for mut index in indexes {
            index.root = self.state.database(schema).create_tree(TreeKind::Index)?;
            self.state
                .database(schema)
                .index_cursor(index.root, &index.spec)?;
            self.schema_entry(schema, "index", &index.name, &index.table, index.root, None)?;
        }
        // sqlite3.c:123470-123482: allocate sqlite_sequence after the table
        // and its autoindexes, with no extra schema-cookie increment.
        if table.autoincrement && self.state.schema(schema).table("sqlite_sequence").is_none() {
            let root = self.state.database(schema).create_tree(TreeKind::Table)?;
            self.schema_entry(
                schema,
                "table",
                "sqlite_sequence",
                "sqlite_sequence",
                root,
                Some("CREATE TABLE sqlite_sequence(name,seq)"),
            )?;
        }
        self.bump_schema(schema)
    }
    pub(crate) fn create_index(&mut self, stmt: &Stmt, c: &CreateIndex) -> Result<()> {
        let schema = self.index_schema(c)?;
        if c.if_not_exists
            && self
                .state
                .schema(schema)
                .entry(&c.name.name.value)
                .is_some()
        {
            return Ok(());
        }
        let table = self
            .state
            .schema(schema)
            .table(&c.table.value)
            .cloned()
            .ok_or_else(|| error(format!("no such table: {}", c.table.value)))?;
        self.initialize_schema(schema)?;
        let root = self.state.database(schema).create_tree(TreeKind::Index)?;
        let mut index = catalog::index_definition(c, &table, &self.sql, root)?;
        if catalog::schema_format(self.state.database(schema))? < 4 {
            for field in &mut index.spec.fields {
                field.descending = false;
            }
        }
        self.fill_index(&table, &index)?;
        let sql = mica_sql::schema_sql(&self.sql, stmt)?;
        self.schema_entry(schema, "index", &index.name, &table.name, root, Some(&sql))?;
        self.bump_schema(schema)
    }
    pub(crate) fn create_view(&mut self, stmt: &Stmt, c: &CreateView) -> Result<()> {
        let schema = self.create_schema(&c.name, c.temporary)?;
        if c.if_not_exists
            && self
                .state
                .schema(schema)
                .entry(&c.name.name.value)
                .is_some()
        {
            return Ok(());
        }
        self.initialize_schema(schema)?;
        let sql = mica_sql::schema_sql(&self.sql, stmt)?;
        self.schema_entry(
            schema,
            "view",
            &c.name.name.value,
            &c.name.name.value,
            0,
            Some(&sql),
        )?;
        self.bump_schema(schema)
    }
    pub(crate) fn drop_object(
        &mut self,
        object: ObjectKind,
        name: &QualifiedName,
        _if_exists: bool,
    ) -> Result<()> {
        let Some(schema) = self.object_schema(name, object)? else {
            return Ok(());
        };
        let Some(entry) = self
            .state
            .schema(schema)
            .object(&name.name.value, object)
            .cloned()
        else {
            return Ok(());
        };
        if matches!(object, ObjectKind::Table | ObjectKind::Index) && self.state.active_readers != 0
        {
            return Err(crate::Error::new(
                crate::ResultCode::Locked,
                "database table is locked",
            ));
        }
        self.state.ensure_write(schema)?;
        if matches!(object, ObjectKind::Table | ObjectKind::Index) {
            self.clear_statistics(schema, &entry.name, object == ObjectKind::Index)?;
        }
        let target = matches!(object, ObjectKind::Table | ObjectKind::View);
        // sqlite3.c:123965-123974: remove sequence rows before freeing roots.
        if object == ObjectKind::Table && entry.autoincrement() {
            self.drop_sequence(schema, &entry.name)?;
        }
        let mut entries: Vec<_> = self
            .state
            .schema(schema)
            .entries
            .iter()
            .filter(|e| {
                e.rowid == entry.rowid
                    || (target && e.kind == "index" && catalog::same(&e.table, &entry.name))
            })
            .map(|e| (schema, e.clone()))
            .collect();
        if target {
            // sqlite3CodeDropTable / sqlite3TriggerList, sqlite3.c:123956,
            // 150559: tbl_name alone is insufficient for TEMP triggers.
            for owned in Schema::ALL {
                for trigger in &self.state.schema(owned).triggers {
                    if trigger.table_schema == schema
                        && catalog::same(&trigger.definition.table.name.value, &entry.name)
                        && let Some(e) = self
                            .state
                            .schema(owned)
                            .object(&trigger.definition.name.name.value, ObjectKind::Trigger)
                        && !entries
                            .iter()
                            .any(|(s, entry)| *s == owned && entry.rowid == e.rowid)
                    {
                        entries.push((owned, e.clone()));
                    }
                }
            }
        }
        let mut changed = [false; 2];
        for (schema, e) in entries {
            self.state.ensure_write(schema)?;
            if e.root > 1 {
                self.state.database(schema).drop_tree(e.root)?;
            }
            let mut cur = self.state.database(schema).table_cursor(1)?;
            if self
                .state
                .database(schema)
                .seek_rowid(&mut cur, e.rowid, SeekOp::Eq)?
            {
                self.state.database(schema).delete(&mut cur)?;
            }
            changed[schema.slot()] = true;
        }
        for schema in Schema::ALL {
            if changed[schema.slot()] {
                self.bump_schema(schema)?;
            }
        }
        Ok(())
    }
    fn clear_statistics(&mut self, schema: Schema, name: &str, index: bool) -> Result<()> {
        // sqlite3ClearStatTables, sqlite3.c:123913-123933: nested DELETEs use
        // the canonical object name and SQL equality, in the DROP's statement
        // transaction. An unwritable statistics table must abort the DROP.
        for number in 1..=4 {
            let stats = format!("sqlite_stat{number}");
            if !self
                .state
                .schema(schema)
                .entry(&stats)
                .is_some_and(|e| matches!(e.kind.as_str(), "table" | "view"))
            {
                continue;
            }
            self.check_writable(schema, &stats)?;
            let table = self
                .state
                .schema(schema)
                .table(&stats)
                .cloned()
                .ok_or_else(|| error(format!("cannot modify {stats} because it is a view")))?;
            let field = if index { "idx" } else { "tbl" };
            let position = table
                .column_index(field)
                .ok_or_else(|| error(format!("no such column: {field}")))?;
            let column = table.columns.get(position).ok_or_else(crate::corrupt)?;
            for row in self.table_rows(&table)? {
                let value = row.get(position).ok_or_else(crate::corrupt)?;
                if mica_types::ops::compare(
                    value,
                    Some(column.affinity),
                    &Value::text(name),
                    None,
                    column.collation,
                ) == Some(std::cmp::Ordering::Equal)
                {
                    let Some(Value::Integer(rowid)) = row.last() else {
                        return Err(crate::corrupt());
                    };
                    self.delete_row(&table, *rowid)?;
                }
            }
        }
        Ok(())
    }
    fn fill_index(&mut self, table: &catalog::Table, index: &catalog::Index) -> Result<()> {
        // sqlite3RefillIndex, sqlite3.c:124365: fill the sorter before
        // uniqueness checks, so any key/predicate evaluation error wins.
        let mut keys = Vec::new();
        for row in self.table_rows(table)? {
            let Some(key) = self.index_key(table, index, &row)? else {
                continue;
            };
            let Some(Value::Integer(rowid)) = row.last() else {
                return Err(crate::corrupt());
            };
            keys.push((*rowid, key));
        }
        let mut cursor = self
            .state
            .database(index.schema)
            .index_cursor(index.root, &index.spec)?;
        for (rowid, key) in keys {
            if index.unique
                && !key.iter().any(crate::expr::is_null)
                && self
                    .state
                    .database(index.schema)
                    .seek_index(&mut cursor, &key, SeekOp::Eq)?
            {
                return Err(crate::Error::new(
                    crate::ResultCode::Constraint,
                    crate::dml::unique_message(table, index),
                ));
            }
            self.state
                .database(index.schema)
                .index_insert(&mut cursor, &key, rowid)?;
        }
        Ok(())
    }
    pub(crate) fn reindex(&mut self, name: Option<&QualifiedName>, describe: bool) -> Result<()> {
        if let Some(name) = name {
            crate::check_schema(name)?;
            // sqlite3Reindex / sqlite3LocateTable: the implicit schema table
            // has no indexes and therefore reindexes successfully without work.
            if self.schema_table(name).is_some() {
                return Ok(());
            }
            if let Some(schema) = self.object_schema(name, ObjectKind::Table)? {
                self.state.schema(schema).check_write(&name.name.value)?;
            }
            if let Some(schema) = self.object_schema(name, ObjectKind::Index)? {
                self.state.schema(schema).check_read(&name.name.value)?;
            }
        }
        // Never silently rebuild only a subset of a table's indexes.
        for schema in Schema::ALL {
            for e in &self.state.schema(schema).entries {
                if e.kind == "index"
                    && e.unsupported.is_some()
                    && name.is_none_or(|n| {
                        n.schema
                            .as_ref()
                            .is_none_or(|s| catalog::same(&s.value, schema.name()))
                            && (catalog::same(&n.name.value, &e.name)
                                || catalog::same(&n.name.value, &e.table)
                                || mica_types::Collation::from_name(&n.name.value).is_some())
                    })
                {
                    return Err(e.unsupported_error().ok_or_else(crate::corrupt)?);
                }
            }
        }
        // sqlite3.c:126071-126105: collation, then table/view, then index.
        let indexes = if let Some(name) = name {
            if name.schema.is_none()
                && let Some(collation) = mica_types::Collation::from_name(&name.name.value)
            {
                Schema::ALL
                    .into_iter()
                    .flat_map(|s| self.state.schema(s).indexes.iter())
                    .filter(|i| {
                        i.terms.iter().zip(&i.spec.fields).any(|(term, field)| {
                            catalog::column_name(&term.expr).is_some()
                                && field.collation == collation
                        })
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            } else if let Some(schema) = self.object_schema(name, ObjectKind::Table)? {
                self.state.schema(schema).indexes(&name.name.value)
            } else if let Some(schema) = self.object_schema(name, ObjectKind::Index)? {
                self.state
                    .schema(schema)
                    .indexes
                    .iter()
                    .filter(|i| catalog::same(&i.name, &name.name.value))
                    .cloned()
                    .collect()
            } else {
                return Err(error("unable to identify the object to be reindexed"));
            }
        } else {
            Schema::ALL
                .into_iter()
                .flat_map(|s| self.state.schema(s).indexes.iter().cloned())
                .collect()
        };
        for index in &indexes {
            self.check_writable(index.schema, &index.table)?;
        }
        if !describe {
            for index in indexes {
                let table = self
                    .state
                    .schema(index.schema)
                    .table(&index.table)
                    .cloned()
                    .ok_or_else(crate::corrupt)?;
                self.state.ensure_write(index.schema)?;
                self.state.database(index.schema).clear_tree(index.root)?;
                self.fill_index(&table, &index)?;
            }
        }
        Ok(())
    }
    pub(crate) fn initialize_schema(&mut self, schema: Schema) -> Result<()> {
        self.state.ensure_write(schema)?;
        if self.state.database(schema).meta(Meta::SchemaFormat)? == 0 {
            self.state
                .database(schema)
                .set_meta(Meta::SchemaFormat, 4)?;
            self.state
                .database(schema)
                .set_meta(Meta::TextEncoding, 1)?;
        }
        Ok(())
    }
    pub(crate) fn bump_schema(&mut self, schema: Schema) -> Result<()> {
        let version = self.state.database(schema).meta(Meta::SchemaCookie)?;
        self.state
            .database(schema)
            .set_meta(Meta::SchemaCookie, version.wrapping_add(1))
    }
    pub(crate) fn schema_entry(
        &mut self,
        schema: Schema,
        kind: &str,
        name: &str,
        table: &str,
        root: u32,
        sql: Option<&str>,
    ) -> Result<()> {
        let rowid = self
            .state
            .database(schema)
            .max_rowid(1)?
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(crate::corrupt)?;
        let values = [
            Value::text(kind),
            Value::text(name),
            Value::text(table),
            Value::Integer(i64::from(root)),
            sql.map_or(Value::Null, Value::text),
        ];
        let format = catalog::schema_format(self.state.database(schema))?;
        crate::dml::record_size(&values, format)?;
        let mut bytes = Vec::new();
        record::encode(&values, format, &mut bytes);
        let mut cursor = self.state.database(schema).table_cursor(1)?;
        self.state
            .database(schema)
            .table_insert(&mut cursor, rowid, &bytes)
    }
}

/// SQLite's database fixer rejects cross-schema references before resolving a view.
pub(crate) fn validate_schema_select(select: &Select, kind: &str, view: &str) -> Result<()> {
    // sqlite3.c:120148-120184,123580-123583. Walk nested expressions as well as FROM.
    enum Node<'a> {
        Select(&'a Select),
        From(&'a FromItem),
        Expr(&'a Expr),
        Name(&'a QualifiedName),
    }
    let mut pending = vec![Node::Select(select)];
    while let Some(node) = pending.pop() {
        match node {
            Node::Name(n) => {
                if let Some(schema) = &n.schema
                    && !catalog::same(&schema.value, "main")
                {
                    return Err(error(format!(
                        "{kind} {view} cannot reference objects in database {}",
                        schema.value
                    )));
                }
            }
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
                    TableSource::Table(n) => pending.push(Node::Name(n)),
                    TableSource::Subquery(q) => pending.push(Node::Select(q)),
                    TableSource::Group(items) => pending.extend(items.iter().map(Node::From)),
                }
                if let Some(JoinConstraint::On(e)) = &item.constraint {
                    pending.push(Node::Expr(e));
                }
            }
            Node::Expr(e) => {
                match &e.kind {
                    ExprKind::Subquery(q)
                    | ExprKind::Exists(q)
                    | ExprKind::In {
                        set: InSet::Select(q),
                        ..
                    } => pending.push(Node::Select(q)),
                    ExprKind::In {
                        set: InSet::Table(n),
                        ..
                    } => pending.push(Node::Name(n)),
                    _ => {}
                }
                pending.extend(crate::bind::children(e).into_iter().map(Node::Expr));
            }
        }
    }
    Ok(())
}
