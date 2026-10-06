use super::*;

impl Parser<'_> {
    pub(super) fn create(&mut self) -> Result<(StmtKind, Span)> {
        let temporary = self.eat("TEMP")? || self.eat("TEMPORARY")?;
        if self.eat("TABLE")? {
            return self.create_table(temporary);
        }
        if self.eat("VIEW")? {
            let if_not_exists = self.if_not_exists()?;
            let name = self.qualified_name()?;
            let start = name.name.span.start;
            let columns = self.optional_eid_names()?;
            self.expect("AS")?;
            let select = Box::new(self.select()?);
            return Ok((
                StmtKind::CreateView(CreateView {
                    temporary,
                    if_not_exists,
                    name,
                    columns,
                    select,
                }),
                Span {
                    start,
                    end: self.last_end,
                },
            ));
        }
        if self.eat("TRIGGER")? {
            return self.create_trigger(temporary);
        }
        if temporary {
            return Err(syntax(self.token(0)?));
        }
        let unique = self.eat("UNIQUE")?;
        if self.eat("INDEX")? {
            let if_not_exists = self.if_not_exists()?;
            let name = self.qualified_name()?;
            let start = name.name.span.start;
            self.expect("ON")?;
            let table = self.name()?;
            self.expect("(")?;
            let columns = self.ordering_terms(false)?;
            self.expect(")")?;
            let where_clause = self.optional_expr("WHERE")?;
            return Ok((
                StmtKind::CreateIndex(CreateIndex {
                    unique,
                    if_not_exists,
                    name,
                    table,
                    columns,
                    where_clause,
                }),
                Span {
                    start,
                    end: self.last_end,
                },
            ));
        }
        if self.at("VIRTUAL")? {
            self.schema_extension("virtual tables")?;
            self.features.virtual_table = true;
            self.bump()?;
            self.expect("TABLE")?;
            let if_not_exists = self.if_not_exists()?;
            let name = self.qualified_name()?;
            let start = name.name.span.start;
            self.expect("USING")?;
            self.name()?;
            // parse.y vtabarg accepts arbitrary tokens and balanced parentheses.
            if self.eat("(")? {
                let mut depth = 1usize;
                while depth != 0 {
                    let token = self.bump()?;
                    if token.kind == TokenKind::Eof {
                        return Err(syntax(&token));
                    }
                    if token.is("(") {
                        depth += 1;
                    }
                    if token.is(")") {
                        depth -= 1;
                    }
                }
            }
            return Ok((
                StmtKind::CreateTable(CreateTable {
                    temporary: false,
                    if_not_exists,
                    name,
                    body: TableBody::Columns {
                        columns: Vec::new(),
                        constraints: Vec::new(),
                    },
                }),
                Span {
                    start,
                    end: self.last_end,
                },
            ));
        }
        Err(syntax(self.token(0)?))
    }
    fn create_table(&mut self, temporary: bool) -> Result<(StmtKind, Span)> {
        let if_not_exists = self.if_not_exists()?;
        let name = self.qualified_name()?;
        let start = name.name.span.start;
        let body = if self.eat("AS")? {
            TableBody::AsSelect(Box::new(self.select()?))
        } else {
            self.expect("(")?;
            let mut columns = vec![self.column_def()?];
            let mut constraints = Vec::new();
            while self.eat(",")? {
                if self.table_constraint_start()? {
                    loop {
                        constraints.push(self.table_constraint()?);
                        if self.eat(",")? {
                            continue;
                        }
                        if !self.table_constraint_start()? {
                            break;
                        }
                    }
                    break;
                }
                columns.push(self.column_def()?);
            }
            self.expect(")")?;
            if self.at("WITHOUT")? || self.at("STRICT")? {
                self.schema_extension("STRICT/WITHOUT ROWID")?;
                loop {
                    if self.eat("WITHOUT")? {
                        let option = self.name()?;
                        if !option.value.eq_ignore_ascii_case("ROWID") {
                            return Err(error(format!("unknown table option: {}", option.value)));
                        }
                        self.features.without_rowid = true;
                    } else if self.eat("STRICT")? {
                        self.features.strict = true;
                    } else {
                        return Err(syntax(self.token(0)?));
                    }
                    if !self.eat(",")? {
                        break;
                    }
                }
            }
            TableBody::Columns {
                columns,
                constraints,
            }
        };
        Ok((
            StmtKind::CreateTable(CreateTable {
                temporary,
                if_not_exists,
                name,
                body,
            }),
            Span {
                start,
                end: self.last_end,
            },
        ))
    }
    fn column_def(&mut self) -> Result<ColumnDef> {
        let name = self.name()?;
        let start = name.span.start;
        let (type_name, standard_type) = match self.declared_type()? {
            Some((type_name, standard)) => (Some(type_name), standard),
            None => (None, false),
        };
        let mut constraints = Vec::new();
        loop {
            let begin = self.token(0)?.span.start;
            let constraint_name = if self.eat("CONSTRAINT")? {
                Some(self.name()?)
            } else {
                None
            };
            let kind = if self.eat("PRIMARY")? {
                self.expect("KEY")?;
                let order = self.sort_order()?;
                let conflict = self.on_conflict()?;
                let autoincrement = self.eat("AUTOINCREMENT")?;
                ColumnConstraintKind::PrimaryKey {
                    order,
                    conflict,
                    autoincrement,
                }
            } else if self.eat("NOT")? {
                if self.eat("NULL")? {
                    ColumnConstraintKind::NotNull(self.on_conflict()?)
                } else {
                    self.expect("DEFERRABLE")?;
                    ColumnConstraintKind::Defer {
                        deferrable: false,
                        initially_deferred: self.initially()?,
                    }
                }
            } else if self.eat("NULL")? {
                ColumnConstraintKind::Null(self.on_conflict()?)
            } else if self.eat("UNIQUE")? {
                ColumnConstraintKind::Unique(self.on_conflict()?)
            } else if self.eat("DEFAULT")? {
                ColumnConstraintKind::Default(self.default_expr()?)
            } else if self.eat("CHECK")? {
                self.expect("(")?;
                let e = self.expr(0)?;
                self.expect(")")?;
                ColumnConstraintKind::Check(e)
            } else if self.eat("COLLATE")? {
                ColumnConstraintKind::Collate(self.collation_name()?)
            } else if self.eat("REFERENCES")? {
                ColumnConstraintKind::References(self.reference()?)
            } else if self.eat("DEFERRABLE")? {
                ColumnConstraintKind::Defer {
                    deferrable: true,
                    initially_deferred: self.initially()?,
                }
            } else if self.at("GENERATED")? || self.at("AS")? {
                self.schema_extension("generated columns")?;
                if self.eat("GENERATED")? {
                    self.expect("ALWAYS")?;
                }
                self.expect("AS")?;
                self.expect("(")?;
                let expr = self.expr(0)?;
                self.expect(")")?;
                let stored = self.eat("STORED")?;
                if !stored {
                    self.eat("VIRTUAL")?;
                }
                ColumnConstraintKind::Generated { expr, stored }
            } else {
                if constraint_name.is_some() {
                    constraints.push(ColumnConstraint {
                        name: constraint_name,
                        kind: ColumnConstraintKind::NameOnly,
                        span: Span {
                            start: begin,
                            end: self.last_end,
                        },
                    });
                    continue;
                }
                break;
            };
            constraints.push(ColumnConstraint {
                name: constraint_name,
                kind,
                span: Span {
                    start: begin,
                    end: self.last_end,
                },
            });
        }
        Ok(ColumnDef {
            name,
            type_name,
            standard_type,
            constraints,
            span: Span {
                start,
                end: self.last_end,
            },
        })
    }
    fn default_expr(&mut self) -> Result<Expr> {
        let t = self.peek()?;
        if t.is("(") {
            return self.expr(12);
        }
        let signed = t.is("+") || t.is("-");
        let term = if signed { self.peek_n(1)? } else { t.clone() };
        if matches!(
            term.kind,
            TokenKind::Integer | TokenKind::Real | TokenKind::String | TokenKind::Blob
        ) || term.is("NULL")
            || ["CURRENT_DATE", "CURRENT_TIME", "CURRENT_TIMESTAMP"]
                .iter()
                .any(|s| term.is(s))
        {
            return self.expr(12);
        }
        if !signed && Self::is_name(&t, false, false) {
            self.bump()?;
            let kind = if t.is("TRUE") || t.is("FALSE") {
                ExprKind::BooleanName {
                    name: Self::token_name(t.clone()),
                    value: t.is("TRUE"),
                }
            } else {
                ExprKind::Literal(Literal::String(t.dequoted()))
            };
            return Ok(Expr { kind, span: t.span });
        }
        Err(syntax(&term))
    }
    fn table_constraint_start(&mut self) -> Result<bool> {
        let t = self.peek()?;
        Ok(["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"]
            .iter()
            .any(|s| t.is(s)))
    }
    fn table_constraint(&mut self) -> Result<TableConstraint> {
        let start = self.token(0)?.span.start;
        let name = if self.eat("CONSTRAINT")? {
            Some(self.name()?)
        } else {
            None
        };
        let marker = name.is_some() && (self.at(")")? || self.at(",")? || self.at("CONSTRAINT")?);
        let kind = if marker {
            TableConstraintKind::NameOnly
        } else if self.eat("PRIMARY")? {
            self.expect("KEY")?;
            self.expect("(")?;
            let columns = self.ordering_terms(false)?;
            let autoincrement = self.eat("AUTOINCREMENT")?;
            self.expect(")")?;
            TableConstraintKind::PrimaryKey {
                columns,
                conflict: self.on_conflict()?,
                autoincrement,
            }
        } else if self.eat("UNIQUE")? {
            self.expect("(")?;
            let columns = self.ordering_terms(false)?;
            self.expect(")")?;
            TableConstraintKind::Unique {
                columns,
                conflict: self.on_conflict()?,
            }
        } else if self.eat("CHECK")? {
            self.expect("(")?;
            let expr = self.expr(0)?;
            self.expect(")")?;
            TableConstraintKind::Check {
                expr,
                conflict: self.on_conflict()?,
            }
        } else {
            self.expect("FOREIGN")?;
            self.expect("KEY")?;
            self.expect("(")?;
            let columns = self.eid_names()?;
            self.expect(")")?;
            self.expect("REFERENCES")?;
            let mut reference = self.reference()?;
            if self.at("NOT")? || self.at("DEFERRABLE")? {
                let not = self.eat("NOT")?;
                self.expect("DEFERRABLE")?;
                reference.deferrable = Some(!not);
                reference.initially_deferred = self.initially()?;
            }
            TableConstraintKind::ForeignKey { columns, reference }
        };
        Ok(TableConstraint {
            name,
            kind,
            span: Span {
                start,
                end: self.last_end,
            },
        })
    }
    fn reference(&mut self) -> Result<ForeignKey> {
        let table = self.name()?;
        let columns = self.optional_eid_names()?;
        let mut reference = ForeignKey {
            table,
            columns,
            on_delete: None,
            on_update: None,
            on_insert: None,
            match_name: None,
            deferrable: None,
            initially_deferred: None,
        };
        loop {
            if self.eat("MATCH")? {
                reference.match_name = Some(self.name()?);
            } else if self.eat("ON")? {
                let token = self.bump()?;
                if !["DELETE", "UPDATE", "INSERT"].iter().any(|s| token.is(s)) {
                    return Err(syntax(&token));
                }
                let action = self.reference_action()?;
                if token.is("DELETE") {
                    reference.on_delete = Some(action);
                } else if token.is("UPDATE") {
                    reference.on_update = Some(action);
                } else {
                    reference.on_insert = Some(action);
                }
            } else {
                break;
            }
        }
        Ok(reference)
    }
    fn reference_action(&mut self) -> Result<ReferenceAction> {
        if self.eat("SET")? {
            if self.eat("NULL")? {
                Ok(ReferenceAction::SetNull)
            } else {
                self.expect("DEFAULT")?;
                Ok(ReferenceAction::SetDefault)
            }
        } else if self.eat("CASCADE")? {
            Ok(ReferenceAction::Cascade)
        } else if self.eat("RESTRICT")? {
            Ok(ReferenceAction::Restrict)
        } else {
            self.expect("NO")?;
            self.expect("ACTION")?;
            Ok(ReferenceAction::NoAction)
        }
    }
    fn initially(&mut self) -> Result<Option<bool>> {
        if self.eat("INITIALLY")? {
            if self.eat("DEFERRED")? {
                Ok(Some(true))
            } else {
                self.expect("IMMEDIATE")?;
                Ok(Some(false))
            }
        } else {
            Ok(None)
        }
    }
    fn optional_eid_names(&mut self) -> Result<Vec<Name>> {
        if !self.eat("(")? {
            return Ok(Vec::new());
        }
        let names = self.eid_names()?;
        self.expect(")")?;
        Ok(names)
    }
    fn eid_names(&mut self) -> Result<Vec<Name>> {
        let mut names = Vec::new();
        loop {
            names.push(self.name()?);
            // SQLite accepts but ignores COLLATE/sort order in these identifier
            // lists (sqlite3.c:175581). Their original spelling stays in the SQL span.
            if self.eat("COLLATE")? {
                self.collation_name()?;
            }
            self.sort_order()?;
            if !self.eat(",")? {
                break;
            }
        }
        Ok(names)
    }
    fn create_trigger(&mut self, temporary: bool) -> Result<(StmtKind, Span)> {
        let if_not_exists = self.if_not_exists()?;
        let name = self.qualified_name()?;
        let start = name.name.span.start;
        let time = if self.eat("BEFORE")? {
            TriggerTime::Before
        } else if self.eat("AFTER")? {
            TriggerTime::After
        } else if self.eat("INSTEAD")? {
            self.expect("OF")?;
            TriggerTime::InsteadOf
        } else {
            TriggerTime::Before
        };
        let event = if self.eat("INSERT")? {
            TriggerEvent::Insert
        } else if self.eat("DELETE")? {
            TriggerEvent::Delete
        } else {
            self.expect("UPDATE")?;
            TriggerEvent::Update(if self.eat("OF")? {
                self.name_list()?
            } else {
                Vec::new()
            })
        };
        self.expect("ON")?;
        let table = self.qualified_name()?;
        let for_each_row = if self.eat("FOR")? {
            self.expect("EACH")?;
            self.expect("ROW")?;
            true
        } else {
            false
        };
        let when = self.optional_expr("WHEN")?;
        self.expect("BEGIN")?;
        self.in_trigger = true;
        let mut body = Vec::new();
        loop {
            let token = self.peek()?;
            if !["INSERT", "REPLACE", "UPDATE", "DELETE", "SELECT", "VALUES"]
                .iter()
                .any(|s| token.is(s))
            {
                return Err(syntax(&token));
            }
            let stmt = self.statement()?;
            if let StmtKind::Insert(Insert {
                source: InsertSource::DefaultValues,
                ..
            }) = &stmt.kind
            {
                return Err(error("near \"DEFAULT\": syntax error"));
            }
            body.push(stmt);
            self.expect(";")?;
            if self.eat("END")? {
                break;
            }
        }
        self.in_trigger = false;
        Ok((
            StmtKind::CreateTrigger(CreateTrigger {
                temporary,
                if_not_exists,
                name,
                time,
                event,
                table,
                for_each_row,
                when,
                body,
            }),
            Span {
                start,
                end: self.last_end,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn autoincrement_retains_both_primary_key_forms() {
        for sql in [
            "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT)",
            "CREATE TABLE t(id INTEGER, PRIMARY KEY(id DESC AUTOINCREMENT))",
        ] {
            let stmt = parse_one(sql).unwrap().unwrap().0;
            let StmtKind::CreateTable(c) = stmt.kind else {
                panic!()
            };
            let TableBody::Columns {
                columns,
                constraints,
            } = c.body
            else {
                panic!()
            };
            assert!(
                columns
                    .iter()
                    .flat_map(|c| &c.constraints)
                    .any(|c| matches!(
                        c.kind,
                        ColumnConstraintKind::PrimaryKey {
                            autoincrement: true,
                            ..
                        }
                    ))
                    || constraints.iter().any(|c| matches!(
                        c.kind,
                        TableConstraintKind::PrimaryKey {
                            autoincrement: true,
                            ..
                        }
                    ))
            );
        }
    }
    #[test]
    fn constraints_are_retained() {
        let stmt=parse_one("CREATE TABLE t(a DOUBLE PRECISION CONSTRAINT nn NOT NULL ON CONFLICT FAIL DEFAULT(1+2), b REFERENCES p(x) ON UPDATE SET DEFAULT, FOREIGN KEY(a) REFERENCES q DEFERRABLE INITIALLY DEFERRED)").unwrap().unwrap().0;
        let StmtKind::CreateTable(t) = stmt.kind else {
            panic!()
        };
        let TableBody::Columns {
            columns,
            constraints,
        } = t.body
        else {
            panic!()
        };
        assert_eq!(
            columns[0].type_name.as_ref().unwrap().name,
            "DOUBLE PRECISION"
        );
        assert_eq!(columns[0].constraints[0].name.as_ref().unwrap().value, "nn");
        let TableConstraintKind::ForeignKey { reference, .. } = &constraints[0].kind else {
            panic!()
        };
        assert_eq!(reference.initially_deferred, Some(true));
    }
}
