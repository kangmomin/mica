use mica_engine::{Connection, ResultCode, Step, Value};

#[test]
fn hash_digits_are_internal_register_syntax_but_hash_names_are_parameters() {
    let db = Connection::open_in_memory().unwrap();
    for token in ["#0", "#1", "#123", "#1name", "#01", "#9::suffix"] {
        let error = db.prepare(&format!("SELECT {token}")).err().unwrap();
        assert_eq!(error.code, ResultCode::Error);
        assert_eq!(error.message, format!("near \"{token}\": syntax error"));
    }
    let (mut stmt, _) = db
        .prepare("SELECT #name, #_1, #é, #١, #name")
        .unwrap()
        .unwrap();
    assert_eq!(stmt.parameter_count(), 4);
    for (index, name) in [(1, "#name"), (2, "#_1"), (3, "#é"), (4, "#١")] {
        assert_eq!(stmt.parameter_index(name), Some(index));
        stmt.bind(index, Value::Integer(index as i64)).unwrap();
    }
    assert_eq!(stmt.step().unwrap(), Step::Row);
    for (column, value) in [1, 2, 3, 4, 1].into_iter().enumerate() {
        assert_eq!(
            stmt.column(column).unwrap().to_owned(),
            Value::Integer(value)
        );
    }
}
