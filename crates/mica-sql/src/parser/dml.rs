use super::*;

impl Parser<'_> {
    pub(super) fn insert(&mut self) -> Result<Insert> {
        let conflict = if self.eat("REPLACE")? {
            Some(Conflict::Replace)
        } else {
            self.expect("INSERT")?;
            self.or_conflict()?
        };
        self.expect("INTO")?;
        let table = self.qualified_name()?;
        let alias = self.alias(false)?;
        let columns = self.optional_names()?;
        let source = if self.eat("DEFAULT")? {
            self.expect("VALUES")?;
            InsertSource::DefaultValues
        } else {
            InsertSource::Select(Box::new(self.select()?))
        };
        let mut upsert = Vec::new();
        while self.at("ON")? {
            if self.in_trigger {
                // Preserve the stored-schema capability marker as well as G5.
                self.schema_extension("UPSERT ON CONFLICT")?;
            }
            if matches!(source, InsertSource::DefaultValues) {
                return Err(syntax(self.token(0)?));
            }
            self.bump()?;
            self.expect("CONFLICT")?;
            let mut target_where_has_parameter = false;
            let mut target_where_has_subquery = false;
            let target = if self.eat("(")? {
                let terms = self.ordering_terms(true)?;
                self.expect(")")?;
                let (parameters, subqueries) = (self.parameter_count, self.subquery_count);
                let where_clause = self.optional_expr("WHERE")?;
                target_where_has_parameter = self.parameter_count != parameters;
                target_where_has_subquery = self.subquery_count != subqueries;
                Some(UpsertTarget {
                    terms,
                    where_clause,
                })
            } else {
                None
            };
            self.expect("DO")?;
            let subqueries = self.subquery_count;
            let mut do_update_has_row_value = false;
            let action = if self.eat("NOTHING")? {
                UpsertAction::DoNothing
            } else {
                self.expect("UPDATE")?;
                self.expect("SET")?;
                let mut assignments = Vec::new();
                loop {
                    let start = self.token(0)?.span.start;
                    let columns = if self.eat("(")? {
                        do_update_has_row_value = true;
                        let names = self.name_list()?;
                        self.expect(")")?;
                        names
                    } else {
                        vec![self.name()?]
                    };
                    self.expect("=")?;
                    let value = self.expr(0)?;
                    assignments.push(Assignment {
                        columns,
                        value,
                        span: Span {
                            start,
                            end: self.last_end,
                        },
                    });
                    if !self.eat(",")? {
                        break;
                    }
                }
                if assignments
                    .iter()
                    .fold(0usize, |n, a| n.saturating_add(a.columns.len()))
                    > 2000
                {
                    return Err(error("too many columns in set list"));
                }
                let where_clause = self.optional_expr("WHERE")?;
                UpsertAction::DoUpdate {
                    assignments,
                    where_clause,
                }
            };
            let targetless = target.is_none();
            upsert.push(Upsert {
                target,
                action,
                target_where_has_parameter,
                target_where_has_subquery,
                do_update_has_subquery: self.subquery_count != subqueries,
                do_update_has_row_value,
            });
            // parse.y: the final, targetless clause cannot have a successor.
            if targetless {
                if self.at("ON")? {
                    return Err(syntax(self.token(0)?));
                }
                break;
            }
        }
        if self.at("RETURNING")? {
            if self.schema_loading && self.in_trigger {
                return Err(error("cannot use RETURNING in a trigger"));
            }
            return Err(unsupported("RETURNING"));
        }
        Ok(Insert {
            conflict,
            table,
            alias,
            columns,
            source,
            upsert,
        })
    }
    pub(super) fn update(&mut self) -> Result<Update> {
        let conflict = self.or_conflict()?;
        let table = self.qualified_name()?;
        let alias = self.alias(false)?;
        let indexed = self.indexed()?;
        self.expect("SET")?;
        let mut assignments = Vec::new();
        loop {
            let start = self.token(0)?.span.start;
            let columns = if self.eat("(")? {
                let names = self.name_list()?;
                self.expect(")")?;
                names
            } else {
                vec![self.name()?]
            };
            self.expect("=")?;
            let value = self.expr(0)?;
            assignments.push(Assignment {
                columns,
                value,
                span: Span {
                    start,
                    end: self.last_end,
                },
            });
            if !self.eat(",")? {
                break;
            }
        }
        let from = if self.eat("FROM")? {
            self.parse_from_list()?
        } else {
            Vec::new()
        };
        let where_clause = self.optional_expr("WHERE")?;
        // parse.y / sqlite3ExprListCheckLength, sqlite3.c:175127: even a
        // stored trigger's SET list is checked against SQLITE_MAX_COLUMN.
        let count = assignments
            .iter()
            .fold(0usize, |n, a| n.saturating_add(a.columns.len()));
        if count > 2000 {
            return Err(error("too many columns in set list"));
        }
        if self.at("RETURNING")? {
            if self.schema_loading && self.in_trigger {
                return Err(syntax(self.token(0)?));
            }
            return Err(unsupported("RETURNING"));
        }
        Ok(Update {
            conflict,
            table,
            alias,
            indexed,
            assignments,
            from,
            where_clause,
        })
    }
    pub(super) fn delete(&mut self) -> Result<Delete> {
        self.expect("FROM")?;
        let table = self.qualified_name()?;
        let alias = self.alias(false)?;
        let indexed = self.indexed()?;
        let where_clause = self.optional_expr("WHERE")?;
        if self.at("RETURNING")? {
            if self.schema_loading && self.in_trigger {
                return Err(syntax(self.token(0)?));
            }
            return Err(unsupported("RETURNING"));
        }
        Ok(Delete {
            table,
            alias,
            indexed,
            where_clause,
        })
    }
    pub(super) fn pragma(&mut self) -> Result<Pragma> {
        let name = self.qualified_name()?;
        let parenthesized = self.eat("(")?;
        let value = if parenthesized || self.eat("=")? {
            let t = self.peek()?;
            let expr =
                if t.is("+") || t.is("-") || matches!(t.kind, TokenKind::Integer | TokenKind::Real)
                {
                    if t.is("+") || t.is("-") {
                        let number = self.peek_n(1)?;
                        if !matches!(number.kind, TokenKind::Integer | TokenKind::Real) {
                            return Err(syntax(&number));
                        }
                    }
                    self.expr(12)?
                } else if t.is("ON") || t.is("DELETE") || t.is("DEFAULT") {
                    self.bump()?;
                    Expr {
                        kind: ExprKind::Identifier(vec![Self::token_name(t.clone())]),
                        span: t.span,
                    }
                } else {
                    let name = self.name()?;
                    Expr {
                        span: name.span,
                        kind: if name.quote == QuoteStyle::Single {
                            ExprKind::Literal(Literal::String(name.value))
                        } else {
                            ExprKind::Identifier(vec![name])
                        },
                    }
                };
            if parenthesized {
                self.expect(")")?;
            }
            Some(expr)
        } else {
            None
        };
        Ok(Pragma {
            name,
            value,
            parenthesized,
        })
    }
}
