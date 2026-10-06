use mica_sql::parse_one;

#[test]
fn upsert_grammar_retains_clauses() {
    for sql in [
        "INSERT INTO t AS x(a,b) VALUES(1,2) ON CONFLICT(a DESC) WHERE a>0 DO UPDATE SET b=excluded.b WHERE x.b<excluded.b",
        "INSERT INTO t VALUES(1) ON CONFLICT(a) DO NOTHING ON CONFLICT DO NOTHING",
        "INSERT INTO t SELECT 1 WHERE 1 ON CONFLICT(a) DO NOTHING",
        "INSERT INTO t VALUES(1) ON CONFLICT DO UPDATE SET (a,b)=(2,3)",
    ] {
        assert!(parse_one(sql).is_ok(), "{sql}");
    }
}

#[test]
fn upsert_grammar_rejects_default_and_clause_after_targetless() {
    for sql in [
        "INSERT INTO t DEFAULT VALUES ON CONFLICT DO NOTHING",
        "INSERT INTO t VALUES(1) ON CONFLICT DO NOTHING ON CONFLICT(a) DO NOTHING",
    ] {
        assert_eq!(
            parse_one(sql).unwrap_err().message,
            "near \"ON\": syntax error"
        );
    }
}

#[test]
fn upsert_trigger_body_remains_unsupported() {
    let sql = "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO t VALUES(1) ON CONFLICT DO NOTHING; END";
    assert_eq!(
        parse_one(sql).unwrap_err().message,
        "unsupported syntax: UPSERT ON CONFLICT"
    );
}

#[test]
fn upsert_before_fold_counters_are_local() {
    use mica_sql::ast::*;
    for (fragment, parameter, target_query, update_query) in [
        (
            "ON CONFLICT(a) WHERE 0 AND ? DO NOTHING",
            true,
            false,
            false,
        ),
        (
            "ON CONFLICT(a) WHERE (SELECT 1) IN () DO NOTHING",
            false,
            true,
            false,
        ),
        ("ON CONFLICT(a) WHERE a IN q DO NOTHING", false, true, false),
        (
            "ON CONFLICT(a) DO UPDATE SET a=0 AND (SELECT 1)",
            false,
            false,
            true,
        ),
        (
            "ON CONFLICT(a) DO UPDATE SET a=(SELECT 1) IN ()",
            false,
            false,
            true,
        ),
        (
            "ON CONFLICT(a) DO UPDATE SET a=1 WHERE 0 AND EXISTS(SELECT 1)",
            false,
            false,
            true,
        ),
        (
            "ON CONFLICT(a,?) DO UPDATE SET a=excluded.a",
            false,
            false,
            false,
        ),
        ("ON CONFLICT(a,(SELECT 1)) DO NOTHING", false, false, false),
    ] {
        let (stmt, _) = parse_one(&format!("INSERT INTO t VALUES((SELECT ?)) {fragment}"))
            .unwrap()
            .unwrap();
        let StmtKind::Insert(insert) = stmt.kind else {
            panic!()
        };
        let clause = &insert.upsert[0];
        assert_eq!(
            (
                clause.target_where_has_parameter,
                clause.target_where_has_subquery,
                clause.do_update_has_subquery
            ),
            (parameter, target_query, update_query),
            "{fragment}"
        );
    }
}
