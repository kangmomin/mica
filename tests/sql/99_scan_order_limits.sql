-- An ORDER BY led by the rowid of a table without indexes needs no sorter when WHERE names neither
-- the rowid nor a subquery, and min()/max() of that rowid then stops at the first row. SQLite never
-- evaluates the rows past that point; abs(-9223372036854775808) raises an error on them.
CREATE TABLE t(c INT);
INSERT INTO t VALUES (12), (2147483648), (-9223372036854775808);
CREATE TABLE d(c INT);
INSERT INTO d VALUES (-9223372036854775808), (2147483648), (12);
CREATE TABLE u(id INTEGER PRIMARY KEY, c INT);
INSERT INTO u VALUES (1, 12), (2, 2147483648), (3, -9223372036854775808);
CREATE TABLE t2(a INT, b INT);
INSERT INTO t2 VALUES (-9223372036854775808, 0), (12, 1), (-9223372036854775808, 1);
CREATE TABLE r(rowid INT, c INT);
INSERT INTO r VALUES (3, 12), (2, 2147483648), (1, -9223372036854775808);
CREATE TABLE e(c INT);
CREATE TEMP TABLE tt(c INT);
INSERT INTO tt VALUES (12), (2147483648), (-9223372036854775808);
CREATE TABLE pa(a INT, b INT);
INSERT INTO pa VALUES (12, 12), (13, 12);
CREATE TABLE pk(k INT, v INT);
INSERT INTO pk VALUES (12, 12), (12, -9223372036854775808);
CREATE TABLE pz(b INT, c INT);
INSERT INTO pz VALUES (13, 7), (12, 5), (12, 7);
CREATE VIEW vm AS SELECT min(rowid) AS m FROM t WHERE abs(c) > 0;
CREATE TABLE n(i INT);
INSERT INTO n VALUES (0), (1), (2), (3), (4), (5), (6), (7), (8), (9), (10), (11), (12), (13), (14), (15), (16), (17), (18), (19);
CREATE TABLE o(k INT);
INSERT INTO o SELECT 7 FROM n;
CREATE TABLE xs(k INT, c INT);
INSERT INTO xs SELECT 7, CASE WHEN a.i * 20 + b.i = 1 THEN -9223372036854775808 ELSE 12 END FROM n AS a, n AS b ORDER BY a.i, b.i;
CREATE TABLE ga(k INT);
INSERT INTO ga VALUES (12);
CREATE TABLE gx(a INT);
INSERT INTO gx VALUES (12), (13);
CREATE TABLE nn(a INT, b INT NOT NULL);
INSERT INTO nn VALUES (0, 7), (1, 7);
CREATE TABLE nl(a INT, b INT);
INSERT INTO nl VALUES (0, 7), (1, 7);
CREATE TABLE nk(c INT NOT NULL);
INSERT INTO nk VALUES (12), (-9223372036854775808);
CREATE TABLE nj(c INT);
INSERT INTO nj VALUES (12), (-9223372036854775808);
CREATE TABLE tb(k INT, "true" INT, v INT);
INSERT INTO tb VALUES (1, 1, 12), (1, 1, -9223372036854775808);
CREATE TABLE tc(k INT, w INT, v INT);
INSERT INTO tc VALUES (1, 1, 12), (1, 1, -9223372036854775808);
CREATE TABLE nm(a INT, b INT NOT NULL);
INSERT INTO nm VALUES (1, 7), (2, 7);
CREATE TABLE tf(k INT, "false" INT, v INT);
INSERT INTO tf VALUES (0, 0, 12), (0, 0, -9223372036854775808);
-- The scan order is the ORDER BY: names, aliases, result numbers, COLLATE and NULLS.
SELECT abs(c) FROM t ORDER BY rowid LIMIT 2;
SELECT abs(c) FROM d ORDER BY rowid DESC LIMIT 2;
SELECT abs(c) FROM t WHERE c <> 0 ORDER BY rowid LIMIT 2;
SELECT abs(c) FROM u ORDER BY id LIMIT 2;
SELECT abs(c), * FROM u ORDER BY 2 LIMIT 1;
SELECT abs(c) FROM d ORDER BY rowid LIMIT 2 OFFSET 1;
SELECT abs(c) FROM d ORDER BY _rowid_ DESC, c LIMIT 2;
SELECT abs(c) FROM t ORDER BY t.rowid LIMIT 2;
SELECT abs(c) FROM t AS x ORDER BY x.oid LIMIT 2;
SELECT abs(c) FROM t ORDER BY (rowid) LIMIT 2;
SELECT abs(c) FROM t ORDER BY rowid COLLATE NOCASE LIMIT 2;
SELECT abs(c) FROM t ORDER BY rowid NULLS LAST LIMIT 2;
SELECT abs(c) FROM d ORDER BY rowid DESC NULLS FIRST LIMIT 2;
SELECT rowid AS k, abs(c) FROM d ORDER BY 1 DESC LIMIT 2;
SELECT abs(c), rowid AS k FROM d ORDER BY k DESC LIMIT 2;
SELECT abs(c) FROM tt ORDER BY rowid LIMIT 2;
SELECT abs(c) FROM t NOT INDEXED ORDER BY rowid LIMIT 2;
SELECT name FROM sqlite_schema ORDER BY rowid DESC LIMIT 1;
-- Later keys that reference the table or are constant are never evaluated.
SELECT c FROM t ORDER BY rowid, abs(c);
SELECT abs(c) AS k FROM t ORDER BY rowid, k LIMIT 2;
SELECT abs(c) FROM t ORDER BY rowid, c + 1 LIMIT 2;
SELECT abs(c) FROM t ORDER BY rowid, c COLLATE NOCASE LIMIT 2;
SELECT abs(c) FROM t ORDER BY rowid, 'x' LIMIT 2;
SELECT abs(c) FROM t ORDER BY rowid, ? LIMIT 2;
SELECT abs(c) FROM t ORDER BY rowid, NULL LIMIT 2;
SELECT abs(c) FROM t ORDER BY rowid, -1.5 LIMIT 2;
SELECT abs(c) FROM t WHERE abs(c) > 0 ORDER BY rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid LIMIT 1;
SELECT abs(c) FROM t WHERE abs(c) > 0 ORDER BY rowid, c + 1, c + 2, c + 3, c + 4, c + 5, c + 6, c + 7, c + 8, c + 9, c + 10, c + 11, c + 12, c + 13, c + 14, c + 15, c + 16, c + 17, c + 18, c + 19, c + 20, c + 21, c + 22, c + 23, c + 24, c + 25, c + 26, c + 27, c + 28, c + 29, c + 30, c + 31, c + 32, c + 33, c + 34, c + 35, c + 36, c + 37, c + 38, c + 39, c + 40, c + 41, c + 42, c + 43, c + 44, c + 45, c + 46, c + 47, c + 48, c + 49, c + 50, c + 51, c + 52, c + 53, c + 54, c + 55, c + 56, c + 57, c + 58, c + 59, c + 60, c + 61, c + 62 LIMIT 1;
-- Rows before a runtime error are returned.
SELECT abs(c) FROM d ORDER BY rowid DESC;
SELECT abs(c) FROM d ORDER BY rowid DESC LIMIT 3;
SELECT abs(c) FROM t ORDER BY rowid LIMIT -1 OFFSET 1;
SELECT abs(c) FROM d ORDER BY rowid DESC LIMIT -1 OFFSET 1;
-- Below the top level the scan keeps the full evaluation (SQLite may rewrite a subquery together
-- with the enclosing query); in these statements both engines agree.
SELECT 1 WHERE EXISTS (SELECT abs(c) FROM d ORDER BY rowid DESC);
SELECT k FROM ga WHERE k = 12 AND (SELECT s.a FROM gx AS s WHERE s.a IN (s.a, 99, abs(-9223372036854775808)) ORDER BY s.rowid LIMIT 1);
SELECT k FROM ga WHERE k = 12 AND (SELECT min(s.rowid) FROM gx AS s WHERE s.a IN (s.a, 99, abs(-9223372036854775808)));
-- Constant functions are evaluated when first reached; WHERE order is kept.
SELECT c FROM t WHERE c = 12 OR c > abs(-9223372036854775808) ORDER BY rowid LIMIT 1;
SELECT c, CASE WHEN c = 12 THEN 0 ELSE abs(-9223372036854775808) END FROM t ORDER BY rowid LIMIT 1;
SELECT abs(-9223372036854775808) FROM t ORDER BY rowid LIMIT 1 OFFSET 5;
SELECT c FROM t WHERE c IN (12, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE c + 0 <> 5 AND abs(c) > 0 ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE c <> 5 AND abs(c) > 0 ORDER BY rowid LIMIT 1;
SELECT rowid FROM pa WHERE a IN (b, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT rowid FROM pa WHERE b + 0 = 12 AND a IN (b, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT abs(c) || 'x' FROM t ORDER BY rowid LIMIT 2;
-- Null tests SQLite keeps (a nullable column, an expression, COLLATE), a TRUE that names no
-- column, and a one-element IN list holding a column.
SELECT a FROM nl WHERE a IN (b IS NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM nl WHERE a IN (b IS NULL, 99, abs(-9223372036854775808));
SELECT c FROM nj WHERE abs(c) > 0 ORDER BY rowid, (c IS NULL) + length('x') LIMIT 1;
SELECT a FROM nn WHERE a IN ((b + 0) IS NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT rowid, true FROM tc WHERE abs(v) > 0 ORDER BY rowid LIMIT 1;
SELECT rowid FROM tc WHERE k IN (w) AND k IN (k, 99, abs(-9223372036854775808)) AND abs(v) > 0 ORDER BY rowid LIMIT 1;
SELECT rowid FROM tc WHERE abs(v) > 0 ORDER BY rowid, (99 IN (w)) + length('x') LIMIT 1;
-- A COLLATE at a WHERE term's root or inside a comparison keeps the branch evaluation.
SELECT c FROM t WHERE (c = 12 OR abs(-9223372036854775808) > 0) COLLATE BINARY ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE (c <> 12 AND abs(c) > 0) COLLATE BINARY ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE (NOT (c = 2147483648 AND abs(-9223372036854775808) > 0)) COLLATE BINARY ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE c COLLATE BINARY = 12 OR abs(c) > 0 ORDER BY rowid LIMIT 1;
-- Empty tables, LIMIT 0 and OFFSET past the end.
SELECT abs(c) FROM e ORDER BY rowid DESC LIMIT 1;
SELECT abs(c) FROM t ORDER BY rowid LIMIT 0;
SELECT abs(c) FROM t ORDER BY rowid LIMIT 5 OFFSET 5;
SELECT abs(c) FROM t ORDER BY rowid LIMIT 1 OFFSET 1;
-- min()/max() of the rowid stop at the first row that satisfies WHERE.
SELECT max(rowid) FROM d WHERE abs(c) > 0;
SELECT min(id) FROM u WHERE abs(c) > 0;
SELECT min(rowid), min(rowid) + 1 FROM t WHERE abs(c) > 0;
SELECT min(rowid) FROM t WHERE abs(c) > 0 AND c > 100;
SELECT min(rowid) FROM t WHERE abs(c) > 0 AND c + 0 > 100;
SELECT min(rowid) FROM t WHERE abs(c) > 0 LIMIT 1 OFFSET 1;
SELECT max(_rowid_), MAX(oid) FROM d WHERE abs(c) > 0;
SELECT max(d.rowid) FROM d WHERE abs(c) > 0;
SELECT max((rowid)) FROM d WHERE abs(c) > 0;
SELECT max(rowid), abs(c) FROM d;
SELECT max(rowid) FROM d WHERE abs(c) > 0 LIMIT 1 OFFSET 0;
SELECT min(rowid) FROM t WHERE c = 12 OR c > abs(-9223372036854775808);
SELECT min(rowid), max(rowid) IS NULL FROM e;
SELECT min(rowid), max(rowid) FROM d;
SELECT max(rowid), min(rowid) FROM d;
SELECT max(rowid), c FROM e;
-- SQLite keeps the sorter or scans every row: both engines report the error.
SELECT c FROM t WHERE (rowid = 1 OR (rowid = 3 AND c <> 0)) AND abs(c) > 0 ORDER BY rowid LIMIT 1;
SELECT rowid FROM t WHERE (rowid = 3 AND abs(c) > 0) OR (rowid = 1 AND c = 12) ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE rowid IN (1, 3) AND abs(c) > 0 ORDER BY rowid NULLS LAST LIMIT 1;
SELECT rowid FROM t WHERE rowid IN (1, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE abs(c) > 0 ORDER BY rowid, changes() LIMIT 1;
SELECT c FROM t WHERE abs(c) > 0 ORDER BY rowid, (SELECT 0) LIMIT 1;
SELECT abs(c) FROM t WHERE abs(c) > 0 ORDER BY rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid, rowid LIMIT 1;
SELECT abs(c) FROM t WHERE abs(c) > 0 ORDER BY rowid, c + 1, c + 2, c + 3, c + 4, c + 5, c + 6, c + 7, c + 8, c + 9, c + 10, c + 11, c + 12, c + 13, c + 14, c + 15, c + 16, c + 17, c + 18, c + 19, c + 20, c + 21, c + 22, c + 23, c + 24, c + 25, c + 26, c + 27, c + 28, c + 29, c + 30, c + 31, c + 32, c + 33, c + 34, c + 35, c + 36, c + 37, c + 38, c + 39, c + 40, c + 41, c + 42, c + 43, c + 44, c + 45, c + 46, c + 47, c + 48, c + 49, c + 50, c + 51, c + 52, c + 53, c + 54, c + 55, c + 56, c + 57, c + 58, c + 59, c + 60, c + 61, c + 62, c + 63 LIMIT 1;
SELECT (SELECT sum(t.c)) FROM t WHERE abs(c) > 0 ORDER BY rowid LIMIT 1;
SELECT rowid FROM t2 WHERE abs(a) > 0 AND b = 1 ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE c IN (12, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT abs(c) FROM r ORDER BY rowid LIMIT 1;
SELECT abs(c) AS rowid FROM t ORDER BY rowid LIMIT 1;
SELECT abs(c) FROM t ORDER BY +rowid LIMIT 3;
SELECT abs(c) FROM t ORDER BY c LIMIT 1;
SELECT min(rowid) FROM t WHERE rowid IN (1, 3) AND abs(c) > 0;
SELECT min(rowid) FROM t WHERE (rowid = 3 AND abs(c) > 0) OR (rowid = 1 AND c = 12);
SELECT min(t.rowid), (SELECT max(t.c)) FROM t WHERE abs(c) > 0;
SELECT min(rowid) FROM t2 WHERE abs(a) > 0 AND b = 1;
SELECT min(rowid) FROM t WHERE abs(c) > 0 ORDER BY min(rowid) FILTER (WHERE 0);
SELECT min(rowid) FROM t WHERE abs(c) > 0 ORDER BY min(rowid ORDER BY c);
SELECT min(rowid) + max(rowid) FROM t WHERE abs(c) > 0;
SELECT min(rowid), count(*) FROM t WHERE abs(c) > 0;
SELECT max(id) FROM u WHERE abs(c) > 0;
SELECT min(rowid) FROM t WHERE abs(c) > 0 HAVING 1;
SELECT min(rowid) FILTER (WHERE 1) FROM t WHERE abs(c) > 0;
-- SQLite evaluates more than the scan: WHERE constant propagation, push-down into an aggregate
-- subquery, COLLATE below a branch, and an aggregate that is not min()/max() of the rowid.
SELECT a FROM pa WHERE b = 12 AND a IN (b, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM pa WHERE b = 12 AND a IN (b, 99, abs(-9223372036854775808));
SELECT rowid FROM pk WHERE k = 12 AND k IN (k, 99, abs(-9223372036854775808)) AND abs(v) > 0 ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM pk WHERE k = 12 AND k IN (k, 99, abs(-9223372036854775808)) AND abs(v) > 0;
SELECT rowid FROM pz WHERE (c + 0 = 5 OR abs(b - 12 - 9223372036854775807 - 1) > 0) AND b = 12 ORDER BY rowid LIMIT 1;
SELECT m FROM (SELECT min(rowid) AS m FROM t WHERE abs(c) > 0) WHERE m > 0;
SELECT m FROM vm WHERE m > 0;
SELECT max(c) FROM t WHERE abs(c) > 0 LIMIT 1 OFFSET 1;
SELECT c FROM t WHERE NOT ((c = 2147483648 AND abs(-9223372036854775808) > 0) COLLATE BINARY) ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM t WHERE NOT ((c = 2147483648 AND abs(-9223372036854775808) > 0) COLLATE BINARY);
SELECT CASE WHEN (c = 2147483648 AND abs(-9223372036854775808) > 0) COLLATE BINARY THEN 1 ELSE 0 END FROM t ORDER BY rowid LIMIT 1;
SELECT iif((c = 2147483648 AND abs(-9223372036854775808) > 0) COLLATE BINARY, 1, 0) FROM t ORDER BY rowid LIMIT 1;
SELECT c FROM t WHERE +(c = 12 OR abs(-9223372036854775808) > 0) ORDER BY rowid LIMIT 1;
-- Names SQLite resolves to constants where Mica keeps them bound: constant propagation from an
-- outer WHERE into a subquery, the NOT NULL strength reduction of null tests, a double-quoted
-- string and a TRUE name bound to a column.
SELECT k FROM ga WHERE k = 12 AND (SELECT s.a FROM gx AS s WHERE s.a IN (ga.k, 99, abs(-9223372036854775808)) ORDER BY s.rowid LIMIT 1);
SELECT k FROM ga WHERE k = 12 AND (SELECT min(s.rowid) FROM gx AS s WHERE s.a IN (ga.k, 99, abs(-9223372036854775808)));
SELECT a FROM nn WHERE a IN (b IS NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM nn WHERE a IN (b IS NULL, 99, abs(-9223372036854775808));
SELECT a FROM nn WHERE a IN (b ISNULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT a FROM nn WHERE a IN (+b IS NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT a IN (rowid IS NULL, 99, abs(-9223372036854775808)) FROM nn ORDER BY rowid LIMIT 1;
SELECT c FROM nk WHERE abs(c) > 0 ORDER BY rowid, (c IS NULL) + changes() LIMIT 1;
SELECT rowid FROM pk WHERE k = "12" AND k IN (k, 99, abs(-9223372036854775808)) AND abs(v) > 0 ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM pk WHERE k = "12" AND k IN (k, 99, abs(-9223372036854775808)) AND abs(v) > 0;
SELECT rowid FROM tb WHERE "true" = 1 AND k IN (true, 99, abs(-9223372036854775808)) AND abs(v) > 0 ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM tb WHERE "true" = 1 AND k IN (true, 99, abs(-9223372036854775808)) AND abs(v) > 0;
SELECT rowid FROM tb WHERE k IN (true) AND k IN (k, 99, abs(-9223372036854775808)) AND abs(v) > 0 ORDER BY rowid LIMIT 1;
SELECT rowid FROM tb WHERE abs(v) > 0 ORDER BY rowid, (99 IN (true)) + changes() LIMIT 1;
SELECT a FROM nm WHERE a IN (b IS NOT NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM nm WHERE a IN (b IS NOT NULL, 99, abs(-9223372036854775808));
SELECT a FROM nm WHERE a IN (b NOTNULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT a FROM nm WHERE a IN (b NOT NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT a FROM nm WHERE a IN (b IS DISTINCT FROM NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT a FROM nn WHERE a IN (b IS NOT DISTINCT FROM NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT rowid FROM tf WHERE "false" = 0 AND k IN (false, 99, abs(-9223372036854775808)) AND abs(v) > 0 ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM tf WHERE "false" = 0 AND k IN (false, 99, abs(-9223372036854775808)) AND abs(v) > 0;
-- Names bound to no column that SQLite resolves to a result alias where Mica does not, or the
-- reverse: TRUE/FALSE naming an alias, an enclosing query's alias in a subquery, a result-column
-- name that is no AS alias, and an ORDER BY name two result columns share.
SELECT c, changes() AS "true" FROM t WHERE abs(c) > 0 ORDER BY rowid, true LIMIT 1;
SELECT c, changes() AS "false" FROM t WHERE abs(c) > 0 ORDER BY rowid, false + 0 LIMIT 1;
SELECT abs(x.c) AS "1" FROM d AS x WHERE (SELECT i.c FROM t AS i WHERE "1" AND abs(i.c) > 0 ORDER BY i.rowid LIMIT 1) < 0;
SELECT abs(x.c) AS "1" FROM d AS x WHERE (SELECT min(i.rowid) FROM t AS i WHERE "1" AND abs(i.c) > 0) < 0;
SELECT abs(c) FROM nj WHERE c = "abs(c)" AND c IN (c, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT abs(c) FROM t WHERE abs(c) > 0 ORDER BY rowid, "abs(c)" + changes() LIMIT 1;
SELECT rowid, abs(c) AS rowid FROM t ORDER BY rowid LIMIT 1;
-- Iteration 4 (Edge): SQLite resolves a name to an explicit AS alias (first match, before any column
-- in a whole ORDER BY term) and folds an AND only at parse time; Mica expands result-column names
-- and folds AND after expanding. Both engines evaluate the rows past the first here.
CREATE TABLE ea(c);
INSERT INTO ea VALUES (0), (-9223372036854775808), (5);
CREATE TABLE eb(c, d);
INSERT INTO eb VALUES (7, -9223372036854775808), (1, 1), (2, -9223372036854775808);
CREATE TABLE ec(c, d);
INSERT INTO ec VALUES (1, 1), (2, -9223372036854775808), (3, 3);
CREATE TABLE ed(c, d);
INSERT INTO ed VALUES (0, 1), (1, -9223372036854775808), (2, 2);
CREATE TABLE ee(c, d);
INSERT INTO ee VALUES (-9223372036854775808, 1), (1, -9223372036854775808), (2, 2);
CREATE TABLE eo(k);
INSERT INTO eo VALUES (-9223372036854775808);
CREATE TABLE ex(a);
INSERT INTO ex VALUES (1), (-9223372036854775808);
SELECT changes() AS true, c FROM ea WHERE abs(c) >= 0 ORDER BY rowid, true LIMIT 1;
SELECT changes() AS x, c FROM ea WHERE abs(c) >= 0 ORDER BY rowid, x LIMIT 1;
SELECT abs(-9223372036854775808 * (changes() >= 0)) AS false FROM ea ORDER BY rowid, false LIMIT 1 OFFSET 5;
SELECT abs(c) AS true FROM ea WHERE true ORDER BY rowid DESC LIMIT 1 OFFSET 1;
SELECT abs(c) AS true FROM ea WHERE true AND c IS NOT NULL ORDER BY rowid LIMIT 1;
SELECT abs(c) AS true FROM ea WHERE true ORDER BY rowid LIMIT 1;
SELECT abs(c) AS x FROM ea WHERE x ORDER BY rowid LIMIT 1;
SELECT rowid, c AS rowid FROM ea WHERE abs(c) >= 0 ORDER BY rowid LIMIT 1;
SELECT rowid, abs(c) AS rowid FROM ea ORDER BY rowid LIMIT 1 OFFSET 5;
SELECT oid, c AS oid FROM ea WHERE abs(c) >= 0 ORDER BY oid DESC LIMIT 1;
SELECT abs(d), c+0 FROM eb WHERE "c+0" <> 7 ORDER BY rowid LIMIT 1;
SELECT rowid, c, changes() AS c FROM eb WHERE abs(d) >= 0 ORDER BY rowid, c LIMIT 1;
SELECT rowid, c, changes() AS c FROM ec WHERE abs(d) >= 0 ORDER BY rowid, c LIMIT 1;
SELECT min(rowid), abs(c) AS true FROM ed WHERE true AND abs(d) >= 0;
SELECT min(rowid), abs(c) AS x FROM ed WHERE x AND abs(d) >= 0;
SELECT min(rowid), abs(c) AS x FROM ea WHERE x;
SELECT 0 AS z, abs(d) FROM ee WHERE (abs(c) AND z) IS NOT NULL ORDER BY rowid LIMIT 1;
SELECT min(rowid), 0 AS z FROM ee WHERE (abs(c) AND z) IS NOT NULL AND abs(d) >= 0;
SELECT 0 AS z, abs(d) FROM ee WHERE (abs(c) AND z) = 0 ORDER BY rowid LIMIT 1;
SELECT (SELECT abs(c) AS true FROM ea WHERE true ORDER BY rowid);
SELECT abs(eo.k) AS true FROM eo WHERE (SELECT abs(ex.a) FROM ex WHERE true ORDER BY ex.rowid LIMIT 1) IS NOT NULL LIMIT 1 OFFSET 5;
SELECT abs(eo.k) AS y FROM eo WHERE (SELECT abs(ex.a) FROM ex WHERE "y" IS NOT NULL ORDER BY ex.rowid LIMIT 1) IS NOT NULL LIMIT 1 OFFSET 5;
-- Controls that stop at the first row in both engines.
SELECT rowid, c FROM ec WHERE abs(d) >= 0 ORDER BY rowid, c LIMIT 1;
SELECT 0 AS z, abs(d) FROM ee WHERE (abs(c) AND 0) IS NOT NULL ORDER BY rowid LIMIT 1;
SELECT rowid AS r, abs(c) FROM ea ORDER BY r LIMIT 1;
SELECT abs(c) FROM ea ORDER BY rowid, true LIMIT 1;
-- Iteration 5 and v7: only expressions both engines evaluate alike row by row (C14) qualify, and
-- no table with a real column named like the rowid (C15). Here both engines evaluate the rows past
-- the first: an unaliased _rowid_ result does not take ORDER BY rowid in SQLite; LIKE validates its
-- ESCAPE and pattern length before its NULL checks; an equality written the other way round still
-- propagates; a null test under unary minus is still reduced; a list IN compares with its left
-- operand's collation only.
CREATE TABLE s5(rowid INT, c INT);
INSERT INTO s5 VALUES (10, 12), (20, -9223372036854775808);
CREATE TABLE t4(c);
INSERT INTO t4 VALUES (NULL), ('x');
CREATE TABLE p5(a INT, b INT);
INSERT INTO p5 VALUES (12, 12), (13, 12);
CREATE TABLE ic(s, c);
INSERT INTO ic VALUES ('A', 1), ('a', -9223372036854775808);
CREATE TABLE ic3(n COLLATE NOCASE, c);
INSERT INTO ic3 VALUES ('a', 1), ('A', -9223372036854775808);
SELECT _rowid_ FROM s5 WHERE abs(c) > 0 ORDER BY rowid LIMIT 1;
SELECT c FROM t4 WHERE (c LIKE 'x' ESCAPE 'xx') IS NULL ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM t4 WHERE (c LIKE 'x' ESCAPE 'xx') IS NULL;
SELECT (c LIKE 'x' ESCAPE 'xx') IS NULL FROM t4 ORDER BY rowid LIMIT 1;
SELECT c FROM t4 WHERE (c LIKE hex(zeroblob(25001))) IS NULL ORDER BY rowid LIMIT 1;
SELECT c FROM t4 WHERE (c GLOB hex(zeroblob(25001))) IS NULL OR glob(hex(zeroblob(25001)), c) ORDER BY rowid LIMIT 1;
SELECT a FROM p5 WHERE 12 = b AND a IN (b, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM p5 WHERE 12 = b AND a IN (b, 99, abs(-9223372036854775808));
SELECT a FROM nn WHERE a IN (-b IS NULL, 99, abs(-9223372036854775808)) ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM nn WHERE a IN (-b IS NULL, 99, abs(-9223372036854775808));
SELECT abs(c) FROM ic WHERE s IN ('a' COLLATE NOCASE, 'zz') ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM ic WHERE s IN ('a' COLLATE NOCASE, 'zz') AND abs(c) >= 0;
SELECT abs(c) FROM ic3 WHERE 'A' IN (n, 'zz') ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM ic3 WHERE 'A' IN (n, 'zz') AND abs(c) >= 0;
SELECT abs(c) FROM ic3 WHERE 'A' IN (+n, 'zz') ORDER BY rowid LIMIT 1;
-- Controls that stop at the first row in both engines: the audited functions, a decimal minimum,
-- a list IN without collations of its own, and a comparison, which uses both operands' collations.
CREATE TABLE ia(s, b TEXT, c);
INSERT INTO ia VALUES ('a', 'a', 1), ('a', 'a', -9223372036854775808);
SELECT coalesce(c, 0), ifnull(c, 0), iif(c > 0, 1, 0), nullif(c, 0), typeof(c), length(c), abs(c) FROM t ORDER BY rowid LIMIT 1;
SELECT min(rowid), typeof(c) FROM t WHERE coalesce(c, 0) <> 0 AND length(c) > 0 AND abs(c) > 0;
SELECT max(rowid) FROM d WHERE ifnull(c, 1) AND iif(c < 0, abs(c), 1) > 0;
SELECT abs(c) FROM t WHERE c >= -9223372036854775808 ORDER BY rowid LIMIT 1;
SELECT abs(c) FROM t WHERE -(c + 0) <> 0 ORDER BY rowid LIMIT 1;
SELECT abs(c) FROM ia WHERE s IN ('a', 'zz') ORDER BY rowid LIMIT 1;
SELECT abs(c) FROM ia WHERE 'a' IN (b, 'zz') ORDER BY rowid LIMIT 1;
SELECT min(rowid) FROM ia WHERE s IN ('a', 'zz') AND abs(c) >= 0;
SELECT abs(c) FROM ic3 WHERE 'A' = n ORDER BY rowid LIMIT 1;
-- Later ORDER BY keys built from constants and audited functions are constant for SQLite, so the
-- rowid order satisfies them and they are never evaluated.
SELECT abs(c) FROM t ORDER BY rowid, abs(-9223372036854775808) LIMIT 1;
SELECT abs(c) FROM d ORDER BY rowid DESC, 1 + 1, coalesce(NULL, 2), typeof(?1) LIMIT 1;
SELECT abs(c) FROM t ORDER BY rowid, iif(length('x'), 2, 3) COLLATE NOCASE LIMIT 1 OFFSET 1;
