CREATE TABLE a(i INTEGER, t TEXT, r REAL, n NUMERIC, b BLOB, x);
INSERT INTO a VALUES ('123', 123, '1.5', '1e3', '12', '12');
INSERT INTO a VALUES ('abc', 1.25, 7, '3.0', 4, 4.0);
INSERT INTO a VALUES (' 42 ', x'41', '  8  ', '0x10', 'x', ' 7');
INSERT INTO a VALUES (1.0, NULL, 2, '9223372036854775807', NULL, '-0');
INSERT INTO a VALUES ('1.5e2', 'z', '1e400', '1.0', 1.0, 1e2);
SELECT typeof(i), i, typeof(t), t, typeof(r), r, typeof(n), n, typeof(b), b, typeof(x), x FROM a;
CREATE TABLE d(v1 INT, v2 CHARACTER(20), v3 VARCHAR(255), v4 NCHAR(55), v5 CLOB, v6 DOUBLE, v7 FLOAT,
  v8 DOUBLE PRECISION, v9 DECIMAL(10,5), v10 BOOLEAN, v11 DATE, v12 STRINGINT, v13 FLOATING POINT, v14 TINYINT);
INSERT INTO d VALUES ('5','5','5','5','5','5','5','5','5','5','5','5','5','5');
SELECT typeof(v1), typeof(v2), typeof(v3), typeof(v4), typeof(v5), typeof(v6), typeof(v7), typeof(v8), typeof(v9),
  typeof(v10), typeof(v11), typeof(v12), typeof(v13), typeof(v14) FROM d;
SELECT i = '123', t = 123, n = '1000', x = 12 FROM a WHERE rowid = 1;
SELECT count(*) FROM a WHERE i > 100;
SELECT count(*) FROM a WHERE t > 100;
