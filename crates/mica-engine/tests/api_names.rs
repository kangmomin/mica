use mica_engine::{Connection, Step};

#[test]
fn derived_column_names_strip_suffixes_and_compare_ascii_case_insensitively() {
    let db = Connection::open_in_memory().unwrap();
    for (columns, expected) in [
        ("1 a,2 a,3 AS 'a:1',4 A", vec!["a", "a:1", "a:2", "A:3"]),
        (
            "1 AS 'a:9',2 AS 'a:9',3 AS 'a:1'",
            vec!["a:9", "a:1", "a:2"],
        ),
        ("1 AS 'a:',2 AS 'a:'", vec!["a:", "a:1"]),
        ("1 AS ':1',2 AS ':1'", vec![":1", ":2"]),
        (
            "1 A,2 AS 'a:001',3 AS 'a:1',4 a",
            vec!["A", "a:001", "a:1", "a:2"],
        ),
        ("1 é,2 É", vec!["é", "É"]),
    ] {
        let (mut stmt, _) = db
            .prepare(&format!("SELECT * FROM (SELECT {columns})"))
            .unwrap()
            .unwrap();
        assert_eq!(
            (0..stmt.column_count())
                .map(|i| stmt.column_name(i).unwrap())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(stmt.step().unwrap(), Step::Row);
        assert_eq!(
            (0..stmt.column_count())
                .map(|i| stmt.column_name(i).unwrap())
                .collect::<Vec<_>>(),
            expected
        );
    }
}
