use mica_sql::{parse_all, parse_one, schema_sql, schema_sql_ctas};
use mica_types::Affinity;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn oracle(sql: &str) -> std::process::Output {
    Command::new(root().join(".oracles/build/sqlite3"))
        .args(["-batch", ":memory:", sql])
        .output()
        .expect("build pinned O2 first")
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

#[test]
fn accepted_and_rejected_sqlite_grammar() {
    let setup = "CREATE TABLE t(a,b,c);CREATE TABLE u(a,b,c);CREATE VIEW v AS SELECT * FROM t;";
    let accepted = [
        "SELECT 1.",
        "SELECT .5,1e-3,0xffff,0x8000000000000000",
        "SELECT ?1, :name, @name, $name, $a::b(c), ?32766",
        "SELECT 'a''b', \"missing\", [a], `b` FROM t",
        "SELECT TRUE,FALSE,t.a FROM t",
        "SELECT a IS DISTINCT FROM b,a IS NOT DISTINCT FROM b FROM t",
        "SELECT -9223372036854775808,9223372036854775808",
        "SELECT a NOT IN (),(a,b,c) IN t, (a,b,c) IN main.t,a IN (SELECT a FROM u) FROM t",
        "SELECT a BETWEEN b=1 AND c=2 FROM t",
        "SELECT a NOT LIKE 'x%' ESCAPE '!' FROM t",
        "SELECT a NOT NULL,a ISNULL,a NOTNULL FROM t",
        "SELECT CASE WHEN a THEN b WHEN b THEN c END, CASE a WHEN 1 THEN 2 ELSE 3 END FROM t",
        "SELECT CAST(a AS VARCHAR(10)), CAST(a AS DOUBLE PRECISION),CAST(a AS) FROM t",
        "SELECT EXISTS(SELECT 1), (SELECT 1), (1,2)=(1,2)",
        "SELECT sum(DISTINCT a ORDER BY b DESC) FILTER (WHERE c) FROM t",
        "SELECT count(*), coalesce(a,b,1) FROM t",
        "SELECT 1 AS abort,2 abort",
        "SELECT 1 AS left",
        "SELECT 1 AS window",
        "SELECT 1 over",
        "SELECT 1 filter",
        "SELECT t.* FROM t NATURAL LEFT OUTER JOIN u",
        "SELECT t.a FROM t LEFT JOIN u ON t.a=u.a",
        "SELECT * FROM (t JOIN u USING(a))",
        "SELECT * FROM (SELECT 1) AS x CROSS JOIN (VALUES(1),(2)) y",
        "SELECT a FROM t WHERE a GROUP BY a HAVING a ORDER BY a COLLATE nocase DESC NULLS LAST LIMIT 2,3",
        "SELECT 1 UNION ALL SELECT 2 INTERSECT SELECT 3 EXCEPT SELECT 4 ORDER BY 1 LIMIT 4 OFFSET 0",
        "VALUES(1,2),(3,4)",
        "VALUES(1) UNION SELECT 2",
        "SELECT 1 UNION VALUES(2)",
        "CREATE TABLE z(a VARCHAR(10),b DECIMAL(10,2),c DOUBLE PRECISION,d \"\",e 'a b')",
        "CREATE TABLE z(a PRIMARY KEY DESC ON CONFLICT IGNORE,b NOT NULL ON CONFLICT FAIL,c UNIQUE ON CONFLICT REPLACE,d DEFAULT -1,e DEFAULT('a'||'b'),f DEFAULT foo,g DEFAULT TRUE,h CHECK(h>0) COLLATE nocase)",
        "CREATE TABLE z(a CONSTRAINT nn NOT NULL,b REFERENCES t(a) ON UPDATE CASCADE ON DELETE SET NULL MATCH simple NOT DEFERRABLE INITIALLY IMMEDIATE)",
        "CREATE TABLE z(a,b,CONSTRAINT pk PRIMARY KEY(a DESC,b ASC) ON CONFLICT ABORT,UNIQUE(b),CHECK(a>=0) ON CONFLICT FAIL,FOREIGN KEY(b) REFERENCES t(a) DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE z(a,b,CHECK(a) UNIQUE(b))",
        "CREATE TABLE z(a CONSTRAINT x)",
        "CREATE TABLE z(a CONSTRAINT x CONSTRAINT y NOT NULL)",
        "CREATE TABLE z(a,CONSTRAINT x)",
        "UPDATE t SET a == 1",
        "PRAGMA cache_size == 123",
        "CREATE TABLE z AS SELECT * FROM t",
        "CREATE TEMPORARY TABLE z(a)",
        "CREATE INDEX i ON t(a COLLATE nocase DESC,b+1) WHERE a IS NOT NULL",
        "CREATE UNIQUE INDEX IF NOT EXISTS main.i ON t(a)",
        "CREATE TEMP VIEW w(x,y) AS SELECT 1,2",
        "CREATE VIEW w AS SELECT * FROM t",
        "CREATE TRIGGER tr BEFORE INSERT ON t BEGIN UPDATE t SET a=new.a; DELETE FROM u WHERE a=old.a; INSERT INTO u VALUES(1,2,3); SELECT RAISE(IGNORE); END",
        "CREATE TRIGGER tr INSTEAD OF UPDATE OF a,b ON v FOR EACH ROW WHEN new.a BEGIN SELECT RAISE(ABORT,'bad'); END",
        "CREATE TRIGGER tr UPDATE ON t BEGIN SELECT 1; END",
        "INSERT OR FAIL INTO t(a,b) VALUES(1,2),(3,4)",
        "REPLACE INTO t DEFAULT VALUES",
        "INSERT INTO t SELECT * FROM u",
        "UPDATE OR REPLACE t AS x SET a=1,(b,c)=(2,3) WHERE x.a",
        "UPDATE t SET a=u.a FROM u WHERE t.b=u.b",
        "DELETE FROM t AS x WHERE x.a",
        "PRAGMA main.cache_size=-123",
        "PRAGMA table_info('t')",
        "PRAGMA foreign_keys=ON",
        "PRAGMA journal_mode=DELETE",
        "PRAGMA cache_size(+123)",
        "BEGIN EXCLUSIVE TRANSACTION label",
        "COMMIT TRANSACTION",
        "ROLLBACK TRANSACTION",
        "END TRANSACTION",
        "DROP TABLE IF EXISTS missing",
        "DROP VIEW IF EXISTS missing",
        "DROP INDEX IF EXISTS missing",
        "DROP TRIGGER IF EXISTS missing",
        "REINDEX",
        "REINDEX t",
        "EXPLAIN SELECT * FROM t",
        "EXPLAIN QUERY PLAN SELECT * FROM t",
        "SELECT 1 /* unterminated",
        "\u{feff}SELECT 1; --rest",
    ];
    let mut counted = 0;
    for sql in accepted {
        let transaction = matches!(
            sql,
            "COMMIT TRANSACTION" | "ROLLBACK TRANSACTION" | "END TRANSACTION"
        );
        let output = oracle(&format!(
            "{setup}{}{sql}",
            if transaction { "BEGIN;" } else { "" }
        ));
        assert!(
            output.status.success(),
            "invalid accepted fixture: {sql}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            parse_one(sql).is_ok(),
            "O2 accepted: {sql}; {:?}",
            parse_one(sql)
        );
        counted += 1;
    }
    let rejected = [
        "SELECT",
        "SELECT FROM",
        "SELECT 1,",
        "SELECT (1",
        "SELECT !",
        "SELECT 'abc",
        "SELECT X'1'",
        "SELECT 1e",
        "SELECT 1.0abc",
        "SELECT [abc",
        "SELECT * FROM",
        "SELECT * FROM t LEFT JOIN",
        "SELECT 1 ORDER 1",
        "SELECT 1 LIMIT",
        "SELECT CASE WHEN 1 THEN END",
        "SELECT CAST(1 INTEGER)",
        "SELECT 1 IN (1,)",
        "SELECT 1 BETWEEN 2",
        "SELECT * FROM t USING(a,)",
        "CREATE TABLE z()",
        "CREATE TABLE z(a,)",
        "CREATE TABLE z(a VARCHAR())",
        "CREATE TABLE z(a DEFAULT abs(1))",
        "CREATE INDEX i ON t()",
        "CREATE VIEW w AS",
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN END",
        "INSERT INTO t VALUES()",
        "INSERT INTO t VALUES(1,)",
        "UPDATE t SET",
        "UPDATE t SET a=",
        "DELETE t",
        "PRAGMA x=",
        "BEGIN IMMEDIATE EXCLUSIVE",
        "SELECT 1 UNION ALL",
        "VALUES(1) ORDER BY 1",
        "PRAGMA x=+'a'",
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN UPDATE t AS x SET a=1; END",
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN DELETE FROM t AS x; END",
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO t AS x VALUES(1,2,3); END",
    ];
    for sql in rejected {
        let output = oracle(&format!("{setup}{sql}"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success()
                && (stderr.contains("syntax error")
                    || stderr.contains("incomplete input")
                    || stderr.contains("unrecognized token")),
            "invalid rejection fixture: {sql}: {stderr}"
        );
        assert!(parse_one(sql).is_err(), "O2 rejected syntax: {sql}");
        counted += 1;
    }
    eprintln!("O2 grammar cases: {counted}");
}

#[test]
fn keyword_contexts_match_sqlite() {
    let source =
        fs::read_to_string(root().join(".oracles/sqlite-amalgamation-3450100/sqlite3.c")).unwrap();
    let fallback = source
        .split("static const YYCODETYPE yyFallback[] = {")
        .nth(1)
        .unwrap()
        .split("};")
        .next()
        .unwrap();
    let mut words = fallback
        .lines()
        .filter_map(|line| {
            line.split_once("/*")
                .and_then(|(_, s)| s.split_once("=>").map(|(a, _)| a.trim().to_owned()))
        })
        .filter(|s| s.chars().all(|c| c.is_ascii_alphabetic() || c == '_'))
        .collect::<Vec<_>>();
    words.extend(
        [
            "LEFT",
            "RIGHT",
            "FULL",
            "CROSS",
            "INNER",
            "NATURAL",
            "OUTER",
            "TEMPORARY",
            "LIKE",
            "GLOB",
            "REGEXP",
            "CURRENT_DATE",
            "CURRENT_TIME",
            "CURRENT_TIMESTAMP",
            "STRICT",
            "TRUE",
            "FALSE",
        ]
        .map(str::to_owned),
    );
    let mut count = 0;
    let mut differences = Vec::new();
    for word in words {
        for sql in [
            format!("CREATE TABLE {word}(x)"),
            format!("CREATE TABLE t({word})"),
            format!("CREATE TABLE t(a {word})"),
            format!("SELECT 1 AS {word}"),
            format!("SELECT 1 {word}"),
            format!("SELECT 1 COLLATE {word}"),
            format!("SELECT {word} FROM (SELECT 1 AS \"{word}\")"),
        ] {
            let output = oracle(&sql);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let parsed = parse_one(&sql);
            let syntax_error = stderr.contains("syntax error")
                || stderr.contains("incomplete input")
                || stderr.contains("unrecognized token");
            if (output.status.success() && parsed.is_err()) || (syntax_error && parsed.is_ok()) {
                differences.push(format!("{sql}: O2 {stderr}, Mica {parsed:?}"));
            }
            count += 1;
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    eprintln!("O2 keyword contexts: {count}");
}

#[test]
fn declared_type_text_matches_sqlite() {
    for declared in [
        "int",
        "integer",
        "real",
        "any",
        "text",
        "blob",
        "double  precision",
        "varchar ( 10 )",
        "text /*comment*/ bob",
        "\"double\" INT",
        "\"INT\"(10)",
        "'double precision'",
        "\"\"",
        "generated",
        "foo generated always",
    ] {
        let sql = format!("CREATE TABLE t(a {declared})");
        let statement = parse_one(&sql).unwrap().unwrap().0;
        let mica_sql::ast::StmtKind::CreateTable(table) = statement.kind else {
            panic!()
        };
        let mica_sql::ast::TableBody::Columns { columns, .. } = table.body else {
            panic!()
        };
        let output = oracle(&format!(
            "{sql};SELECT hex(type) FROM pragma_table_info('t')"
        ));
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual = &columns[0].type_name.as_ref().unwrap().name;
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            hex(actual.as_bytes()),
            "{declared}"
        );
    }
}

#[test]
fn schema_text_matches_sqlite() {
    let cases = [
        "create table z(a integer)",
        " CREATE\nTABLE IF NOT EXISTS \"z\" ( a VARCHAR(10), b DEFAULT 'hello' );",
        "create temporary table if not exists temp.[z](a)",
        "create table main.`z` (a) /* trailing */ ;",
        "create table /*head*/ main.\"z\" /*body*/ (a DEFAULT (1 + 2),b CHECK(b>0)) --tail\n;",
        "create unique index if not exists main.i on t(a COLLATE nocase DESC) /*tail*/ ;",
        "create index i on t(a) where a > 1 /*tail*/;",
        "create index i on t(a)  ",
        "create view if not exists main.vv(x) as select a from t  ;",
        "create view vv as select 1 /*tail*/;",
        "create view vv as select 1 --tail\n",
        "create temp view vv as select 1",
        "create trigger tr after insert on t begin select new.a; end /*tail*/;",
        "create trigger main.tr after insert on t begin select 1; end;",
        "create temp trigger tr after insert on t begin select 1; select 2; end",
        "create table 'z'(a \"double precision\" default -1)",
    ];
    for sql in cases {
        let (stmt, _) = parse_one(sql).unwrap().unwrap();
        let result = schema_sql(sql, &stmt).unwrap();
        let output = oracle(&format!(
            "CREATE TABLE t(a); {sql}; SELECT hex(sql) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' AND name!='t' UNION ALL SELECT hex(sql) FROM sqlite_temp_schema WHERE name NOT LIKE 'sqlite_%';"
        ));
        assert!(
            output.status.success(),
            "{sql}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            hex(result.as_bytes()),
            "{sql}; Mica: {result}"
        );
    }
    for (table, columns, select) in [
        ("x", vec![("a".into(), Affinity::Blob)], "SELECT 1 a"),
        (
            "x",
            vec![
                ("a".into(), Affinity::Integer),
                ("b".into(), Affinity::Text),
                ("c".into(), Affinity::Numeric),
                ("d".into(), Affinity::Real),
            ],
            "SELECT CAST(1 AS INTEGER) a,CAST(1 AS TEXT) b,CAST(1 AS NUMERIC) c,CAST(1 AS REAL) d",
        ),
        (
            "long table name",
            vec![
                ("a very long column name".into(), Affinity::Text),
                ("select".into(), Affinity::Blob),
            ],
            "SELECT CAST('x' AS TEXT) AS 'a very long column name',1 AS 'select'",
        ),
    ] {
        let output = oracle(&format!(
            "CREATE TABLE \"{table}\" AS {select};SELECT hex(sql) FROM sqlite_schema;"
        ));
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            hex(schema_sql_ctas(table, &columns).unwrap().as_bytes())
        );
    }
    eprintln!("O2 schema cases: {}", cases.len() + 3);
}

fn files(path: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|x| x == "test") {
            out.push(path);
        }
    }
}
fn slt_statements(text: &str, limit: usize) -> Vec<String> {
    let mut lines = text.lines();
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        if line.starts_with("statement ") || line.starts_with("query ") {
            let mut sql = String::new();
            for line in lines.by_ref() {
                if line.is_empty() || line == "----" {
                    break;
                }
                sql.push_str(line);
                sql.push('\n');
            }
            if !sql.trim().is_empty() {
                out.push(sql);
            }
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

#[test]
fn pinned_sqllogictest_sample() {
    let base = root().join(".oracles/sqllogictest/test");
    let mut paths = Vec::new();
    files(&base, &mut paths);
    paths.sort();
    assert!(!paths.is_empty());
    let selected = paths
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            i % (paths.len() / 60).max(1) == 0
                || p.parent() == Some(base.as_path())
                || p.to_string_lossy().contains("/evidence/")
        })
        .map(|(_, p)| p)
        .collect::<Vec<_>>();
    let mut checked = 0;
    let mut unsupported_count = 0;
    for path in &selected {
        let statements = slt_statements(&fs::read_to_string(path).unwrap(), 120);
        let mut script = String::from(".bail off\n");
        let mut line = 2;
        let mut starts = Vec::new();
        for sql in &statements {
            starts.push(line);
            script.push_str(sql);
            script.push_str(";\n");
            line += sql.lines().count() + 1;
        }
        let mut child = Command::new(root().join(".oracles/build/sqlite3"))
            .args(["-batch", ":memory:"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || stdin.write_all(script.as_bytes()).unwrap());
        let output = child.wait_with_output().unwrap();
        writer.join().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let errors = stderr
            .lines()
            .filter_map(|s| {
                let (_, rest) = s.split_once("error near line ")?;
                let (number, message) = rest.split_once(':')?;
                Some((number.parse::<usize>().ok()?, message.to_owned()))
            })
            .collect::<Vec<_>>();
        for (i, sql) in statements.iter().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(line);
            let error = errors.iter().find(|(n, _)| *n >= starts[i] && *n < end);
            let parsed = parse_all(sql);
            if parsed
                .as_ref()
                .is_err_and(|e| e.message.starts_with("unsupported syntax:"))
            {
                unsupported_count += 1;
                continue;
            }
            if let Some((_, message)) = error {
                if message.contains("syntax error")
                    || message.contains("incomplete input")
                    || message.contains("unrecognized token")
                {
                    assert!(
                        parsed.is_err(),
                        "{}: O2 rejects {sql}: {message}",
                        path.display()
                    );
                    checked += 1;
                }
            } else {
                assert!(
                    parsed.is_ok(),
                    "{}: O2 accepts {sql}: {parsed:?}",
                    path.display()
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 1000);
    eprintln!(
        "O2 sqllogictest: {checked} statements across {} files; {unsupported_count} explicitly unsupported",
        selected.len()
    );
}
