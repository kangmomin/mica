//! Independent subqueries are evaluated once per execution (SQLite's OP_Once), so a prepared
//! statement that runs again -- after `reset`, or after it finished -- must see new inputs.
use mica_engine::{Connection, Statement, Step, Value};

fn run(db: &Connection, sql: &str) {
    let mut tail = sql;
    while let Some((mut statement, used)) = db.prepare(tail).unwrap() {
        while statement.step().unwrap() == Step::Row {}
        tail = &tail[used..];
    }
}

fn rows(statement: &mut Statement<'_>) -> Vec<Vec<Value>> {
    let mut rows = Vec::new();
    while statement.step().unwrap() == Step::Row {
        rows.push(
            (0..statement.column_count())
                .map(|i| statement.column(i).unwrap().to_owned())
                .collect(),
        );
    }
    rows
}

fn ints(values: &[i64]) -> Vec<Vec<Value>> {
    vec![values.iter().map(|&v| Value::Integer(v)).collect()]
}

#[test]
fn reexecuted_statements_see_new_subquery_inputs() {
    for index in ["", "CREATE INDEX by ON b(y);"] {
        let db = Connection::open_in_memory().unwrap();
        run(
            &db,
            &format!(
                "CREATE TABLE a(x); CREATE TABLE b(y); {index}
                 INSERT INTO a VALUES(1),(2),(3); INSERT INTO b VALUES(1);"
            ),
        );
        let (mut q, _) = db
            .prepare(
                "SELECT count(*), (SELECT count(*) FROM b), EXISTS(SELECT 1 FROM b WHERE y = 3)
                 FROM a WHERE x IN (SELECT y FROM b)",
            )
            .unwrap()
            .unwrap();
        assert_eq!(rows(&mut q), ints(&[1, 1, 0]));
        run(&db, "INSERT INTO b VALUES(2),(3)");
        q.reset();
        assert_eq!(rows(&mut q), ints(&[3, 3, 1]));
        // A finished statement starts a new execution on its next step.
        run(&db, "DELETE FROM b WHERE y = 1");
        assert_eq!(rows(&mut q), ints(&[2, 2, 1]));

        let (mut p, _) = db
            .prepare("SELECT count(*) FROM a WHERE x IN (SELECT y FROM b WHERE y > ?1)")
            .unwrap()
            .unwrap();
        p.bind(1, Value::Integer(0)).unwrap();
        assert_eq!(rows(&mut p), ints(&[2]));
        p.reset();
        p.bind(1, Value::Integer(2)).unwrap();
        assert_eq!(rows(&mut p), ints(&[1]));
    }
}
