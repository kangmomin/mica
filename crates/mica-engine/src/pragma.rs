//! PRAGMAs read the same catalog and pager state used by ordinary statements.
use crate::{
    catalog::{self, Schema},
    check_schema,
    eval::Evaluator,
    query::{Field, Relation},
};
use mica_sql::ast::*;
use mica_storage::{btree::Meta, vfs::Vfs};
use mica_types::{Result, Value};

#[path = "integrity.rs"]
mod integrity;

/// sqlite3Pragma zRight (sqlite3.c:138131-138134) is token text, not an
/// evaluated SQL expression. The grammar's plus form discards the plus sign.
fn argument_text(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Identifier(names) => names.last().map_or_else(String::new, |n| n.value.clone()),
        ExprKind::Literal(Literal::String(s) | Literal::Number(s)) => s.clone(),
        ExprKind::Unary {
            op: UnaryOp::Minus,
            expr,
        } => format!("-{}", argument_text(expr)),
        ExprKind::Unary {
            op: UnaryOp::Plus,
            expr,
        } => argument_text(expr),
        _ => String::new(),
    }
}

impl<V: Vfs> crate::ConnectionState<V> {
    /// These flag setters take effect at preparation, not OP_Expire execution
    /// (sqlite3.c:138823–138861). Re-description on step/reset must not replay them.
    pub(crate) fn prepare_upsert_flags(&mut self, pragma: &Pragma) {
        let flag = match pragma.name.name.value.to_ascii_lowercase().as_str() {
            "ignore_check_constraints" => &mut self.upsert_ignore_checks,
            "count_changes" => &mut self.upsert_count_changes,
            _ => return,
        };
        let Some(value) = &pragma.value else {
            return;
        };
        *flag = get_boolean(&argument_text(value));
    }
}

/// sqlite3GetInt32 / sqlite3Atoi, sqlite3.c:35467-35530. Leading zeroes do
/// not consume the digit budget; a sign disables the hexadecimal branch.
fn get_int32(text: &str) -> Option<i32> {
    let mut bytes = text.as_bytes();
    let negative = bytes.first() == Some(&b'-');
    if matches!(bytes.first(), Some(b'-' | b'+')) {
        bytes = bytes.get(1..)?;
    } else if bytes.starts_with(b"0x") || bytes.starts_with(b"0X") {
        let hex = bytes.get(2..)?;
        if hex.first().is_some_and(u8::is_ascii_hexdigit) {
            let digits = hex
                .iter()
                .skip_while(|b| **b == b'0')
                .take_while(|b| b.is_ascii_hexdigit());
            let mut value = 0u32;
            let mut count = 0usize;
            for &byte in digits {
                count += 1;
                if count > 8 {
                    return None;
                }
                value = value
                    .checked_mul(16)?
                    .checked_add(char::from(byte).to_digit(16)?)?;
            }
            return i32::try_from(value).ok();
        }
    }
    if !bytes.first().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let mut value = 0i64;
    let mut count = 0usize;
    for &byte in bytes
        .iter()
        .skip_while(|b| **b == b'0')
        .take_while(|b| b.is_ascii_digit())
    {
        count += 1;
        if count > 10 {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(i64::from(byte - b'0'))?;
    }
    i32::try_from(if negative { -value } else { value }).ok()
}

fn get_boolean(text: &str) -> bool {
    // getSafetyLevel / sqlite3GetBoolean, sqlite3.c:137756-137782.
    if text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        get_int32(text).unwrap_or(0) as u8 != 0
    } else {
        ["on", "yes", "true"].iter().any(|s| catalog::same(s, text))
    }
}

pub(crate) fn reads_database(name: &str) -> bool {
    // These PRAGMAs emit a schema/read transaction. Connection settings do
    // not keep SQLITE_LOCKED reader state while their result row is live.
    matches!(
        name.to_ascii_lowercase().as_str(),
        "user_version"
            | "schema_version"
            | "page_count"
            | "freelist_count"
            | "journal_mode"
            | "integrity_check"
            | "quick_check"
            | "table_info"
            | "table_xinfo"
            | "index_info"
            | "index_xinfo"
            | "index_list"
    )
}

