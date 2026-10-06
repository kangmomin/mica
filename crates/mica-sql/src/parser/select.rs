use super::*;

impl Parser<'_> {
    pub(super) fn select(&mut self) -> Result<Select> {
        self.enter()?;
        let result = self.select_inner();
        self.depth -= 1;
        result
    }
    fn select_inner(&mut self) -> Result<Select> {
        let start = self.token(0)?.span.start;
        if self.at("WITH")? {
            self.schema_extension("WITH/CTE")?;
            self.bump()?;
            self.eat("RECURSIVE")?;
            loop {
                self.name()?;
                self.optional_names()?;
                self.expect("AS")?;
                if self.eat("NOT")? {
                    self.expect("MATERIALIZED")?;
                } else {
                    self.eat("MATERIALIZED")?;
                }
                self.expect("(")?;
                self.select()?;
                self.expect(")")?;
                if !self.eat(",")? {
                    break;
                }
            }
        }
        let first = self.select_core()?;
        let mut compounds = Vec::new();
        // Like SQLite's grammar (`oneselect`), every SELECT core (not VALUES) may carry
        // ORDER BY and LIMIT; only the last one's belong to the compound.
        let mut misplaced = None;
        let (order_by, limit) = loop {
            let values = matches!(
                compounds.last().map_or(&first, |(_, core)| core),
                SelectCore::Values(_)
            );
            let (order_by, limit) = if values {
                (Vec::new(), None)
            } else {
                self.order_by_limit()?
            };
            let op = if self.eat("UNION")? {
                if self.eat("ALL")? {
                    CompoundOp::UnionAll
                } else {
                    CompoundOp::Union
                }
            } else if self.eat("INTERSECT")? {
                CompoundOp::Intersect
            } else if self.eat("EXCEPT")? {
                CompoundOp::Except
            } else {
                break (order_by, limit);
            };
            if !order_by.is_empty() || limit.is_some() {
                let clause = if order_by.is_empty() {
                    "LIMIT"
                } else {
                    "ORDER BY"
                };
                misplaced = Some((compounds.len(), clause, op));
            }
            compounds.push((op, self.select_core()?));
        };
        // sqlite3.c:171020-171046 (parserDoubleLinkSelect): scanning back from the last
        // SELECT, the first one with ORDER BY or LIMIT is an error, and the SELECTs scanned
        // up to it are counted against SQLITE_MAX_COMPOUND_SELECT (500); the later message wins.
        let scanned = compounds.len() + 1 - misplaced.map_or(0, |(at, _, _)| at);
        let pending = if scanned > 500 {
            Some(error("too many terms in compound SELECT"))
        } else {
            misplaced.map(|(_, clause, op)| {
                let op = match op {
                    CompoundOp::UnionAll => "UNION ALL",
                    CompoundOp::Union => "UNION",
                    CompoundOp::Intersect => "INTERSECT",
                    CompoundOp::Except => "EXCEPT",
                };
                error(format!("{clause} clause should come after {op} not before"))
            })
        };
        if let Some(pending) = pending {
            // SQLite runs that check when it reduces the whole SELECT, which needs a token
            // that may follow one; any other token is a syntax error first.
            let next = self.peek()?;
            let follows = next.kind == TokenKind::Eof
                || [";", ")", "ON", "RETURNING", "WINDOW"]
                    .iter()
                    .any(|s| next.is(s));
            return Err(if follows { pending } else { syntax(&next) });
        }
        if self.at("WINDOW")? {
            return Err(unsupported("window functions"));
        }
        Ok(Select {
            first,
            compounds,
            order_by,
            limit,
            span: Span {
                start,
                end: self.last_end,
            },
        })
    }
    fn select_core(&mut self) -> Result<SelectCore> {
        if self.eat("VALUES")? {
            let mut rows = Vec::new();
            loop {
                self.expect("(")?;
                rows.push(self.expr_list(false)?);
                self.expect(")")?;
                if !self.eat(",")? {
                    break;
                }
            }
            return Ok(SelectCore::Values(rows));
        }
        if self.at("WITH")? {
            return Err(unsupported("WITH/CTE"));
        }
        self.expect("SELECT")?;
        let distinct = self.eat("DISTINCT")?;
        let explicit_all = if distinct { false } else { self.eat("ALL")? };
        let mut columns = Vec::new();
        loop {
            let token = self.peek()?;
            let column = if self.eat("*")? {
                ResultColumn::Star(token.span)
            } else if Self::is_name(&token, true, true)
                && self.token(1)?.is(".")
                && self.token(2)?.is("*")
            {
                let name = self.name()?;
                self.bump()?;
                self.bump()?;
                ResultColumn::TableStar(
                    name,
                    Span {
                        start: token.span.start,
                        end: self.last_end,
                    },
                )
            } else {
                let expr = self.expr(0)?;
                let alias = self.alias(true)?;
                ResultColumn::Expr { expr, alias }
            };
            columns.push(column);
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
        let group_by = if self.eat("GROUP")? {
            self.expect("BY")?;
            self.expr_list(false)?
        } else {
            Vec::new()
        };
        let having = self.optional_expr("HAVING")?;
        if self.schema_loading && self.at("WINDOW")? {
            self.schema_extension("window functions")?;
            self.bump()?;
            loop {
                self.name()?;
                self.expect("AS")?;
                self.window_spec()?;
                if !self.eat(",")? {
                    break;
                }
            }
        }
        Ok(SelectCore::Select(Box::new(SelectQuery {
            distinct,
            explicit_all,
            columns,
            from,
            where_clause,
            group_by,
            having,
        })))
    }
    pub(super) fn window_spec(&mut self) -> Result<()> {
        self.expect("(")?;
        let token = self.peek()?;
        if !["PARTITION", "ORDER", "RANGE", "ROWS", "GROUPS", ")"]
            .iter()
            .any(|s| token.is(s))
            && Self::is_name(&token, false, false)
        {
            self.name()?;
        }
        if self.eat("PARTITION")? {
            self.expect("BY")?;
            self.expr_list(false)?;
        }
        if self.eat("ORDER")? {
            self.expect("BY")?;
            self.ordering_terms(true)?;
        }
        if self.eat("RANGE")? || self.eat("ROWS")? || self.eat("GROUPS")? {
            if self.eat("BETWEEN")? {
                self.window_bound()?;
                self.expect("AND")?;
                self.window_bound()?;
            } else {
                self.window_bound()?;
            }
            if self.eat("EXCLUDE")? {
                if self.eat("CURRENT")? {
                    self.expect("ROW")?;
                } else if self.eat("NO")? {
                    self.expect("OTHERS")?;
                } else if !self.eat("GROUP")? {
                    self.expect("TIES")?;
                }
            }
        }
        self.expect(")")?;
        Ok(())
    }
    fn window_bound(&mut self) -> Result<()> {
        if self.eat("CURRENT")? {
            self.expect("ROW")?;
            return Ok(());
        }
        if !self.eat("UNBOUNDED")? {
            self.expr(0)?;
        }
        if !self.eat("PRECEDING")? {
            self.expect("FOLLOWING")?;
        }
        Ok(())
    }
    fn order_by_limit(&mut self) -> Result<(Vec<OrderingTerm>, Option<Limit>)> {
        let order_by = if self.eat("ORDER")? {
            self.expect("BY")?;
            self.ordering_terms(true)?
        } else {
            Vec::new()
        };
        let limit = if self.eat("LIMIT")? {
            let mut count = self.expr(0)?;
            let offset = if self.eat("OFFSET")? {
                Some(self.expr(0)?)
            } else if self.eat(",")? {
                let old = count;
                count = self.expr(0)?;
                Some(old)
            } else {
                None
            };
            Some(Limit { count, offset })
        } else {
            None
        };
        Ok((order_by, limit))
    }
    pub(super) fn ordering_terms(&mut self, allow_nulls: bool) -> Result<Vec<OrderingTerm>> {
        let mut terms = Vec::new();
        loop {
            let expr = self.expr(0)?;
            let order = self.sort_order()?;
            let nulls = if allow_nulls && self.eat("NULLS")? {
                if self.eat("FIRST")? {
                    Some(NullOrder::First)
                } else {
                    self.expect("LAST")?;
                    Some(NullOrder::Last)
                }
            } else {
                None
            };
            terms.push(OrderingTerm { expr, order, nulls });
            if !self.eat(",")? {
                break;
            }
        }
        Ok(terms)
    }
    pub(super) fn parse_from_list(&mut self) -> Result<Vec<FromItem>> {
        self.enter()?;
        let result = self.parse_from_inner();
        self.depth -= 1;
        result
    }
    fn parse_from_inner(&mut self) -> Result<Vec<FromItem>> {
        let mut items = Vec::new();
        let mut join = None;
        loop {
            let start = self.token(0)?.span.start;
            let source = if self.eat("(")? {
                let source = if self.at("SELECT")?
                    || self.at("VALUES")?
                    || (self.schema_loading && self.at("WITH")?)
                {
                    TableSource::Subquery(Box::new(self.select()?))
                } else {
                    TableSource::Group(self.parse_from_list()?)
                };
                self.expect(")")?;
                source
            } else {
                let table = self.qualified_name()?;
                if self.at("(")? {
                    self.schema_extension("table-valued functions")?;
                    self.bump()?;
                    self.expr_list(true)?;
                    self.expect(")")?;
                }
                TableSource::Table(table)
            };
            let alias = self.alias(true)?;
            let indexed = self.indexed()?;
            let constraint = if self.eat("ON")? {
                Some(JoinConstraint::On(self.expr(0)?))
            } else if self.eat("USING")? {
                self.expect("(")?;
                let names = self.name_list()?;
                self.expect(")")?;
                Some(JoinConstraint::Using(names))
            } else {
                None
            };
            if join.is_none()
                && let Some(constraint) = &constraint
            {
                let clause = match constraint {
                    JoinConstraint::On(_) => "ON",
                    JoinConstraint::Using(_) => "USING",
                };
                let message = format!("a JOIN clause is required before {clause}");
                self.join_error = Some((self.pos, error(message)));
            }
            // SQLite rejects ON/USING on a NATURAL join while preparing (sqlite3ProcessJoin);
            // retain them for that diagnostic rather than losing syntax.
            items.push(FromItem {
                source,
                alias,
                indexed,
                join,
                constraint,
                span: Span {
                    start,
                    end: self.last_end,
                },
            });
            join = if self.eat(",")? {
                Some(Join {
                    kind: JoinKind::Comma,
                    natural: false,
                })
            } else if self.eat("JOIN")? {
                Some(Join {
                    kind: JoinKind::Inner,
                    natural: false,
                })
            } else {
                let mut modifiers = Vec::new();
                loop {
                    let token = self.peek()?;
                    if ![
                        "NATURAL", "LEFT", "OUTER", "INNER", "CROSS", "RIGHT", "FULL",
                    ]
                    .iter()
                    .any(|s| token.is(s))
                    {
                        break;
                    }
                    modifiers.push(self.bump()?.text.to_ascii_uppercase());
                    if modifiers.len() >= 3 {
                        break;
                    }
                }
                if modifiers.is_empty() {
                    None
                } else {
                    self.expect("JOIN")?;
                    if modifiers.iter().any(|m| m == "RIGHT" || m == "FULL") {
                        self.schema_extension("RIGHT/FULL JOIN")?;
                    }
                    let natural = modifiers.iter().any(|m| m == "NATURAL");
                    let left = modifiers
                        .iter()
                        .any(|m| m == "LEFT" || m == "RIGHT" || m == "FULL");
                    let inner = modifiers.iter().any(|m| m == "INNER");
                    let cross = modifiers.iter().any(|m| m == "CROSS");
                    if (left && (inner || cross))
                        || (!left && modifiers.iter().any(|m| m == "OUTER"))
                    {
                        return Err(error(format!("unknown join type: {}", modifiers.join(" "))));
                    }
                    Some(Join {
                        kind: if left {
                            JoinKind::Left
                        } else if cross {
                            JoinKind::Cross
                        } else {
                            JoinKind::Inner
                        },
                        natural,
                    })
                }
            };
            if join.is_none() {
                break;
            }
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compound_limit_and_joins() {
        let stmt=parse_one("SELECT a FROM t NATURAL LEFT JOIN u UNION ALL SELECT 2 ORDER BY 1 NULLS FIRST LIMIT 2,5").unwrap().unwrap().0;
        let StmtKind::Select(select) = stmt.kind else {
            panic!()
        };
        assert_eq!(select.compounds[0].0, CompoundOp::UnionAll);
        assert!(select.limit.unwrap().offset.is_some());
        let SelectCore::Select(query) = select.first else {
            panic!()
        };
        assert_eq!(
            query.from[1].join,
            Some(Join {
                kind: JoinKind::Left,
                natural: true
            })
        );
    }
    #[test]
    fn lone_join_constraint() {
        // Reported once the parser accepts the token after the term, as SQLite's grammar does.
        for (sql, message) in [
            (
                "SELECT * FROM t ON 1",
                "a JOIN clause is required before ON",
            ),
            (
                "SELECT * FROM t USING (c) WHERE 1",
                "a JOIN clause is required before USING",
            ),
            (
                "SELECT * FROM (t ON 1)",
                "a JOIN clause is required before ON",
            ),
            ("SELECT * FROM t ON 1 x", "near \"x\": syntax error"),
            ("SELECT (SELECT 1 FROM t ON 1;", "near \";\": syntax error"),
        ] {
            assert_eq!(parse_one(sql).unwrap_err().message, message, "{sql}");
        }
        assert!(parse_one("SELECT * FROM t, u ON 1").is_ok());
        assert!(parse_one("SELECT * FROM t NATURAL JOIN u ON 1").is_ok());
    }
}
