-- When the scan order (rowid or one index) satisfies ORDER BY, SQLite uses no sorter: rows go out as
-- the scan reads them, OFFSET rows are skipped before their result columns are computed, the loop
-- ends at LIMIT, the ORDER BY terms are never evaluated, and rows before a runtime error are output.
CREATE TABLE t(id INTEGER PRIMARY KEY, k INT, c TEXT, a INT);
CREATE INDEX t_k ON t(k);
CREATE INDEX t_c ON t(c COLLATE NOCASE);
INSERT INTO t VALUES(1,30,'b',1),(2,10,'A',2),(3,20,'a',3),(4,10,'c',4),(5,NULL,'B',5),
  (6,20,NULL,-9223372036854775808),(7,10,'a',7),(8,40,'C',8);
-- Rowid order, both directions; abs(a) fails on row 6 only.
SELECT id, abs(a) FROM t ORDER BY id LIMIT 3;
SELECT id, abs(a) FROM t ORDER BY id DESC LIMIT 2;
SELECT id, abs(a) FROM t ORDER BY rowid LIMIT 2 OFFSET 3;
SELECT id, abs(a) FROM t ORDER BY _rowid_ DESC LIMIT 2 OFFSET 1;
SELECT id, abs(a) FROM t ORDER BY id LIMIT 3 OFFSET 5;
SELECT id, abs(a) FROM t ORDER BY id DESC LIMIT 3;
SELECT id, abs(a) FROM t ORDER BY id DESC LIMIT 1 OFFSET 3;
SELECT id, abs(a) FROM t ORDER BY id DESC LIMIT -1 OFFSET 3;
SELECT id, abs(a) FROM t ORDER BY id DESC LIMIT 2 OFFSET -1;
SELECT id, abs(a) FROM t ORDER BY id DESC;
SELECT id, abs(a) FROM t ORDER BY id;
SELECT id FROM t ORDER BY id DESC, c LIMIT 2;
SELECT id FROM t ORDER BY id COLLATE NOCASE DESC LIMIT 2;
SELECT id FROM t ORDER BY id NULLS LAST LIMIT 2;
SELECT id FROM t ORDER BY id DESC NULLS FIRST LIMIT 2;
SELECT id, abs(a) FROM t NOT INDEXED ORDER BY id LIMIT 2;
SELECT id AS x FROM t ORDER BY x DESC LIMIT 2;
SELECT id FROM t ORDER BY 1 LIMIT 2 OFFSET 1;
-- Terms after a leading rowid term are never evaluated.
SELECT id FROM t ORDER BY id, abs(a) LIMIT 7;
SELECT id FROM t ORDER BY id DESC, abs(a);
SELECT id FROM t ORDER BY rowid, abs(a) COLLATE NOCASE DESC LIMIT 7;
SELECT id FROM t ORDER BY abs(a), id LIMIT 7;
-- A later term is satisfied only when it refers to the table or is constant; otherwise the
-- whole ORDER BY goes to the sorter, which still reads in the rowid term's direction (except
-- under LIMIT without DISTINCT, below). Only references outside subqueries count, so a
-- correlated subquery term such as (SELECT abs(t.a)) is still evaluated by the sorter (SQLite
-- skips it).
SELECT id FROM t ORDER BY id, abs(-9223372036854775808);
SELECT id FROM t ORDER BY id, (SELECT abs(-9223372036854775808));
SELECT id FROM t ORDER BY id, changes() + abs(-9223372036854775808);
SELECT id FROM t ORDER BY id, coalesce(NULL, abs(-9223372036854775808)), 'x' COLLATE NOCASE;
SELECT id FROM t ORDER BY id, a IN (SELECT abs(-9223372036854775808));
SELECT id, abs(a) AS x FROM t ORDER BY id DESC, x + 1;
SELECT id, k FROM t ORDER BY id DESC, (SELECT 0);
CREATE TABLE d(id INTEGER PRIMARY KEY, v);
INSERT INTO d VALUES(1,1),(2,2),(3,1.0);
SELECT DISTINCT v FROM d ORDER BY id DESC;
SELECT DISTINCT v FROM d ORDER BY id DESC, (SELECT 0);
-- No scan satisfies more than 63 terms.
SELECT DISTINCT v FROM d ORDER BY id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC;
SELECT DISTINCT v FROM d ORDER BY id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC, id DESC;
SELECT id, abs(a) FROM t ORDER BY id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC,id DESC, abs(a) LIMIT 2;
-- Index order: ties come in rowid order, reversed by a descending scan.
SELECT id, k FROM t ORDER BY k LIMIT 4;
SELECT id, k FROM t ORDER BY k DESC LIMIT 4;
SELECT id, k, abs(a) FROM t ORDER BY k LIMIT 3 OFFSET 1;
SELECT id, k, abs(a) FROM t ORDER BY k DESC LIMIT 4;
SELECT id, k, abs(a) FROM t ORDER BY k DESC LIMIT 2 OFFSET 2;
SELECT id, k, abs(a) FROM t ORDER BY k DESC LIMIT 1 OFFSET 3;
SELECT id, k, abs(a) FROM t ORDER BY k;
SELECT id, k, abs(a) FROM t ORDER BY k DESC;
SELECT id, c FROM t ORDER BY c COLLATE NOCASE LIMIT 4;
SELECT id, c FROM t ORDER BY c COLLATE NOCASE DESC LIMIT 4;
SELECT id, c FROM t ORDER BY c LIMIT 4;
SELECT id, k FROM t ORDER BY k NULLS LAST LIMIT 3;
SELECT id, k FROM t ORDER BY k DESC NULLS FIRST LIMIT 3;
SELECT id, k FROM t ORDER BY k ASC NULLS FIRST LIMIT 3;
SELECT id, k FROM t INDEXED BY t_k ORDER BY k LIMIT 3;
SELECT id, k FROM t INDEXED BY t_k ORDER BY id LIMIT 3;
SELECT DISTINCT k FROM t ORDER BY k LIMIT 3;
SELECT DISTINCT k FROM t ORDER BY k DESC LIMIT 2 OFFSET 1;
SELECT DISTINCT abs(a) FROM t ORDER BY id DESC LIMIT 1 OFFSET 3;
SELECT DISTINCT abs(a) FROM t ORDER BY id DESC LIMIT 2;
-- A two-column index orders by both columns.
CREATE TABLE t2(id INTEGER PRIMARY KEY, k INT, c TEXT, a INT);
CREATE INDEX t2_kc ON t2(k, c);
INSERT INTO t2 SELECT * FROM t;
SELECT id, k, c FROM t2 ORDER BY k, c LIMIT 4;
SELECT id, k, c FROM t2 ORDER BY k DESC, c DESC LIMIT 4;
SELECT id, k, c, abs(a) FROM t2 ORDER BY k DESC, c DESC LIMIT 4;
SELECT id, k, c FROM t2 ORDER BY k, c DESC LIMIT 4;
SELECT id, k FROM t2 ORDER BY k LIMIT 4;
-- Window edges.
SELECT id FROM t ORDER BY k LIMIT 0;
SELECT id FROM t ORDER BY k LIMIT -1 OFFSET 6;
SELECT id FROM t ORDER BY id LIMIT 2 OFFSET 100;
SELECT id FROM t ORDER BY id LIMIT 2 OFFSET 9223372036854775807;
SELECT id FROM t ORDER BY id LIMIT 9223372036854775807 OFFSET 6;
-- Subqueries read the same way.
SELECT (SELECT id FROM t ORDER BY k DESC), (SELECT abs(a) FROM t ORDER BY id LIMIT 1 OFFSET 2);
SELECT 10 IN (SELECT k FROM t ORDER BY k LIMIT 2), EXISTS (SELECT 1 FROM t ORDER BY id LIMIT 1);
SELECT x.id FROM (SELECT id, k FROM t ORDER BY k LIMIT 3) AS x;
CREATE TABLE u(z);
INSERT INTO u VALUES(0),(1),(2);
SELECT z, (SELECT id + z FROM t ORDER BY k LIMIT 1 OFFSET 1) FROM u;
SELECT z, (SELECT id FROM t ORDER BY id DESC LIMIT 1 OFFSET 2) FROM u ORDER BY z DESC;
-- Write statements keep reading a snapshot.
CREATE TABLE w(id INTEGER PRIMARY KEY, v);
INSERT INTO w VALUES(1,10),(2,20),(3,30);
UPDATE w SET v = (SELECT max(v) FROM w) + (SELECT id FROM w ORDER BY id DESC LIMIT 1);
SELECT * FROM w;
INSERT INTO w(v) SELECT v FROM w ORDER BY id DESC LIMIT 2;
SELECT * FROM w;
DELETE FROM w WHERE id IN (SELECT id FROM w ORDER BY id LIMIT 2);
SELECT * FROM w;
-- Empty tables and tables without an INTEGER PRIMARY KEY.
CREATE TABLE e(x);
CREATE INDEX e_x ON e(x);
SELECT x FROM e ORDER BY x LIMIT 1;
SELECT rowid FROM e ORDER BY rowid DESC LIMIT 1;
INSERT INTO e VALUES(3),(1),(2),(1);
SELECT rowid, x FROM e ORDER BY rowid DESC LIMIT 2;
SELECT rowid, x FROM e ORDER BY x LIMIT 3;
SELECT rowid, x FROM e ORDER BY x DESC LIMIT 3;
-- DISTINCT over an ordered scan: a SELECT keeps the materialized path (every row, then
-- OFFSET/LIMIT), so these rows cannot fail; SQLite's DISTINCT-as-GROUP-BY lookahead
-- (sqlite3.c:149527-149560) is not reproduced.
CREATE TABLE dd(id INTEGER PRIMARY KEY, a);
INSERT INTO dd VALUES(1,5),(2,-5),(3,5),(4,NULL),(5,7);
SELECT DISTINCT id, abs(a) FROM dd ORDER BY id, abs(a) LIMIT 3;
SELECT DISTINCT id, abs(a) FROM dd ORDER BY id, abs(a) LIMIT 2 OFFSET 2;
SELECT DISTINCT id, abs(a) FROM dd ORDER BY 1, 2 LIMIT 3 OFFSET 1;
SELECT DISTINCT id, abs(a) AS x FROM dd ORDER BY id DESC, x LIMIT 2;
SELECT DISTINCT id, id, abs(a) FROM dd ORDER BY id, id, abs(a) LIMIT 2;
SELECT DISTINCT * FROM dd ORDER BY 1, 2 LIMIT 3;
-- Trailing terms after the rowid: subqueries and non-deterministic functions keep the sorter.
SELECT id FROM t ORDER BY id, (SELECT abs(-9223372036854775808)) LIMIT 2;
SELECT id FROM t ORDER BY id, 5 IN (SELECT abs(-9223372036854775808)) LIMIT 2;
SELECT (SELECT id FROM t ORDER BY id DESC, (SELECT abs(-9223372036854775808)));
SELECT count(*) FROM (SELECT id FROM t ORDER BY id, (SELECT abs(-9223372036854775808)));
SELECT id, abs(a) FROM t ORDER BY id DESC, (SELECT 1);
SELECT id, abs(a) FROM t ORDER BY id, total_changes();
SELECT id FROM t ORDER BY id DESC, a + (SELECT abs(-9223372036854775808)) LIMIT 2;
SELECT id FROM t ORDER BY id, "nosuch" LIMIT 2;
SELECT id FROM t ORDER BY id, ?1 LIMIT 2;
-- A subquery's own alias is not the scanned table's column: the term is uncorrelated.
SELECT id FROM t ORDER BY id, (SELECT abs(-9223372036854775808) AS a ORDER BY a) LIMIT 2;
SELECT id FROM t ORDER BY id, (SELECT 0 AS v UNION ALL SELECT abs(-9223372036854775808) AS a ORDER BY a) LIMIT 2;
-- A bare TRUE/FALSE that names a column is that column (sqlite3.c:106847).
CREATE TABLE tb(true INTEGER PRIMARY KEY, a);
INSERT INTO tb VALUES(1,-9223372036854775808),(2,2);
SELECT true FROM tb ORDER BY true, abs(a) LIMIT 1;
SELECT true, abs(a) FROM tb ORDER BY true LIMIT 1 OFFSET 1;
SELECT "true" FROM tb ORDER BY "true" DESC LIMIT 1;
-- In ORDER BY a bare TRUE/FALSE matches a result alias first (resolveAsName, sqlite3.c:107513).
CREATE TABLE tb2(true INTEGER PRIMARY KEY, a);
INSERT INTO tb2 VALUES(1,1),(2,2),(3,1.0);
SELECT DISTINCT a AS true FROM tb2 ORDER BY true DESC;
SELECT DISTINCT a AS true FROM tb2 ORDER BY true DESC LIMIT 1;
SELECT DISTINCT a AS false FROM tb2 ORDER BY false DESC;
SELECT DISTINCT a AS "true" FROM tb2 ORDER BY "true" DESC;
SELECT DISTINCT a AS x FROM tb2 ORDER BY true DESC;
SELECT abs(a) AS true FROM tb ORDER BY true LIMIT 1;
SELECT abs(a) AS false FROM tb ORDER BY false LIMIT 1;
SELECT abs(a) AS true FROM tb ORDER BY tb.true LIMIT 1;
SELECT abs(a) AS true FROM tb ORDER BY 1 LIMIT 1;
SELECT _rowid_, abs(a) AS true FROM tb ORDER BY true LIMIT 1;
SELECT rowid, true AS x, a AS true FROM tb2 ORDER BY true DESC, rowid;
SELECT *, -a AS true FROM tb2 ORDER BY true DESC LIMIT 2;
SELECT -a AS true, * FROM tb2 ORDER BY true DESC LIMIT 2;
CREATE TABLE tb3(id INTEGER PRIMARY KEY, a, true);
INSERT INTO tb3 VALUES(1,1,9),(2,-9223372036854775808,8);
SELECT DISTINCT id, abs(a) AS true FROM tb3 ORDER BY id, true LIMIT 1;
SELECT DISTINCT id, abs(a) AS false FROM tb3 ORDER BY id, false LIMIT 1;
SELECT DISTINCT abs(a), (SELECT 1) AS true FROM tb3 ORDER BY id, true LIMIT 1;
-- Under LIMIT without DISTINCT SQLite computes the sort keys before the result columns
-- (pDeferredRowLoad, sqlite3.c:142417, 142980); Mica computes the result columns first, so a
-- query that keeps the sorter reads in table order there.
SELECT abs(a) FROM tb3 ORDER BY id DESC, (SELECT 0 LIMIT NULL) LIMIT 1;
SELECT abs(a) FROM tb3 ORDER BY id DESC, (SELECT 0 LIMIT NULL) LIMIT -1;
SELECT abs(a) FROM tb3 ORDER BY id DESC, (SELECT 0 LIMIT NULL);
SELECT DISTINCT abs(a) FROM tb3 ORDER BY id DESC, (SELECT 0 LIMIT NULL) LIMIT 1;
SELECT (SELECT abs(a) FROM tb3 ORDER BY id DESC, (SELECT 0 LIMIT NULL));
-- LIMIT and OFFSET see no column of any query (sqlite3.c:107925-107933), only a trigger's NEW/OLD.
SELECT (SELECT a FROM t LIMIT (SELECT z)) FROM (SELECT 1 AS z);
SELECT z, (SELECT abs(a) FROM t ORDER BY id DESC LIMIT 1 OFFSET z) FROM (SELECT 1 AS z);
SELECT id, (SELECT abs(a) FROM t AS x ORDER BY x.id DESC LIMIT 1 OFFSET t.id) FROM t ORDER BY id;
SELECT 1 LIMIT (SELECT count(*) FROM t);
-- A scalar or EXISTS subquery's LIMIT X is LIMIT (X<>0) (sqlite3.c:111922-111933); a zero LIMIT
-- skips OFFSET (sqlite3.c:144222-144243). "x" is a string here.
SELECT (SELECT 9 LIMIT "x") FROM (SELECT 1 AS x);
SELECT (SELECT 9 LIMIT 0 OFFSET "x") FROM (SELECT 1 AS x);
SELECT EXISTS(SELECT 1 LIMIT 'abc'), EXISTS(SELECT 1 LIMIT '0'), EXISTS(SELECT 1 LIMIT 0.0),
  EXISTS(SELECT 1 LIMIT 2.5), EXISTS(SELECT 1 LIMIT x'00');