fn pragma_object(p: &Pragma, argument: &str) -> QualifiedName {
    QualifiedName {
        schema: p.name.schema.clone(),
        name: Name {
            value: argument.into(),
            quote: QuoteStyle::Bare,
            span: Span::default(),
        },
        span: Span::default(),
    }
}

impl<V: Vfs> Evaluator<'_, V> {
    pub(crate) fn pragma(&mut self, p: &Pragma, describe: bool) -> Result<Relation> {
        check_schema(&p.name)?;
        let name = p.name.name.value.to_ascii_lowercase();
        self.reads |= reads_database(&name);
        let argument = p.value.as_ref().map(argument_text);
        let explicit = p
            .name
            .schema
            .as_ref()
            .map(|n| Schema::parse(&n.value))
            .transpose()?;
        if explicit == Some(Schema::Temp) {
            // sqlite3Pragma opens explicitly named TEMP even for unknown pragmas.
            self.state.open_temp()?;
        }
        let schema = if let Some(schema) = explicit {
            schema
        } else if let Some(argument) = &argument
            && matches!(
                name.as_str(),
                "table_info"
                    | "table_xinfo"
                    | "index_info"
                    | "index_xinfo"
                    | "index_list"
                    | "integrity_check"
                    | "quick_check"
            )
        {
            let object = QualifiedName {
                schema: None,
                name: Name {
                    value: argument.clone(),
                    quote: QuoteStyle::Bare,
                    span: Span::default(),
                },
                span: Span::default(),
            };
            self.schema_table(&object)
                .or(self.object_schema(
                    &object,
                    if name == "index_info" || name == "index_xinfo" {
                        ObjectKind::Index
                    } else {
                        ObjectKind::Table
                    },
                )?)
                .unwrap_or(Schema::Main)
        } else {
            Schema::Main
        };
        if schema == Schema::Temp
            && matches!(
                name.as_str(),
                "index_list" | "integrity_check" | "quick_check"
            )
        {
            self.state.open_temp()?;
        }
        let mut relation = Relation::default();
        match name.as_str() {
            "foreign_keys" => {
                // sqlite3.c:138826-138829: changing foreign_keys inside an
                // explicit transaction is a no-op. Enforcement is not implemented.
                if let Some(value) = &argument {
                    let enabled = get_boolean(value);
                    if enabled && !self.state.explicit_transaction {
                        return Err(crate::error("foreign key enforcement is not supported"));
                    }
                } else {
                    relation.fields = vec![Field::named("foreign_keys")];
                    if !describe {
                        relation.rows.push(vec![Value::Integer(0)]);
                    }
                }
            }
            "user_version" | "schema_version" => {
                if let Some(value) = &argument {
                    if !describe {
                        self.state.ensure_write(schema)?;
                        self.state.database(schema).set_meta(
                            if name == "user_version" {
                                Meta::UserVersion
                            } else {
                                Meta::SchemaCookie
                            },
                            get_int32(value).unwrap_or(0) as u32,
                        )?;
                    }
                } else {
                    relation.fields = vec![Field::named(&name)];
                    if !describe {
                        self.state.database(schema).begin_read()?;
                        relation.rows.push(vec![Value::Integer(i64::from(
                            self.state
                                .database(schema)
                                .meta(if name == "user_version" {
                                    Meta::UserVersion
                                } else {
                                    Meta::SchemaCookie
                                })?,
                        ) as i32
                            as i64)]);
                    }
                }
            }
            "page_size" | "page_count" | "freelist_count" => {
                if name == "page_size"
                    && let Some(value) = &argument
                {
                    if !describe {
                        self.state
                            .set_page_size(schema, get_int32(value).unwrap_or(0) as u32)?;
                    }
                    return Ok(relation);
                }
                relation.fields = vec![Field::named(&name)];
                if !describe {
                    let mut pager = self.state.schema_pager(schema);
                    let n = match name.as_str() {
                        "page_size" => pager.page_size() as i64,
                        "page_count" => i64::from(pager.page_count()?),
                        _ => i64::from(pager.freelist_count()?),
                    };
                    relation.rows.push(vec![Value::Integer(n)]);
                }
            }
            "recursive_triggers" => {
                if let Some(value) = &argument {
                    if !describe {
                        self.state.recursive_triggers = get_boolean(value);
                    }
                } else {
                    relation.fields = vec![Field::named("recursive_triggers")];
                    if !describe {
                        relation.rows.push(vec![Value::Integer(i64::from(
                            self.state.recursive_triggers,
                        ))]);
                    }
                }
            }
            "ignore_check_constraints" | "count_changes" => {}
            "journal_mode" => {
                // SQLite's prefix decoder, sqlite3.c:138408–138415 and
                // 137974–137977: precisely o/of/off request OFF. The marker
                // is sticky; keep this PRAGMA's existing result unchanged.
                if !describe
                    && argument
                        .as_deref()
                        .is_some_and(|s| ["o", "of", "off"].iter().any(|off| catalog::same(s, off)))
                {
                    self.state.upsert_journal_off = true;
                }
                if argument
                    .as_deref()
                    .is_some_and(|mode| catalog::same(mode, "wal"))
                {
                    return Err(crate::error("WAL journal mode is not supported"));
                }
                relation.fields = vec![Field::named("journal_mode")];
                if !describe {
                    // sqlite3.c:61739-61742: an in-memory pager uses MEMORY journaling.
                    relation.rows.push(vec![Value::text(
                        if schema == Schema::Main && self.state.memory {
                            "memory"
                        } else {
                            "delete"
                        },
                    )]);
                }
            }
            "integrity_check" | "quick_check" => {
                // PragTyp_INTEGRITY_CHECK, sqlite3.c:139386-139398: a value
                // accepted by GetInt32 is an error limit; otherwise it names a table.
                let number = argument.as_deref().and_then(get_int32);
                let limit = number.filter(|n| *n > 0).map_or(100, |n| n as usize);
                let selected = if let Some(arg) = &argument
                    && number.is_none()
                {
                    let object = pragma_object(p, arg);
                    if let Some(schema) = self.schema_table(&object) {
                        Some((schema, "sqlite_master".to_string()))
                    } else {
                        let schema =
                            self.object_schema(&object, ObjectKind::Table)?
                                .ok_or_else(|| {
                                    crate::error(format!(
                                        "no such table: {}",
                                        self.table_name(&object)
                                    ))
                                })?;
                        Some((schema, arg.clone()))
                    }
                } else {
                    None
                };
                relation.fields = vec![Field::named(&name)];
                if !describe {
                    let mut report = integrity::Report::new(limit);
                    let result = (|| {
                        if let Some((schema, table)) = selected {
                            self.check_integrity(
                                schema,
                                Some(&table),
                                name == "quick_check",
                                &mut report,
                            )?;
                        } else {
                            // sqlite3.c:139370-139382: an unqualified check visits both schemas.
                            for schema in explicit.map_or_else(|| Schema::ALL.to_vec(), |s| vec![s])
                            {
                                if report.done() {
                                    break;
                                }
                                self.check_integrity(
                                    schema,
                                    None,
                                    name == "quick_check",
                                    &mut report,
                                )?;
                            }
                        }
                        Ok(())
                    })();
                    if let Err(error) = result {
                        // Keep diagnostics already emitted before a later cursor failure.
                        relation.failure = Some(crate::pager::database_error(error));
                    } else if report.rows.is_empty() {
                        report.rows.push("ok".into());
                    }
                    relation.rows = report.rows.iter().map(|s| vec![Value::text(s)]).collect();
                }
            }
            "table_info" | "table_xinfo" => {
                if let Some(name) = &argument {
                    self.state.schema(schema).check_read(name)?;
                }
                relation.fields = ["cid", "name", "type", "notnull", "dflt_value", "pk"]
                    .iter()
                    .map(|s| Field::named(s))
                    .collect();
                if name == "table_xinfo" {
                    relation.fields.push(Field::named("hidden"));
                }
                if let Some(t) = argument
                    .as_deref()
                    .and_then(|n| self.state.schema(schema).table(n))
                {
                    if !describe {
                        for (i, c) in t.columns.iter().enumerate() {
                            relation.rows.push(vec![
                                Value::Integer(i as i64),
                                Value::text(&c.name),
                                Value::text(&c.declared),
                                Value::Integer(i64::from(c.not_null.is_some())),
                                c.default
                                    .as_ref()
                                    .map_or(Value::Null, |e| Value::text(default_text(e, &t.sql))),
                                Value::Integer(c.primary as i64),
                            ]);
                        }
                    }
                } else if let Some(object) = argument.as_ref().map(|arg| pragma_object(p, arg))
                    && self.schema_table(&object).is_some()
                {
                    // sqlite3LocateTable / sqlite3InitOne, sqlite3.c:120971,
                    // 141004: the implicit schema table has five ordinary columns.
                    if !describe {
                        for (i, (column, declared)) in catalog::SCHEMA_COLUMNS.iter().enumerate() {
                            relation.rows.push(vec![
                                Value::Integer(i as i64),
                                Value::text(column),
                                Value::text(declared),
                                Value::Integer(0),
                                Value::Null,
                                Value::Integer(0),
                            ]);
                        }
                    }
                } else if let Some(view) = argument
                    .as_deref()
                    .and_then(|n| {
                        self.state
                            .schema(schema)
                            .views
                            .iter()
                            .find(|v| catalog::same(&v.name, n))
                    })
                    .cloned()
                {
                    let name = QualifiedName {
                        schema: Some(Name {
                            value: schema.name().into(),
                            quote: QuoteStyle::Bare,
                            span: Span::default(),
                        }),
                        name: Name {
                            value: view.name,
                            quote: QuoteStyle::Bare,
                            span: Span::default(),
                        },
                        span: Span::default(),
                    };
                    let columns = self.table_source(&name, None, &[], true)?.fields;
                    if !describe {
                        for (i, c) in columns.iter().enumerate() {
                            relation.rows.push(vec![
                                Value::Integer(i as i64),
                                Value::text(&c.name),
                                Value::text(c.declared.as_deref().unwrap_or("")),
                                Value::Integer(0),
                                Value::Null,
                                Value::Integer(0),
                            ]);
                        }
                    }
                }
                if name == "table_xinfo" {
                    for row in &mut relation.rows {
                        row.push(Value::Integer(0));
                    }
                }
            }
            "index_list" => {
                if let Some(name) = &argument {
                    self.state.schema(schema).check_read(name)?;
                }
                relation.fields = ["seq", "name", "unique", "origin", "partial"]
                    .iter()
                    .map(|s| Field::named(s))
                    .collect();
                if !describe && let Some(t) = argument {
                    let catalog = self.state.schema(schema);
                    for (i, entry) in catalog
                        .entries
                        .iter()
                        .filter(|e| e.kind == "index" && catalog::same(&e.table, &t))
                        .rev()
                        .enumerate()
                    {
                        let known = catalog
                            .indexes
                            .iter()
                            .find(|index| catalog::same(&index.name, &entry.name));
                        let parsed = entry
                            .sql
                            .as_deref()
                            .and_then(|sql| mica_sql::parse_one(sql).ok().flatten())
                            .and_then(|(stmt, _)| {
                                if let StmtKind::CreateIndex(c) = stmt.kind {
                                    Some(c)
                                } else {
                                    None
                                }
                            });
                        relation.rows.push(vec![
                            Value::Integer(i as i64),
                            Value::text(&entry.name),
                            Value::Integer(i64::from(known.map_or_else(
                                || parsed.as_ref().is_some_and(|c| c.unique),
                                |i| i.unique,
                            ))),
                            Value::text(known.map_or("c", |i| i.origin)),
                            Value::Integer(i64::from(known.map_or_else(
                                || parsed.as_ref().is_some_and(|c| c.where_clause.is_some()),
                                |i| i.predicate.is_some(),
                            ))),
                        ]);
                    }
                }
            }
            "index_info" | "index_xinfo" => {
                if let Some(name) = &argument {
                    self.state.schema(schema).check_read(name)?;
                }
                // sqlite3.c PragTyp_INDEX_INFO: index_xinfo adds the sort order, the collation
                // name and the key flag, plus the rowid that ends every index entry.
                let extended = name == "index_xinfo";
                let names: &[&str] = if extended {
                    &["seqno", "cid", "name", "desc", "coll", "key"]
                } else {
                    &["seqno", "cid", "name"]
                };
                relation.fields = names.iter().map(|s| Field::named(s)).collect();
                if !describe
                    && let Some(index) = argument.as_deref().and_then(|n| {
                        self.state
                            .schema(schema)
                            .indexes
                            .iter()
                            .find(|i| catalog::same(&i.name, n))
                    })
                    && let Some(table) = self.state.schema(schema).table(&index.table)
                {
                    for (seq, term) in index.terms.iter().enumerate() {
                        let column =
                            catalog::column_name(&term.expr).and_then(|n| table.column_index(n));
                        let mut row = vec![
                            Value::Integer(seq as i64),
                            Value::Integer(column.map_or(-2, |i| i as i64)),
                            column.map_or(Value::Null, |i| Value::text(&table.columns[i].name)),
                        ];
                        if extended {
                            row.push(Value::Integer(i64::from(
                                term.order == Some(SortOrder::Desc),
                            )));
                            row.push(Value::text(&collation_name(&term.expr, column, table)));
                            row.push(Value::Integer(1));
                        }
                        relation.rows.push(row);
                    }
                    if extended {
                        relation.rows.push(vec![
                            Value::Integer(index.terms.len() as i64),
                            Value::Integer(-1),
                            Value::Null,
                            Value::Integer(0),
                            Value::text("BINARY"),
                            Value::Integer(0),
                        ]);
                    }
                }
            }
            _ => {}
        }
        Ok(relation)
    }
}

