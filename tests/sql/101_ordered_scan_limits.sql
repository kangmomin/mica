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
-- Index order: ties come in rowid order, reversed by a descending scan. Without INDEXED BY SQLite
-- weighs the index against a table scan and a sorter by cost (U2b), so where that could change the
-- rows read, the index is named.
SELECT id, k FROM t ORDER BY k LIMIT 4;
SELECT id, k FROM t ORDER BY k DESC LIMIT 4;
SELECT id, k, abs(a) FROM t INDEXED BY t_k ORDER BY k LIMIT 3 OFFSET 1;
SELECT id, k, abs(a) FROM t INDEXED BY t_k ORDER BY k DESC LIMIT 4;
SELECT id, k, abs(a) FROM t ORDER BY k DESC LIMIT 2 OFFSET 2;
SELECT id, k, abs(a) FROM t INDEXED BY t_k ORDER BY k DESC LIMIT 1 OFFSET 3;
SELECT id, k, abs(a) FROM t INDEXED BY t_k ORDER BY k;
SELECT id, k, abs(a) FROM t INDEXED BY t_k ORDER BY k DESC;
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
SELECT id, k, c, abs(a) FROM t2 INDEXED BY t2_kc ORDER BY k DESC, c DESC LIMIT 4;
SELECT id, k, c FROM t2 ORDER BY k, c DESC LIMIT 4;
SELECT id, k FROM t2 ORDER BY k LIMIT 4;
-- Window edges.
SELECT id FROM t ORDER BY k LIMIT 0;
SELECT id FROM t ORDER BY k LIMIT -1 OFFSET 6;
SELECT id FROM t ORDER BY id LIMIT 2 OFFSET 100;
SELECT id FROM t ORDER BY id LIMIT 2 OFFSET 9223372036854775807;
SELECT id FROM t ORDER BY id LIMIT 9223372036854775807 OFFSET 6;
-- Nested queries keep the plan from before ordered scans.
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
-- An ORDER BY naming TRUE or FALSE keeps the plan from before ordered scans: SQLite takes them as
-- result aliases or columns before literals (sqlite3.c:106761-106797, 106847, 107513-107534),
-- which Mica's name resolution does not follow yet. A quoted "true" is an ordinary identifier.
CREATE TABLE tb(true INTEGER PRIMARY KEY, a);
INSERT INTO tb VALUES(1,-9223372036854775808),(2,2);
SELECT "true" FROM tb ORDER BY "true" DESC LIMIT 1;
CREATE TABLE tb2(true INTEGER PRIMARY KEY, a);
INSERT INTO tb2 VALUES(1,1),(2,2),(3,1.0);
SELECT DISTINCT a AS true FROM tb2 ORDER BY true DESC;
SELECT DISTINCT a AS true FROM tb2 ORDER BY true DESC LIMIT 1;
SELECT DISTINCT a AS "true" FROM tb2 ORDER BY "true" DESC;
SELECT abs(a) AS true FROM tb ORDER BY true LIMIT 1;
SELECT abs(a) AS false FROM tb ORDER BY false LIMIT 1;
SELECT abs(a) AS true FROM tb ORDER BY tb.true LIMIT 1;
SELECT abs(a) AS true FROM tb ORDER BY 1 LIMIT 1;
SELECT _rowid_, abs(a) AS true FROM tb ORDER BY true LIMIT 1;
SELECT *, -a AS true FROM tb2 ORDER BY true DESC LIMIT 2;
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
-- A FROM-clause subquery or a view keeps the plan from before ordered scans, with or without a
-- LIMIT of its own (an index's rows in its order, all evaluated, then sorted): SQLite may drop its
-- ORDER BY (outer ORDER BY or join, sqlite3.c:149235-149246), flatten it into the outer query
-- (146398-146454) and skip its unused result columns (147019-147078).
CREATE TABLE fs(id INTEGER PRIMARY KEY, a);
INSERT INTO fs VALUES(1,1),(2,1.0),(3,2);
SELECT typeof(a) FROM (SELECT DISTINCT a FROM fs ORDER BY id DESC) ORDER BY 1;
CREATE VIEW fsv AS SELECT DISTINCT a FROM fs ORDER BY id DESC;
SELECT typeof(a) FROM fsv ORDER BY 1;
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
-- A quoted name takes an AS or `*` result name first (resolveAsName, sqlite3.c:107513-107534).
CREATE TABLE fq(true INTEGER PRIMARY KEY, a);
INSERT INTO fq VALUES(1,1),(2,-9223372036854775808);
SELECT _rowid_, abs(a) AS true FROM fq ORDER BY "true" LIMIT 1;
SELECT rowid, abs(a) AS true FROM fq ORDER BY [true] DESC LIMIT 1;
SELECT DISTINCT abs(a), (SELECT 1) AS true FROM fe ORDER BY id, +true LIMIT 1;
SELECT a, (SELECT 1) AS false FROM fs ORDER BY id, coalesce(false, 0) LIMIT 1;
CREATE TABLE fa(a, b);
INSERT INTO fa VALUES(1,9),(2,8);
SELECT a, b AS a FROM fa ORDER BY a;
-- Derived columns named TRUE or FALSE under an outer ORDER BY TRUE/FALSE.
SELECT true AS false FROM (SELECT a AS true FROM fa) ORDER BY false DESC LIMIT 1;
SELECT 0 AS true, * FROM (SELECT 1 AS true, 2 AS false UNION ALL SELECT 2, 1) ORDER BY true, false LIMIT 1;
SELECT * FROM (SELECT 5 AS false, 6 AS column2);
CREATE VIEW fn(true, x) AS SELECT 1, 2;
SELECT true, x FROM fn;
-- A FROM child ordered by an index keeps that index's order (ties included) and evaluates every row.
CREATE TABLE ga(id INTEGER PRIMARY KEY, k, a);
CREATE INDEX ga_k ON ga(k);
INSERT INTO ga VALUES(1,1,1),(2,1,1.0);
SELECT typeof(a) FROM (SELECT DISTINCT a FROM ga ORDER BY k DESC);
SELECT * FROM (SELECT id, k FROM ga ORDER BY k DESC) LIMIT 1;
CREATE VIEW gav AS SELECT DISTINCT a FROM ga ORDER BY k DESC;
SELECT typeof(a) FROM gav;
CREATE TABLE gb(id INTEGER PRIMARY KEY, k);
INSERT INTO gb VALUES(1,1),(2,1),(3,2),(4,2);
CREATE INDEX gb_k ON gb(k);
SELECT id FROM (SELECT id, k FROM gb ORDER BY k DESC) LIMIT 1;
SELECT id FROM (SELECT id, k FROM gb ORDER BY k DESC LIMIT 3) LIMIT 1;
SELECT group_concat(id) FROM (SELECT id FROM gb ORDER BY k DESC);
-- Unused result columns of a FROM child with its own LIMIT: SQLite skips abs(a).
CREATE TABLE gc(id INTEGER PRIMARY KEY, a);
INSERT INTO gc VALUES(1,1),(2,-9223372036854775808);
SELECT x FROM (SELECT abs(a) AS unused, (SELECT 0 LIMIT NULL) AS x FROM gc ORDER BY id DESC LIMIT 1);
SELECT x FROM (SELECT abs(a) AS unused, (SELECT 0 LIMIT NULL) AS x FROM gc ORDER BY id LIMIT 1 OFFSET 1);
SELECT count(y) FROM (SELECT abs(a) AS x, (SELECT 0 LIMIT NULL) AS y FROM gc ORDER BY id DESC LIMIT 1);
SELECT id, (SELECT a) AS true FROM gc ORDER BY id, abs(true) LIMIT 1;
SELECT (SELECT a FROM gc ORDER BY id DESC LIMIT 1) FROM (SELECT 7);
-- Two indexes that both give the order: SQLite picks one by cost, so every row is evaluated.
CREATE TABLE gd(id INTEGER PRIMARY KEY, k, c, a);
CREATE INDEX gd_k ON gd(k);
CREATE INDEX gd_kc ON gd(k, c);
INSERT INTO gd VALUES(1,1,2,-9223372036854775808),(2,1,1,2);
SELECT id, abs(a) FROM gd ORDER BY k LIMIT 1;
SELECT (SELECT abs(a) FROM gd ORDER BY k LIMIT 1);
CREATE TABLE ge(true INTEGER PRIMARY KEY);
INSERT INTO ge VALUES(1),(2);
SELECT column1 FROM (SELECT rowid, 99 AS column1 FROM ge);
CREATE TABLE gf(a);
INSERT INTO gf VALUES(1),(2);
SELECT a AS true FROM gf ORDER BY +true;
SELECT a, (SELECT 1) AS true FROM gf ORDER BY a, abs(true) LIMIT 1;
-- A trigger body's SELECT discards its rows and its ORDER BY (sqlite3.c:149039, 151621): it reads
-- every row of the scan it would have stopped early.
CREATE TABLE tg(id INTEGER PRIMARY KEY, k);
CREATE INDEX tg_k ON tg(k);
INSERT INTO tg VALUES(1,2),(2,1);
CREATE TABLE lg2(v);
CREATE TRIGGER tg_tr BEFORE INSERT ON lg2 BEGIN
  SELECT CASE WHEN id=1 THEN RAISE(IGNORE) ELSE 0 END FROM tg ORDER BY k LIMIT 1;
END;
INSERT INTO lg2 VALUES(1);
SELECT count(*) FROM lg2;
-- More than 63 ORDER BY terms: SQLite still reads the named index, then sorts.
CREATE TABLE tw(id INTEGER PRIMARY KEY, k, c);
CREATE INDEX tw_k ON tw(k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k, c DESC);
INSERT INTO tw VALUES(1,1,1),(2,1,2);
SELECT id, c FROM tw INDEXED BY tw_k ORDER BY k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k LIMIT 1;
SELECT * FROM (SELECT id, c FROM tw INDEXED BY tw_k ORDER BY k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k,k LIMIT 1);
-- An index wider than the table row loses to a table scan plus a sorter in SQLite's costs.
CREATE TABLE tv(k, a);
CREATE INDEX tv_k ON tv(k,k,k,k,k,k,k,k,k,k,k,k,k,k,k);
INSERT INTO tv VALUES(1,-9223372036854775808),(1,2);
SELECT abs(a) FROM tv ORDER BY k DESC LIMIT 1;
SELECT abs(a) FROM tv INDEXED BY tv_k ORDER BY k DESC LIMIT 1;
-- An index led by the INTEGER PRIMARY KEY column also delivers rowid order; SQLite weighs it
-- against the table scan by cost, so without NOT INDEXED the plan stays as before ordered scans.
CREATE TABLE tip(id INTEGER PRIMARY KEY, a, b);
CREATE INDEX tip_id ON tip(id DESC);
INSERT INTO tip(id, a) VALUES(1,1),(2,2),(3,3);
SELECT id FROM tip ORDER BY id DESC LIMIT 1;
SELECT id FROM tip ORDER BY rowid DESC LIMIT 2;
SELECT id, a FROM tip ORDER BY id LIMIT 2 OFFSET 1;
SELECT id FROM tip NOT INDEXED ORDER BY id DESC LIMIT 1;
SELECT id FROM tip INDEXED BY tip_id ORDER BY id LIMIT 2;
CREATE TABLE tiq(id INTEGER PRIMARY KEY, a);
CREATE INDEX tiq_p ON tiq(id) WHERE a > 0;
INSERT INTO tiq VALUES(1,-9223372036854775808),(2,2);
SELECT abs(a) FROM tiq ORDER BY id DESC LIMIT 1;
-- Every nested query keeps the plan from before ordered scans: FROM-clause subqueries, views
-- and the subqueries in their ORDER BY and result columns (SQLite may never evaluate them).
CREATE TABLE fx(id INTEGER PRIMARY KEY, k);
INSERT INTO fx VALUES(1,0),(2,0),(3,1);
CREATE TABLE fd2(v);
INSERT INTO fd2 VALUES(1),(1.0);
SELECT id FROM (SELECT id, k FROM fx ORDER BY typeof((SELECT DISTINCT CASE WHEN fx.id=1 THEN v ELSE 2 END FROM fd2 ORDER BY rowid DESC LIMIT 1))) ORDER BY k;
CREATE VIEW fxv AS SELECT id, k FROM fx ORDER BY typeof((SELECT DISTINCT CASE WHEN fx.id=1 THEN v ELSE 2 END FROM fd2 ORDER BY rowid DESC LIMIT 1));
SELECT id FROM fxv ORDER BY k;
SELECT id FROM (SELECT * FROM (SELECT id, k FROM fx ORDER BY typeof((SELECT DISTINCT CASE WHEN fx.id=1 THEN v ELSE 2 END FROM fd2 ORDER BY rowid DESC LIMIT 1)))) ORDER BY k;
CREATE TABLE fy(id INTEGER PRIMARY KEY, a);
INSERT INTO fy VALUES(1,1),(2,-9223372036854775808);
SELECT wanted FROM (SELECT (SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fy ORDER BY id DESC LIMIT 1) AS unused, (SELECT 0 LIMIT NULL) AS wanted);
-- v8 regressions fixed by keeping everything a FROM source runs on the earlier plan: SQLite
-- drops the child ORDER BY (outer ORDER BY, join) or its unused result column.
CREATE TABLE fw(id INTEGER PRIMARY KEY, k);
INSERT INTO fw VALUES(1,0),(2,0),(3,1);
CREATE TABLE fw1(z);
INSERT INTO fw1 VALUES(1);
SELECT id FROM (SELECT id, k FROM fw ORDER BY typeof((SELECT DISTINCT CASE WHEN fw.id=1 THEN v ELSE 2 END FROM fd2 ORDER BY rowid DESC LIMIT 1))) ORDER BY k;
SELECT x.id FROM fw1, (SELECT id FROM fw ORDER BY typeof((SELECT DISTINCT CASE WHEN fw.id=1 THEN v ELSE 2 END FROM fd2 ORDER BY rowid DESC LIMIT 1))) AS x;
CREATE VIEW fwv AS SELECT id FROM fw ORDER BY typeof((SELECT DISTINCT CASE WHEN fw.id=1 THEN v ELSE 2 END FROM fd2 ORDER BY rowid DESC LIMIT 1));
SELECT fwv.id FROM fw1, fwv;
SELECT wanted FROM (SELECT 5 IN (SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fy ORDER BY id DESC LIMIT 1) AS unused, (SELECT 0 LIMIT NULL) AS wanted);
-- A subquery in an operand that SQLite drops from a branch condition (sqlite3ExprSimplifiedAndOr:
-- x OR <nonzero 32-bit integer or TRUE>, x AND FALSE, also below NOT, IS TRUE and COLLATE) never
-- runs in SQLite; Mica still evaluates the operand, on the plan from before ordered scans.
CREATE TABLE fz(id INTEGER PRIMARY KEY, a);
INSERT INTO fz VALUES(1,1),(2,-9223372036854775808);
CREATE TABLE fz1(z);
INSERT INTO fz1 VALUES(1);
CREATE TABLE fz2(y);
INSERT INTO fz2 VALUES(1);
SELECT z FROM fz1 WHERE ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL OR 1) AND (SELECT 0 LIMIT NULL);
SELECT CASE WHEN (SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL OR 1 THEN (SELECT 0 LIMIT NULL) END;
SELECT z FROM fz1 GROUP BY z HAVING ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) OR 1) AND (SELECT 0 LIMIT NULL);
SELECT z FROM fz1 JOIN fz2 ON ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) OR 1) AND (SELECT 0 LIMIT NULL);
SELECT iif((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) OR 1, (SELECT 0 LIMIT NULL), 0);
SELECT EXISTS (SELECT z FROM fz1 WHERE ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) OR 1) AND (SELECT 0 LIMIT NULL));
SELECT z FROM fz1 WHERE ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL OR 0x1) AND (SELECT 0 LIMIT NULL);
SELECT z FROM fz1 WHERE ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL OR TRUE) AND (SELECT 0 LIMIT NULL);
SELECT z FROM fz1 WHERE (((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL OR 1) IS TRUE) AND (SELECT 0 LIMIT NULL);
SELECT z FROM fz1 WHERE ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL OR 2147483647) AND (SELECT 0 LIMIT NULL);
SELECT z FROM fz1 WHERE (((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL OR 1) COLLATE BINARY) AND (SELECT 0 LIMIT NULL);
SELECT z FROM fz1 WHERE (((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL AND 1) OR (1 OR 0)) AND (SELECT 0 LIMIT NULL);
SELECT z FROM fz1 WHERE (((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM fz ORDER BY id DESC LIMIT 1) IS NOT NULL OR 0) OR 1) AND (SELECT 0 LIMIT NULL);
-- LIMIT X of a scalar subquery is LIMIT (X<>0).
CREATE TABLE fl(k, a);
CREATE INDEX fl_k ON fl(k);
INSERT INTO fl VALUES(1,1),(2,-9223372036854775808);
SELECT (SELECT a FROM fl ORDER BY k LIMIT 0.5);
SELECT (SELECT a FROM fl ORDER BY k DESC LIMIT 2.5);
-- Only the statement's own SELECT reads in ORDER BY order or binds a bare ORDER BY name to an
-- AS name first. A FROM source keeps the first matching name (SQLite drops its ORDER BY here),
-- and a subquery keeps the earlier plan wherever SQLite would skip it: IS (TRUE COLLATE ...),
-- a non-integer OR operand under IS TRUE, NULL AND ..., WHERE ... AND FALSE, a cached alias.
CREATE TABLE ha(a, b);
INSERT INTO ha VALUES(1,2),(2,1);
CREATE TABLE ha1(z);
INSERT INTO ha1 VALUES(1);
SELECT x.a FROM ha1, (SELECT a, b AS a FROM ha ORDER BY a) AS x;
CREATE TABLE hout(n INTEGER PRIMARY KEY, a);
INSERT INTO hout(a) SELECT x.a FROM ha1, (SELECT a, b AS a FROM ha ORDER BY a) AS x;
SELECT n, a FROM hout;
SELECT a, b AS a FROM ha ORDER BY a;
CREATE TABLE hd(v);
INSERT INTO hd VALUES(1),(1.0);
SELECT CASE WHEN (CASE WHEN typeof((SELECT DISTINCT v FROM hd ORDER BY rowid DESC LIMIT 1))='real' THEN abs(-9223372036854775808) ELSE 0 END OR 1) IS (TRUE COLLATE BINARY) THEN 7 ELSE 8 END;
SELECT CASE WHEN (1.0 OR (CASE WHEN typeof((SELECT DISTINCT v FROM hd ORDER BY rowid DESC LIMIT 1))='real' THEN abs(-9223372036854775808) ELSE 0 END)) IS TRUE THEN 7 ELSE 8 END;
SELECT CASE WHEN NULL AND (CASE WHEN typeof((SELECT DISTINCT v FROM hd ORDER BY rowid DESC LIMIT 1))='real' THEN abs(-9223372036854775808) ELSE 0 END) THEN 8 ELSE 7 END;
SELECT z FROM ha1 WHERE (CASE WHEN typeof((SELECT DISTINCT v FROM hd ORDER BY rowid DESC LIMIT 1))='real' THEN abs(-9223372036854775808) ELSE 0 END) AND FALSE;
CREATE TABLE he(a);
INSERT INTO he VALUES(-9223372036854775808.0),(-9223372036854775808);
SELECT (SELECT DISTINCT a FROM he ORDER BY rowid DESC LIMIT 1) AS a WHERE a IS NOT NULL AND (abs(a) OR 1) INTERSECT SELECT 0;
SELECT (SELECT DISTINCT a FROM he ORDER BY rowid DESC LIMIT 1) AS a WHERE (abs(a) OR 1) AND a IS NOT NULL INTERSECT SELECT 0;
CREATE TABLE hf(id INTEGER PRIMARY KEY, a);
INSERT INTO hf VALUES(1,1),(2,-9223372036854775808);
SELECT CASE WHEN ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM hf ORDER BY id DESC LIMIT 1) OR 1) IS (TRUE COLLATE BINARY) THEN (SELECT 0 LIMIT NULL) END;
SELECT z FROM ha1 WHERE ((SELECT CASE WHEN id=1 THEN (SELECT 0 LIMIT NULL) ELSE abs(a) END FROM hf ORDER BY id DESC LIMIT 1) OR 1) IS NOT (FALSE COLLATE NOCASE) AND (SELECT 0 LIMIT NULL);
-- An index on an INTEGER PRIMARY KEY column named TRUE or FALSE also delivers rowid order.
CREATE TABLE hg(true INTEGER PRIMARY KEY, a, b);
CREATE INDEX hg_t ON hg(true DESC);
INSERT INTO hg VALUES(1,1,NULL),(2,2,NULL);
SELECT rowid FROM hg ORDER BY rowid DESC LIMIT 1;
SELECT _rowid_ FROM hg ORDER BY _rowid_ DESC LIMIT 1;
SELECT oid, a FROM hg ORDER BY oid LIMIT 1 OFFSET 1;
SELECT rowid FROM hg NOT INDEXED ORDER BY rowid DESC LIMIT 1;
CREATE TABLE hh(false INTEGER PRIMARY KEY, a, b);
CREATE INDEX hh_f ON hh(false COLLATE NOCASE DESC);
INSERT INTO hh VALUES(1,1,1),(2,2,2);
SELECT _rowid_ FROM hh ORDER BY _rowid_ DESC LIMIT 1;
SELECT oid, b FROM hh ORDER BY oid DESC LIMIT 1 OFFSET 1;