SELECT (SELECT 9 LIMIT -1), (SELECT 9 LIMIT ' 0 '), (SELECT 9 LIMIT CAST(0 AS TEXT));
SELECT (SELECT 9 LIMIT NULL);
SELECT EXISTS(SELECT 1 LIMIT 1 OFFSET 'q');
SELECT 1 LIMIT 'abc';
SELECT 1 LIMIT 0 OFFSET 'abc';
CREATE TABLE lg(v);
CREATE TRIGGER lg_new AFTER INSERT ON lg WHEN new.v = 2 BEGIN
  INSERT INTO lg SELECT id + 100 FROM t ORDER BY id LIMIT new.v;
END;
INSERT INTO lg VALUES(2);
SELECT * FROM lg ORDER BY v;
CREATE TRIGGER lg_bare AFTER INSERT ON lg WHEN new.v = 3 BEGIN
  INSERT INTO lg SELECT id FROM t LIMIT v;
END;
INSERT INTO lg VALUES(3);
SELECT * FROM lg ORDER BY v;
-- A FROM-clause subquery or view without a LIMIT of its own keeps table-order scans: SQLite may
-- drop its ORDER BY (outer ORDER BY or join, sqlite3.c:149235-149246), flatten it into an outer
-- LIMIT (146398-146454) or skip its unused result columns.
CREATE TABLE fs(id INTEGER PRIMARY KEY, a);
INSERT INTO fs VALUES(1,1),(2,1.0),(3,2);
SELECT typeof(a) FROM (SELECT DISTINCT a FROM fs ORDER BY id DESC) ORDER BY 1;
CREATE VIEW fsv AS SELECT DISTINCT a FROM fs ORDER BY id DESC;
SELECT typeof(a) FROM fsv ORDER BY 1;
SELECT typeof(a), a FROM (SELECT DISTINCT a FROM fs ORDER BY id DESC LIMIT 5) ORDER BY 1;
SELECT * FROM (SELECT * FROM fs ORDER BY id DESC LIMIT 2) ORDER BY id;
CREATE TABLE fe(id INTEGER PRIMARY KEY, a);
INSERT INTO fe VALUES(1,1),(2,-9223372036854775808);
SELECT * FROM (SELECT abs(a) FROM fe ORDER BY id DESC, (SELECT 0 LIMIT NULL)) LIMIT 1;
SELECT * FROM (SELECT abs(a) FROM fe ORDER BY id DESC, (SELECT 0 LIMIT NULL)) LIMIT -1;
SELECT count(*) FROM (SELECT abs(a) FROM fe ORDER BY id DESC, (SELECT 0 LIMIT NULL));
CREATE VIEW fev AS SELECT abs(a) FROM fe ORDER BY id DESC, (SELECT 0 LIMIT NULL);
SELECT * FROM fev LIMIT 1;
SELECT count(*) FROM fev;
-- A trailing term whose only link to the table is a correlated subquery: SQLite satisfies it
-- without evaluating it; Mica keeps the table-order scan and the sorter (as before).
CREATE TABLE fc(id INTEGER PRIMARY KEY, a);
INSERT INTO fc VALUES(1,-9223372036854775808),(2,1);
SELECT DISTINCT abs(a) FROM fc ORDER BY id DESC, (SELECT a+(SELECT 0 LIMIT NULL)) LIMIT 1 OFFSET 1;
-- Quoted names follow the AS/`*` rule too, and TRUE/FALSE inside ORDER BY expressions take
-- result aliases (lookupName, sqlite3.c:106761-106797).
CREATE TABLE fq(true INTEGER PRIMARY KEY, a);
INSERT INTO fq VALUES(1,1),(2,-9223372036854775808);
SELECT _rowid_, abs(a) AS true FROM fq ORDER BY "true" LIMIT 1;
SELECT rowid, abs(a) AS true FROM fq ORDER BY [true] DESC LIMIT 1;
SELECT DISTINCT abs(a), (SELECT 1) AS true FROM fe ORDER BY id, +true LIMIT 1;
SELECT a, (SELECT 1) AS false FROM fs ORDER BY id, coalesce(false, 0) LIMIT 1;
CREATE TABLE fa(a, b);
INSERT INTO fa VALUES(1,9),(2,8);
SELECT a, b AS a FROM fa ORDER BY a;
SELECT a AS true FROM fs ORDER BY -true;
SELECT a AS true FROM fs ORDER BY true + 0 DESC, id;
-- Derived columns cannot be named TRUE or FALSE (sqlite3ColumnsFromExprList,
-- sqlite3.c:143984-143988): they become columnN, so outer TRUE/FALSE stay literals.
SELECT true AS false FROM (SELECT a AS true FROM fa) ORDER BY false DESC LIMIT 1;
SELECT 0 AS true, * FROM (SELECT 1 AS true, 2 AS false UNION ALL SELECT 2, 1) ORDER BY true, false LIMIT 1;
SELECT true FROM (SELECT 7 AS true);
SELECT * FROM (SELECT 5 AS false, 6 AS column2);
CREATE VIEW fn(true, x) AS SELECT 1, 2;
SELECT true, x FROM fn;
CREATE TABLE fd AS SELECT 1 AS true, 2 AS column1, 3 AS "False";
PRAGMA table_info(fd);
