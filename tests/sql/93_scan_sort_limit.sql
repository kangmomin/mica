-- SQLite's complete sorter skips projections on noncompetitive LIMIT entries,
-- but evaluates every admitted entry immediately, even if later displaced.
CREATE TABLE t(a,b,c TEXT COLLATE NOCASE);
INSERT INTO t VALUES(1,1,'a'),(2,2,'B'),(-9223372036854775808,3,'c'),(4,NULL,'z');
SELECT abs(a) FROM t ORDER BY b LIMIT 1;
SELECT abs(a),b AS k FROM t ORDER BY k LIMIT 2;
SELECT abs(a),b FROM t ORDER BY 2 NULLS LAST LIMIT 1 OFFSET 1;
SELECT abs(a) FROM t ORDER BY c LIMIT 1;
SELECT abs(a) FROM t ORDER BY b DESC LIMIT 1;
SELECT abs(a) FROM t WHERE abs(a)>0 ORDER BY b LIMIT 1;
SELECT a FROM t ORDER BY abs(a) LIMIT 1;
SELECT abs(a) FROM t ORDER BY b LIMIT -1;
SELECT abs(a) FROM t ORDER BY b LIMIT 0;
-- Equal keys retain the earlier row, including collated text ties.
DELETE FROM t;
INSERT INTO t VALUES(1,1,'a'),(-9223372036854775808,1,'A');
SELECT abs(a) FROM t ORDER BY b LIMIT 1;
SELECT abs(a) FROM t ORDER BY c LIMIT 1;
SELECT abs(a) FROM t ORDER BY b,c LIMIT 1;
-- A failing admitted row may not be deferred until final output.
DELETE FROM t;
INSERT INTO t VALUES(-9223372036854775808,9,'z'),(1,1,'a');
SELECT abs(a) FROM t ORDER BY b LIMIT 1;
SELECT abs(a) FROM t ORDER BY c LIMIT 1;
DELETE FROM t;
INSERT INTO t VALUES(-9223372036854775808,1,'a'),(2,2,'b');
SELECT abs(a) FROM t ORDER BY b LIMIT 1 OFFSET 1;
SELECT abs(a) FROM t ORDER BY b LIMIT 1 OFFSET 9223372036854775807;
-- Replacements, stable ties, direction and NULL placement.
DELETE FROM t;
INSERT INTO t VALUES(1,3,'c'),(2,2,'b'),(3,1,'A'),(4,1,'a'),(5,NULL,'z');
SELECT a,b FROM t ORDER BY b,c LIMIT 3;
SELECT a,b FROM t ORDER BY b DESC,c DESC LIMIT 3 OFFSET 1;
SELECT a,b FROM t ORDER BY b NULLS LAST,c LIMIT 2;
SELECT a,b FROM t ORDER BY b DESC NULLS FIRST,c LIMIT 2;
SELECT a,b FROM t NOT INDEXED ORDER BY b,c LIMIT 2;
-- A fixed WHERE prefix enables SQLite's partial sorter even without an index.
-- Partial sorting loads projections before deciding which entries to discard.
DELETE FROM t;
INSERT INTO t VALUES(1,1,'a'),(-9223372036854775808,1,'b');
SELECT abs(a) FROM t WHERE b=1 ORDER BY b,c LIMIT 1;
DELETE FROM t;
INSERT INTO t VALUES(1,NULL,'a'),(-9223372036854775808,NULL,'b');
SELECT abs(a) FROM t WHERE b IS NULL ORDER BY b,c LIMIT 1;
