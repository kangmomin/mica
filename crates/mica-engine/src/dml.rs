//! Row writes, constraint ordering, and index maintenance.
use crate::{
    catalog::{self, Index, Table},
    error,
    eval::Evaluator,
    expr::is_null,
    query::{Scope, integer_limit, table_fields},
};
use mica_sql::ast::*;
use mica_storage::{btree::SeekOp, record, vfs::Vfs};
use mica_types::{Error, Result, ResultCode, Value, convert, ops};
use std::collections::BTreeSet;

/// Statement registers shared by all trigger invocations of one table.
pub(crate) struct AutoIncrement {
    table: Table,
    sequence: Table,
    rowid: Option<i64>,
    original: Option<i64>,
    maximum: i64,
}

/// Destination of one INSERT source coroutine; row writes retain the caller's
/// conflict policy, counters and statement savepoint.
pub(crate) struct InsertTarget {
    table: Table,
    columns: Vec<usize>,
    upsert: Option<crate::upsert::PreparedUpsert>,
}

pub(crate) fn single_values(source: &InsertSource) -> Option<&[Expr]> {
    // sqlite3Insert, sqlite3.c:132830-132839: a single VALUES row becomes
    // pList, so it is not subject to SELECT's result-set column limit.
    if let InsertSource::Select(q) = source
        && q.compounds.is_empty()
        && let SelectCore::Values(rows) = &q.first
        && rows.len() == 1
    {
        return rows.first().map(Vec::as_slice);
    }
    None
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn register_insert_journal(&mut self, table: &Table, insert: &Insert) {
        if !insert.upsert.is_empty() {
            // G7 guarantees mayAbort for every supported multi-row VALUES.
            // A single row never sets isMultiWrite, even for DO UPDATE:
            // sqlite3.c:132830–132840,132899,152713–152725,87652–87661.
            self.state.statement_multi_write = single_values(&insert.source).is_none();
            self.state.statement_may_abort = true;
            return;
        }
        // sqlite3.c:132899,86980,87652: FULL keeps the transaction only when
        // the compiled program has both multiple writes and aborting checks.
        self.state.statement_multi_write |= match &insert.source {
            InsertSource::DefaultValues => false,
            InsertSource::Select(q) => {
                !q.compounds.is_empty()
                    || !matches!(&q.first, SelectCore::Values(rows) if rows.len() == 1)
            }
        } || !self
            .matching_triggers(table.schema, &table.name, &TriggerEvent::Insert)
            .is_empty();
        let policy = self.trigger_conflict.or(insert.conflict);
        let aborts = |default| policy.unwrap_or(default) == Conflict::Abort;
        // sqlite3Insert passes ipkColumn>=0 as pkChng (sqlite3.c:133437): a
        // supplied rowid gets a uniqueness check (134105-134113) whose ABORT
        // halt marks the program mayAbort (sqlite3HaltConstraint, 125900).
        let rowid_supplied = crate::upsert::rowid_supplied(table, insert);
        self.state.statement_may_abort |= (rowid_supplied && aborts(table.rowid_conflict))
            || table.columns.iter().any(|c| c.not_null.is_some_and(aborts))
            || (!table.checks.is_empty()
                && matches!(policy, None | Some(Conflict::Abort | Conflict::Replace)))
            || self
                .state
                .schema(table.schema)
                .indexes(&table.name)
                .iter()
                .any(|i| i.unique && aborts(i.conflict));
    }
    pub(crate) fn register_autoincrement(&mut self, table: &Table) -> Result<()> {
        if !table.autoincrement
            || self.state.autoincrement.iter().any(|a| {
                a.table.schema == table.schema && catalog::same(&a.table.name, &table.name)
            })
        {
            return Ok(());
        }
        let sequence = self
            .state
            .schema(table.schema)
            .table("sqlite_sequence")
            .filter(|t| t.root > 1 && t.columns.len() == 2)
            .cloned()
            .ok_or_else(crate::corrupt)?;
        self.state.autoincrement.push(AutoIncrement {
            table: table.clone(),
            sequence,
            rowid: None,
            original: None,
            maximum: 0,
        });
        Ok(())
    }
    pub(crate) fn autoincrement_begin(&mut self) -> Result<()> {
        // sqlite3AutoincrementBegin, sqlite3.c:132546-132595: snapshot before
        // any trigger runs. OP_AddImm coerces seq to an integer; first name wins.
        let mut registers = std::mem::take(&mut self.state.autoincrement);
        for a in &mut registers {
            for (id, row) in
                catalog::read_records(self.state.database(a.table.schema), a.sequence.root)?
            {
                if row.first() == Some(&Value::text(&a.table.name)) {
                    a.rowid = Some(id);
                    a.maximum = row.get(1).map_or(0, convert::to_integer);
                    a.original = Some(a.maximum);
                    break;
                }
            }
        }
        self.state.autoincrement = registers;
        Ok(())
    }
    pub(crate) fn autoincrement_end(&mut self) -> Result<()> {
        // sqlite3AutoincrementEnd, sqlite3.c:132628-132653: only a successful
        // statement reaches this epilogue, including a zero-row INSERT. FAIL
        // retains prior table writes but does not run the sequence epilogue.
        for a in std::mem::take(&mut self.state.autoincrement)
            .into_iter()
            .rev()
        {
            if a.original.is_some_and(|n| a.maximum <= n) {
                continue;
            }
            self.state.ensure_write(a.table.schema)?;
            let rowid = a.rowid.map_or_else(|| self.next_rowid(&a.sequence), Ok)?;
            let row = [
                Value::text(&a.table.name),
                Value::Integer(a.maximum),
                Value::Integer(rowid),
            ];
            self.write_row(&a.sequence, rowid, &row)?;
        }
        Ok(())
    }
    pub(crate) fn drop_sequence(&mut self, schema: catalog::Schema, name: &str) -> Result<()> {
        let Some(table) = self.state.schema(schema).table("sqlite_sequence").cloned() else {
            return Ok(());
        };
        for (id, row) in catalog::read_records(self.state.database(schema), table.root)? {
            if row.first() == Some(&Value::text(name)) {
                let mut cursor = self.state.database(schema).table_cursor(table.root)?;
                if self
                    .state
                    .database(schema)
                    .seek_rowid(&mut cursor, id, SeekOp::Eq)?
                {
                    self.state.database(schema).delete(&mut cursor)?;
                }
            }
        }
        Ok(())
    }
    pub(crate) fn insert(&mut self, insert: &Insert) -> Result<()> {
        let event = TriggerEvent::Insert;
        let table = self.writable_table(&insert.table, &event)?;
        if table.root != 0 {
            self.state.ensure_write(table.schema)?;
        }
        let targets: Vec<_> = if insert.columns.is_empty() {
            (0..table.columns.len()).collect()
        } else {
            insert
                .columns
                .iter()
                .map(|n| {
                    table
                        .target(&n.value)
                        .ok_or_else(|| error("unknown insert column"))
                })
                .collect::<Result<_>>()?
        };
        let upsert = self.prepare_upsert_row(&table, insert)?;
        let target = InsertTarget {
            upsert,
            table,
            columns: targets,
        };
        if let Some(row) = single_values(&insert.source) {
            let values = row
                .iter()
                .map(|e| self.expr(e, &[], None))
                .collect::<Result<_>>()?;
            return self.insert_row(&target, values);
        }
        match &insert.source {
            InsertSource::DefaultValues => self.insert_row(&target, Vec::new()),
            InsertSource::Select(q) => {
                // sqlite3Insert / readsTable, sqlite3.c:133034-133040:
                // materialize only for INSERT triggers or a source reading its
                // destination (including nested subqueries and expanded views).
                let previous = std::mem::take(&mut self.read_tables);
                let description = self.query(q, &[], true);
                let reads_target = self
                    .read_tables
                    .contains(&(target.table.schema, target.table.root));
                self.read_tables = previous;
                description?;
                let triggered = !self
                    .matching_triggers(target.table.schema, &target.table.name, &event)
                    .is_empty();
                if triggered || reads_target {
                    for values in self.query(q, &[], false)?.rows {
                        self.insert_row(&target, values)?;
                    }
                    Ok(())
                } else {
                    self.query_to_insert(q, &target)
                }
            }
        }
    }
    pub(crate) fn insert_row(&mut self, target: &InsertTarget, values: Vec<Value>) -> Result<()> {
        let table = &target.table;
        let event = TriggerEvent::Insert;
        let mut row = self.default_row(table)?;
        let mut explicit_rowid = Value::Null;
        for (i, value) in target.columns.iter().zip(values) {
            // sqlite3Insert, sqlite3.c:132960-132990: each rowid/IPK
            // target overwrites ipkColumn, including an explicit NULL.
            if *i == table.columns.len() || Some(*i) == table.rowid_alias {
                explicit_rowid = value.clone();
            }
            if *i != table.columns.len() {
                row[*i] = value;
            }
        }
        if table.root == 0 {
            row.push(Value::Null);
            self.fire_triggers(table, &event, TriggerTime::InsteadOf, None, Some(&row))?;
            return Ok(());
        }
        let supplied = if is_null(&explicit_rowid) {
            None
        } else {
            Some(integer_limit(explicit_rowid)?)
        };
        // sqlite3.c:133317-133362: BEFORE sees -1 for an unallocated rowid;
        // allocate after BEFORE, since it may insert into the same table.
        let before_id = supplied.unwrap_or(-1);
        if let Some(i) = table.rowid_alias {
            row[i] = Value::Integer(before_id);
        }
        if target.upsert.is_none() {
            self.affinity(table, &mut row);
        }
        row.push(Value::Integer(before_id));
        if !self.fire_triggers(table, &event, TriggerTime::Before, None, Some(&row))? {
            return Ok(());
        }
        let rowid = supplied.map_or_else(|| self.next_rowid(table), Ok)?;
        // autoIncStep, sqlite3.c:132607-132610,133409: consume the candidate
        // before constraint checks, so OR IGNORE still advances the counter.
        if let Some(a) =
            self.state.autoincrement.iter_mut().find(|a| {
                a.table.schema == table.schema && catalog::same(&a.table.name, &table.name)
            })
        {
            a.maximum = a.maximum.max(rowid);
        }
        if let Some(i) = table.rowid_alias {
            row[i] = Value::Integer(rowid);
        }
        row[table.columns.len()] = Value::Integer(rowid);
        if let Some(upsert) = &target.upsert {
            if !self.upsert_candidate(table, &mut row, upsert)? {
                return Ok(());
            }
        } else if !self.constraints(table, &mut row, None, self.trigger_conflict)? {
            return Ok(());
        }
        self.write_row(table, rowid, &row)?;
        self.change_count = self.change_count.saturating_add(1);
        self.state.last_insert_rowid = rowid;
        self.fire_triggers(table, &event, TriggerTime::After, None, Some(&row))?;
        Ok(())
    }
    pub(crate) fn update(&mut self, update: &Update) -> Result<()> {
        let event = crate::trigger::update_event(update);
        let table = self.writable_table(&update.table, &event)?;
        if table.root != 0 {
            self.state.ensure_write(table.schema)?;
        }
        let fields = table_fields(&table, update.alias.as_ref().map(|n| n.value.as_str()));
        let mut selected = Vec::new();
        // sqlite3.c:152504: collect the input before writes and trigger programs.
        for row in self.dml_rows(
            &table,
            &update.table,
            update.alias.as_ref(),
            update.indexed.as_ref(),
            update.where_clause.as_ref(),
        )? {
            let scopes = [Scope {
                fields: &fields,
                values: &row,
            }];
            if let Some(e) = &update.where_clause
                && ops::truth(&self.predicate_expr(e, &scopes, None)?) != Some(true)
            {
                continue;
            }
            selected.push(row);
        }
        for snapshot in selected {
            let (old_id, old_row) = if table.root == 0 {
                (0, snapshot)
            } else {
                let Some(Value::Integer(id)) = snapshot.last() else {
                    return Err(crate::corrupt());
                };
                let Some(row) = self.read_row(&table, *id)? else {
                    continue;
                };
                (*id, row)
            };
            let scopes = [Scope {
                fields: &fields,
                values: &old_row,
            }];
            let mut row = old_row.clone();
            let mut new_id = Value::Integer(old_id);
            let mut assigned = BTreeSet::new();
            for assignment in &update.assignments {
                let name = assignment.columns.first().ok_or_else(crate::corrupt)?;
                let i = table.target(&name.value).ok_or_else(crate::corrupt)?;
                let value = self.expr(&assignment.value, &scopes, None)?;
                if i == table.columns.len() || Some(i) == table.rowid_alias {
                    new_id = value.clone();
                }
                row[i] = value;
                assigned.insert(i);
            }
            // sqlite3.c:152983-152985: UPDATE applies affinity even for a view.
            self.affinity(&table, &mut row);
            if table.root == 0 {
                self.fire_triggers(
                    &table,
                    &event,
                    TriggerTime::InsteadOf,
                    Some(&old_row),
                    Some(&row),
                )?;
                continue;
            }
            let rowid = integer_limit(new_id)?;
            row[table.columns.len()] = Value::Integer(rowid);
            if let Some(i) = table.rowid_alias {
                row[i] = Value::Integer(rowid);
            }
            if !self.fire_triggers(
                &table,
                &event,
                TriggerTime::Before,
                Some(&old_row),
                Some(&row),
            )? {
                continue;
            }
            let Some(current) = self.read_row(&table, old_id)? else {
                continue;
            };
            // sqlite3.c:153001-153037: re-read columns not assigned by this UPDATE.
            for (i, value) in row.iter_mut().take(table.columns.len()).enumerate() {
                if !assigned.contains(&i) && table.rowid_alias != Some(i) {
                    *value = current.get(i).cloned().ok_or_else(crate::corrupt)?;
                }
            }
            if !self.constraints(&table, &mut row, Some(old_id), self.trigger_conflict)? {
                continue;
            }
            if rowid == old_id {
                self.rewrite_row(&table, rowid, &row)?;
            } else {
                self.delete_row(&table, old_id)?;
                self.write_row(&table, rowid, &row)?;
            }
            self.change_count = self.change_count.saturating_add(1);
            self.fire_triggers(
                &table,
                &event,
                TriggerTime::After,
                Some(&old_row),
                Some(&row),
            )?;
        }
        Ok(())
    }
    pub(crate) fn delete(&mut self, delete: &Delete) -> Result<()> {
        let event = TriggerEvent::Delete;
        let table = self.writable_table(&delete.table, &event)?;
        if table.root != 0 {
            self.state.ensure_write(table.schema)?;
        }
        let fields = table_fields(&table, delete.alias.as_ref().map(|n| n.value.as_str()));
        let mut selected = Vec::new();
        for row in self.dml_rows(
            &table,
            &delete.table,
            delete.alias.as_ref(),
            delete.indexed.as_ref(),
            delete.where_clause.as_ref(),
        )? {
            let scopes = [Scope {
                fields: &fields,
                values: &row,
            }];
            if let Some(e) = &delete.where_clause
                && ops::truth(&self.predicate_expr(e, &scopes, None)?) != Some(true)
            {
                continue;
            }
            selected.push(row);
        }
        for snapshot in selected {
            if table.root == 0 {
                self.fire_triggers(
                    &table,
                    &event,
                    TriggerTime::InsteadOf,
                    Some(&snapshot),
                    None,
                )?;
                continue;
            }
            let Some(Value::Integer(id)) = snapshot.last() else {
                return Err(crate::corrupt());
            };
            let Some(row) = self.read_row(&table, *id)? else {
                continue;
            };
            if !self.fire_triggers(&table, &event, TriggerTime::Before, Some(&row), None)?
                || self.read_row(&table, *id)?.is_none()
            {
                continue;
            }
            self.delete_row(&table, *id)?;
            self.change_count = self.change_count.saturating_add(1);
            self.fire_triggers(&table, &event, TriggerTime::After, Some(&row), None)?;
        }
        Ok(())
    }
    fn dml_rows(
        &mut self,
        table: &Table,
        name: &QualifiedName,
        alias: Option<&Name>,
        indexed: Option<&Indexed>,
        predicate: Option<&Expr>,
    ) -> Result<Vec<Vec<Value>>> {
        if table.root != 0 {
            if let Some(predicate) = predicate {
                let item = FromItem {
                    source: TableSource::Table(name.clone()),
                    alias: alias.cloned(),
                    indexed: indexed.cloned(),
                    join: None,
                    constraint: None,
                    span: Span::default(),
                };
                self.validate_index_directive(&item)?;
                let fields = table_fields(table, alias.map(|n| n.value.as_str()));
                let scopes = [Scope {
                    fields: &fields,
                    values: &[],
                }];
                // sqlite3WhereBegin in sqlite3DeleteFrom/sqlite3Update
                // (sqlite3.c:127339,152750) chooses the same probes as SELECT.
                // join_candidates returns ascending rowids; retain the full WHERE
                // and two-pass snapshot loop for trigger order/Halloween protection.
                if let Some(rows) = self.join_candidates(
                    &item,
                    0..fields.len(),
                    std::slice::from_ref(predicate),
                    &scopes,
                )? {
                    return Ok(rows);
                }
            }
            return self.table_rows(table);
        }
        let mut rows = self.table_source(name, None, &[], false)?.rows;
        for row in &mut rows {
            row.push(Value::Null);
        }
        Ok(rows)
    }
    pub(crate) fn read_row(&mut self, t: &Table, rowid: i64) -> Result<Option<Vec<Value>>> {
        let mut c = self.state.database(t.schema).table_cursor(t.root)?;
        if !self
            .state
            .database(t.schema)
            .seek_rowid(&mut c, rowid, SeekOp::Eq)?
        {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        self.state.database(t.schema).payload(&mut c, &mut bytes)?;
        t.record_values(rowid, catalog::decode_record(&bytes)?)
            .map(Some)
    }
    fn default_row(&mut self, t: &Table) -> Result<Vec<Value>> {
        let sql = std::mem::replace(&mut self.sql, t.sql.clone());
        let result = t
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                // sqlite3Insert, sqlite3.c:133251-133278: an omitted IPK
                // receives a new rowid; its DEFAULT is never evaluated.
                if t.rowid_alias == Some(i) {
                    return Ok(Value::Null);
                }
                c.default
                    .as_ref()
                    .map_or(Ok(Value::Null), |e| self.expr(e, &[], None))
            })
            .collect();
        self.sql = sql;
        result
    }
    pub(crate) fn affinity(&self, t: &Table, row: &mut [Value]) {
        for (value, column) in row.iter_mut().zip(&t.columns) {
            *value = convert::apply_affinity(value, column.affinity);
        }
    }
    fn next_rowid(&mut self, t: &Table) -> Result<i64> {
        if t.autoincrement {
            let maximum = self
                .state
                .autoincrement
                .iter()
                .find(|a| a.table.schema == t.schema && catalog::same(&a.table.name, &t.name))
                .ok_or_else(crate::corrupt)?
                .maximum;
            return self
                .state
                .database(t.schema)
                .max_rowid(t.root)?
                .unwrap_or(0)
                .max(maximum)
                .checked_add(1)
                .ok_or_else(|| {
                    // sqlite3VdbeHalt, sqlite3.c:87652-87662.
                    if !self.state.statement_multi_write || !self.state.statement_may_abort {
                        self.state.failure_conflict = Conflict::Rollback;
                    }
                    Error::new(ResultCode::Full, "database or disk is full")
                });
        }
        match self.state.database(t.schema).max_rowid(t.root)? {
            None => Ok(1),
            Some(n) if n < i64::MAX => Ok(n + 1),
            Some(_) => {
                // OP_NewRowid (sqlite3.c:98044): at MAX choose an unused positive key.
                // No entropy source is exposed by Vfs; the choice of unused key is unspecified.
                let mut c = self.state.database(t.schema).table_cursor(t.root)?;
                for n in 1..=1_000_000 {
                    if !self
                        .state
                        .database(t.schema)
                        .seek_rowid(&mut c, n, SeekOp::Eq)?
                    {
                        return Ok(n);
                    }
                }
                Err(Error::new(ResultCode::Full, "database or disk is full"))
            }
        }
    }
    fn constraints(
        &mut self,
        t: &Table,
        row: &mut [Value],
        old: Option<i64>,
        override_conflict: Option<Conflict>,
    ) -> Result<bool> {
        if !self.row_constraints(t, row, override_conflict, None, false)? {
            return Ok(false);
        }
        self.unique_constraints(t, row, old, override_conflict)
    }
    /// The common NOT NULL/CHECK primitive. Ordinary DML passes the full mask
    /// and retains its existing affinity timing and constraint order.
    pub(crate) fn row_constraints(
        &mut self,
        t: &Table,
        row: &mut [Value],
        override_conflict: Option<Conflict>,
        assigned: Option<&BTreeSet<usize>>,
        upsert_insert: bool,
    ) -> Result<bool> {
        // sqlite3.c:133759 sqlite3GenerateConstraintChecks: NOT NULL, CHECK,
        // rowid, then unique indexes. Constraint checks precede any row mutation.
        for (i, col) in t.columns.iter().enumerate() {
            if assigned.is_some_and(|set| !set.contains(&i))
                || (upsert_insert && t.rowid_alias == Some(i))
            {
                continue;
            }
            if let Some(conflict) = col.not_null
                && is_null(&row[i])
            {
                let action = override_conflict.unwrap_or(conflict);
                if action == Conflict::Replace
                    && let Some(default) = &col.default
                {
                    row[i] = convert::apply_affinity(&self.expr(default, &[], None)?, col.affinity);
                    if !is_null(&row[i]) {
                        continue;
                    }
                }
                return self.violation(
                    action,
                    format!("NOT NULL constraint failed: {}.{}", t.name, col.name),
                );
            }
        }
        // OP_Affinity before CHECK, but after NOT NULL (133943–133946).
        if upsert_insert && !t.checks.is_empty() {
            self.affinity(t, row);
        }
        let fields = table_fields(t, None);
        for (expr, name) in &t.checks {
            if let Some(assigned) = assigned
                && !crate::upsert::references_updated(expr, t, assigned)?
            {
                continue;
            }
            if ops::truth(&self.with_date_time_context(
                mica_types::datetime::DateTimeContext::Check,
                |eval| {
                    eval.predicate_expr(
                        expr,
                        &[Scope {
                            fields: &fields,
                            values: row,
                        }],
                        None,
                    )
                },
            )?) == Some(false)
            {
                let action = override_conflict.unwrap_or(Conflict::Abort);
                return self.violation(
                    if action == Conflict::Replace {
                        Conflict::Abort
                    } else {
                        action
                    },
                    format!("CHECK constraint failed: {name}"),
                );
            }
        }
        Ok(true)
    }
    fn unique_constraints(
        &mut self,
        t: &Table,
        row: &[Value],
        old: Option<i64>,
        override_conflict: Option<Conflict>,
    ) -> Result<bool> {
        let rowid = row
            .last()
            .and_then(|v| {
                if let Value::Integer(i) = v {
                    Some(*i)
                } else {
                    None
                }
            })
            .ok_or_else(crate::corrupt)?;
        let mut replace = BTreeSet::new();
        let mut replaced = false;
        let mut cursor = self.state.database(t.schema).table_cursor(t.root)?;
        if old != Some(rowid)
            && self
                .state
                .database(t.schema)
                .seek_rowid(&mut cursor, rowid, SeekOp::Eq)?
        {
            let action = override_conflict.unwrap_or(t.rowid_conflict);
            if action == Conflict::Replace {
                if self.state.recursive_triggers {
                    self.replace_delete(t, rowid)?;
                    replaced = true;
                } else {
                    replace.insert(rowid);
                }
            } else {
                let col = t
                    .rowid_alias
                    .map_or("rowid", |i| t.columns[i].name.as_str());
                return self.violation(
                    action,
                    format!("UNIQUE constraint failed: {}.{col}", t.name),
                );
            }
        }
        // sqlite3GenerateConstraintChecks, sqlite3.c:133989: statement OR
        // changes the action, never the declaration-time index check order.
        let indexes = self.state.schema(t.schema).constraint_indexes(&t.name);
        for index in indexes.iter().filter(|i| i.unique) {
            let Some(key) = self.index_key(t, index, row)? else {
                continue;
            };
            if key.iter().any(is_null) {
                continue;
            }
            let mut c = self
                .state
                .database(t.schema)
                .index_cursor(index.root, &index.spec)?;
            let mut valid = self
                .state
                .database(t.schema)
                .seek_index(&mut c, &key, SeekOp::Eq)?;
            let mut victims = Vec::new();
            while valid {
                let mut actual = Vec::new();
                self.state
                    .database(t.schema)
                    .index_key(&mut c, &mut actual)?;
                if index.spec.compare_prefix(&key, &actual) != std::cmp::Ordering::Equal {
                    break;
                }
                let conflicting = self.state.database(t.schema).rowid(&mut c)?;
                if old != Some(conflicting) {
                    let action = override_conflict.unwrap_or(index.conflict);
                    if action == Conflict::Replace {
                        if self.state.recursive_triggers {
                            victims.push(conflicting);
                        } else {
                            replace.insert(conflicting);
                        }
                    } else {
                        return self.violation(action, unique_message(t, index));
                    }
                }
                valid = self.state.database(t.schema).next(&mut c)?;
            }
            for id in victims {
                // Delete in constraint-check order, not sorted rowid order.
                self.replace_delete(t, id)?;
                replaced = true;
            }
        }
        for id in replace {
            self.delete_row(t, id)?;
        }
        if replaced {
            // sqlite3GenerateConstraintChecks rechecks after DELETE programs;
            // a trigger may restore a conflicting key. Rechecking with ABORT
            // cannot invoke another REPLACE/delete cycle.
            return self.unique_constraints(t, row, old, Some(Conflict::Abort));
        }
        Ok(true)
    }
    fn replace_delete(&mut self, table: &Table, rowid: i64) -> Result<()> {
        // sqlite3GenerateConstraintChecks / sqlite3GenerateRowDelete,
        // sqlite3.c:134179-134219: implicit REPLACE deletes fire DELETE
        // programs only with recursive_triggers; they do not increment changes.
        let Some(row) = self.read_row(table, rowid)? else {
            return Ok(());
        };
        let event = TriggerEvent::Delete;
        if self.fire_triggers(table, &event, TriggerTime::Before, Some(&row), None)?
            && self.read_row(table, rowid)?.is_some()
        {
            self.delete_row(table, rowid)?;
            self.fire_triggers(table, &event, TriggerTime::After, Some(&row), None)?;
        }
        Ok(())
    }
    pub(crate) fn violation(&mut self, conflict: Conflict, message: String) -> Result<bool> {
        if conflict == Conflict::Ignore {
            return Ok(false);
        }
        self.state.failure_conflict = if conflict == Conflict::Replace {
            Conflict::Abort
        } else {
            conflict
        };
        Err(Error::new(ResultCode::Constraint, message))
    }
    pub(crate) fn index_key(
        &mut self,
        t: &Table,
        index: &Index,
        row: &[Value],
    ) -> Result<Option<Vec<Value>>> {
        let fields = table_fields(t, None);
        let scopes = [Scope {
            fields: &fields,
            values: row,
        }];
        let sql = std::mem::replace(&mut self.sql, index.sql.clone());
        let previous_context = std::mem::replace(
            &mut self.date_time_context,
            mica_types::datetime::DateTimeContext::Index,
        );
        let result = (|| {
            if let Some(predicate) = &index.predicate
                && ops::truth(&self.predicate_expr(predicate, &scopes, None)?) != Some(true)
            {
                return Ok(None);
            }
            let key = index
                .terms
                .iter()
                .map(|term| self.expr(&term.expr, &scopes, None))
                .collect::<Result<Vec<_>>>()?;
            let rowid = row.last().ok_or_else(crate::corrupt)?;
            record_size(
                key.iter().chain(std::iter::once(rowid)),
                catalog::schema_format(self.state.database(index.schema))?,
            )?;
            Ok(Some(key))
        })();
        self.date_time_context = previous_context;
        self.sql = sql;
        result
    }
    /// The table record of `row` (the rowid alias stored as NULL).
    fn encode_row(&mut self, t: &Table, row: &[Value]) -> Result<Vec<u8>> {
        let mut stored = row
            .get(..t.columns.len())
            .ok_or_else(crate::corrupt)?
            .to_vec();
        if let Some(i) = t.rowid_alias {
            stored[i] = Value::Null;
        }
        let format = catalog::schema_format(self.state.database(t.schema))?;
        let size = record_size(&stored, format)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| Error::new(ResultCode::NoMem, "out of memory"))?;
        record::encode(&stored, format, &mut bytes);
        Ok(bytes)
    }
    pub(crate) fn write_row(&mut self, t: &Table, rowid: i64, row: &[Value]) -> Result<()> {
        let bytes = self.encode_row(t, row)?;
        let mut c = self.state.database(t.schema).table_cursor(t.root)?;
        self.state
            .database(t.schema)
            .table_insert(&mut c, rowid, &bytes)?;
        for index in self.state.schema(t.schema).indexes(&t.name) {
            if let Some(key) = self.index_key(t, &index, row)? {
                let mut cursor = self
                    .state
                    .database(t.schema)
                    .index_cursor(index.root, &index.spec)?;
                self.state
                    .database(t.schema)
                    .index_insert(&mut cursor, &key, rowid)?;
            }
        }
        Ok(())
    }
    /// `delete_row` + `write_row` for an UPDATE that keeps the rowid, except that an index entry
    /// that stays identical — the same key values bit for bit (`Value`'s structural equality)
    /// and the same partial-index membership — is left in place, so an UPDATE of unindexed
    /// columns rewrites no index (SQLite skips the indexes on unassigned columns,
    /// sqlite3.c:152574-152596). What `delete_row` + `write_row` evaluate is evaluated in the
    /// same order (old keys, new record size, new keys), all before the first write; any error
    /// rolls the statement back (statement.rs), so writes made before it were never visible.
    pub(crate) fn rewrite_row(&mut self, t: &Table, rowid: i64, row: &[Value]) -> Result<()> {
        self.rewrite_row_masked(t, rowid, row, None)
    }
    /// UPSERT's assigned-column mask applies to both checks and maintenance.
    /// A full mask retains ordinary UPDATE's previous evaluation and write order.
    pub(crate) fn rewrite_row_masked(
        &mut self,
        t: &Table,
        rowid: i64,
        row: &[Value],
        assigned: Option<&BTreeSet<usize>>,
    ) -> Result<()> {
        let mut c = self.state.database(t.schema).table_cursor(t.root)?;
        if !self
            .state
            .database(t.schema)
            .seek_rowid(&mut c, rowid, SeekOp::Eq)?
        {
            return self.write_row(t, rowid, row);
        }
        let mut bytes = Vec::new();
        self.state.database(t.schema).payload(&mut c, &mut bytes)?;
        let old = t.record_values(rowid, catalog::decode_record(&bytes)?)?;
        let indexes = self.state.schema(t.schema).indexes(&t.name);
        let indexes = if let Some(assigned) = assigned {
            indexes
                .into_iter()
                .filter_map(
                    |index| match crate::upsert::index_updated(t, &index, assigned) {
                        Ok(true) => Some(Ok(index)),
                        Ok(false) => None,
                        Err(e) => Some(Err(e)),
                    },
                )
                .collect::<Result<Vec<_>>>()?
        } else {
            indexes
        };
        let mut old_keys = Vec::new();
        for index in &indexes {
            old_keys.push(self.index_key(t, index, &old)?);
        }
        let record = self.encode_row(t, row)?;
        let mut new_keys = Vec::new();
        for index in &indexes {
            new_keys.push(self.index_key(t, index, row)?);
        }
        for ((index, old), new) in indexes.iter().zip(&old_keys).zip(&new_keys) {
            if let Some(key) = old.as_ref().filter(|_| old != new) {
                let mut cur = self
                    .state
                    .database(t.schema)
                    .index_cursor(index.root, &index.spec)?;
                // As in delete_row: a missing entry is CORRUPT (OP_IdxDelete, sqlite3.c:99084).
                if !self
                    .state
                    .database(t.schema)
                    .seek_index_entry(&mut cur, key, rowid)?
                {
                    return Err(crate::corrupt());
                }
                self.state.database(t.schema).delete(&mut cur)?;
            }
        }
        self.state.database(t.schema).delete(&mut c)?;
        let mut c = self.state.database(t.schema).table_cursor(t.root)?;
        self.state
            .database(t.schema)
            .table_insert(&mut c, rowid, &record)?;
        for ((index, old), new) in indexes.iter().zip(&old_keys).zip(&new_keys) {
            if let Some(key) = new.as_ref().filter(|_| old != new) {
                let mut cursor = self
                    .state
                    .database(t.schema)
                    .index_cursor(index.root, &index.spec)?;
                self.state
                    .database(t.schema)
                    .index_insert(&mut cursor, key, rowid)?;
            }
        }
        Ok(())
    }
    pub(crate) fn delete_row(&mut self, t: &Table, rowid: i64) -> Result<()> {
        let mut c = self.state.database(t.schema).table_cursor(t.root)?;
        if !self
            .state
            .database(t.schema)
            .seek_rowid(&mut c, rowid, SeekOp::Eq)?
        {
            return Ok(());
        }
        let mut bytes = Vec::new();
        self.state.database(t.schema).payload(&mut c, &mut bytes)?;
        let row = t.record_values(rowid, catalog::decode_record(&bytes)?)?;
        for index in self.state.schema(t.schema).indexes(&t.name) {
            if let Some(key) = self.index_key(t, &index, &row)? {
                let mut cur = self
                    .state
                    .database(t.schema)
                    .index_cursor(index.root, &index.spec)?;
                // OP_IdxDelete, sqlite3.c:99059-99090, seeks the whole entry; 127738-127741 sets
                // its P5, so a missing entry is CORRUPT (99084). index_key already skipped rows
                // excluded by a partial-index predicate.
                if !self
                    .state
                    .database(t.schema)
                    .seek_index_entry(&mut cur, &key, rowid)?
                {
                    return Err(crate::corrupt());
                }
                self.state.database(t.schema).delete(&mut cur)?;
            }
        }
        self.state.database(t.schema).delete(&mut c)
    }
}
pub(crate) fn unique_message(t: &Table, index: &Index) -> String {
    let names: Option<Vec<_>> = index
        .terms
        .iter()
        .map(|term| catalog::column_name(&term.expr).map(|n| format!("{}.{n}", t.name)))
        .collect();
    match names {
        Some(names) => format!("UNIQUE constraint failed: {}", names.join(", ")),
        None => format!("UNIQUE constraint failed: index '{}'", index.name),
    }
}

