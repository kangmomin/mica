use mica_engine::{Connection, Step, Value};

fn counts(sql: &str, bindings: &[i64]) -> Vec<Vec<Value>> {
    let db = Connection::open_in_memory().unwrap();
    for sql in [
        "CREATE TABLE t(g,x)",
        "INSERT INTO t VALUES('a',1),('a',1),('b',2)",
    ] {
        let (mut stmt, _) = db.prepare(sql).unwrap().unwrap();
        assert_eq!(stmt.step().unwrap(), Step::Done);
    }
    let (mut stmt, _) = db.prepare(sql).unwrap().unwrap();
    assert_eq!(stmt.parameter_count(), bindings.len());
    for (i, &value) in bindings.iter().enumerate() {
        stmt.bind(i + 1, Value::Integer(value)).unwrap();
    }
    let mut rows = Vec::new();
    while stmt.step().unwrap() == Step::Row {
        rows.push(
            (0..stmt.column_count())
                .map(|i| stmt.column(i).unwrap().to_owned())
                .collect(),
        );
    }
    rows
}

#[test]
fn anonymous_filter_parameters_do_not_merge_star_and_empty_calls() {
    // CR2 logic #2 / architecture #2. Pinned O2 with bindings (1,0) and
    // (0,1), respectively, gives a|2 then b|1, as does base. SQLite numbers
    // anonymous parameters before comparing them (sqlite3.c:109651,114343).
    for (sql, bindings) in [
        (
            "SELECT g,count(*) FILTER (WHERE ?) FROM t GROUP BY g
             ORDER BY count() FILTER (WHERE ?),g",
            [1, 0],
        ),
        (
            "SELECT g,count(*) FILTER (WHERE x>?) FROM t GROUP BY g
             ORDER BY count() FILTER (WHERE x>?)",
            [0, 1],
        ),
    ] {
        assert_eq!(
            counts(sql, &bindings),
            vec![
                vec![Value::text("a"), Value::Integer(2)],
                vec![Value::text("b"), Value::Integer(1)],
            ],
            "{sql}"
        );
    }
}

#[test]
fn repeated_filter_parameter_references_keep_their_binding() {
    // Controls: both FILTERs use the same slot, so O2 and base sort b before a.
    for parameter in ["?1", ":threshold"] {
        let sql = format!(
            "SELECT g,count(*) FILTER (WHERE x>{parameter}) FROM t GROUP BY g
             ORDER BY count() FILTER (WHERE x>{parameter})"
        );
        assert_eq!(
            counts(&sql, &[0]),
            vec![
                vec![Value::text("b"), Value::Integer(1)],
                vec![Value::text("a"), Value::Integer(2)],
            ]
        );
    }
}