/// The collation name an index term reports, as written (sqlite3.c:124799-124814): a COLLATE at
/// the top of the term, else the column's declared collation, else BINARY.
fn collation_name(expr: &Expr, column: Option<usize>, table: &catalog::Table) -> String {
    fn top(expr: &Expr) -> Option<&str> {
        match &expr.kind {
            ExprKind::Collate { collation, .. } => Some(&collation.value),
            ExprKind::Parenthesized(e) => top(e),
            _ => None,
        }
    }
    let declared = || {
        let Ok(Some((stmt, _))) = mica_sql::parse_one(&table.sql) else {
            return None;
        };
        let StmtKind::CreateTable(c) = stmt.kind else {
            return None;
        };
        let TableBody::Columns { columns, .. } = c.body else {
            return None;
        };
        columns
            .get(column?)?
            .constraints
            .iter()
            .rev()
            .find_map(|c| match &c.kind {
                ColumnConstraintKind::Collate(name) => Some(name.value.clone()),
                _ => None,
            })
    };
    top(expr)
        .map(str::to_string)
        .or_else(declared)
        .unwrap_or_else(|| "BINARY".into())
}

fn default_text<'a>(e: &Expr, sql: &'a str) -> &'a str {
    // SQLite stores the text inside the first DEFAULT parentheses (sqlite3.c:122325).
    if let ExprKind::Parenthesized(inner) = &e.kind {
        inner.span.text(sql).unwrap_or("")
    } else {
        e.span.text(sql).unwrap_or("")
    }
}