/// OP_MakeRecord (sqlite3.c:96045-96166): check payload plus serial types and
/// the self-sized header before encoding. Bytes includes every zeroblob byte.
pub(crate) fn record_size<'a>(
    values: impl IntoIterator<Item = &'a Value>,
    format: u32,
) -> Result<usize> {
    let fields = values.into_iter().map(|value| match value {
        Value::Null => (0, 0),
        Value::Real(n) if n.is_nan() => (0, 0),
        Value::Integer(n) if format >= 4 && matches!(n, 0 | 1) => (8 + *n as u64, 0),
        Value::Integer(n) => {
            let mut serial = (6, 8);
            for (code, width) in [(1, 1), (2, 2), (3, 3), (4, 4), (5, 6)] {
                let bits = width * 8 - 1;
                if *n >= -(1i64 << bits) && *n < (1i64 << bits) {
                    serial = (code, width);
                    break;
                }
            }
            serial
        }
        Value::Real(_) => (7, 8),
        Value::Text(bytes) | Value::Blob(bytes) => {
            let length = bytes.len() as u64;
            (
                length
                    .saturating_mul(2)
                    .saturating_add(if matches!(value, Value::Text(_)) {
                        13
                    } else {
                        12
                    }),
                length,
            )
        }
    });
    record_field_size(fields)
}
fn record_field_size(fields: impl IntoIterator<Item = (u64, u64)>) -> Result<usize> {
    let too_big = || Error::new(ResultCode::TooBig, "string or blob too big");
    let varint = |n: u64| {
        if n > 0x00ff_ffff_ffff_ffff {
            9
        } else {
            u64::from((64 - n.leading_zeros()).max(1).div_ceil(7))
        }
    };
    let (mut types, mut body) = (0u64, 0u64);
    for (serial, length) in fields {
        types = types.checked_add(varint(serial)).ok_or_else(too_big)?;
        body = body
            .checked_add(length)
            .filter(|n| *n <= 1_000_000_000)
            .ok_or_else(too_big)?;
    }
    let mut header = types.checked_add(1).ok_or_else(too_big)?;
    loop {
        let next = types.checked_add(varint(header)).ok_or_else(too_big)?;
        if next == header {
            break;
        }
        header = next;
    }
    body.checked_add(header)
        .filter(|n| *n <= 1_000_000_000)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(too_big)
}

#[cfg(test)]
mod record_limit_tests {
    use super::*;

    #[test]
    fn record_header_and_integer_width_boundaries() {
        // Independently compare the preflight with the unchanged storage codec.
        let values = [
            Value::Null,
            Value::Integer(i64::MIN),
            Value::Integer(-129),
            Value::Integer(-128),
            Value::Integer(0),
            Value::Integer(1),
            Value::Integer(128),
            Value::Integer(32768),
            Value::Integer(8388608),
            Value::Integer(2147483648),
            Value::Integer(140737488355328),
            Value::Real(1.5),
            Value::Real(f64::NAN),
            Value::text("hello"),
            Value::blob(&[0; 58]),
        ];
        for format in 1..=4 {
            for count in [0, 1, 126, 127, 128, 16382, 16383] {
                let values = values
                    .iter()
                    .cycle()
                    .take(count)
                    .cloned()
                    .collect::<Vec<_>>();
                let mut encoded = Vec::new();
                record::encode(&values, format, &mut encoded);
                assert_eq!(record_size(&values, format).unwrap(), encoded.len());
            }
        }
    }
    #[test]
    fn exact_length_limit_includes_header_and_zero_tail() {
        // O2: one BLOB has a five-byte serial type and one-byte header size.
        // 999999994 payload bytes fit; the next byte returns SQLITE_TOOBIG.
        for (length, fits) in [
            (999_999_994u64, true),
            (999_999_995, false),
            (1_000_000_000, false),
            (u64::MAX, false),
        ] {
            let serial = length.saturating_mul(2).saturating_add(12);
            let result = record_field_size([(serial, length)]);
            assert_eq!(result.is_ok(), fits);
            if fits {
                assert_eq!(result.unwrap(), 1_000_000_000);
            }
        }
        // Index rowid contributes its own serial type, even for the 0/1 constants.
        assert!(record_field_size([(1_999_999_998, 999_999_993), (9, 0)]).is_ok());
        assert_eq!(
            record_field_size([(2_000_000_000, 999_999_994), (9, 0)])
                .unwrap_err()
                .code,
            ResultCode::TooBig
        );
    }
}
