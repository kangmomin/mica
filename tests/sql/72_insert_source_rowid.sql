-- sqlite3Insert co-routine output interleaves source expressions with inserts.
CREATE TABLE t(id INTEGER PRIMARY KEY, prev, c, tc);
CREATE TABLE src(s);
INSERT INTO src VALUES(10),(20),(30);
INSERT INTO t(id) VALUES(100);
INSERT INTO t(prev,c,tc) VALUES(last_insert_rowid(),changes(),total_changes()),(last_insert_rowid(),changes(),total_changes()),(last_insert_rowid(),changes(),total_changes());
SELECT * FROM t ORDER BY id;
INSERT INTO t(prev,c,tc) SELECT last_insert_rowid(),changes(),total_changes() FROM src;
SELECT * FROM t ORDER BY id;
INSERT INTO t(prev) SELECT last_insert_rowid() UNION ALL SELECT last_insert_rowid() UNION ALL SELECT last_insert_rowid();
SELECT id,prev FROM t ORDER BY id;
-- A real sorter evaluates source projections before the first insert.
INSERT INTO t(prev) SELECT last_insert_rowid() FROM src ORDER BY s DESC;
SELECT id,prev FROM t ORDER BY id;
CREATE INDEX src_order ON src(s);
-- An ordered scan can yield directly, including with LIMIT/OFFSET.
INSERT INTO t(prev) SELECT last_insert_rowid() FROM src ORDER BY s DESC LIMIT 2 OFFSET 1;
SELECT id,prev FROM t ORDER BY id;
INSERT INTO t(prev) SELECT last_insert_rowid() FROM src GROUP BY s;
SELECT id,prev FROM t ORDER BY id;
-- A source that reads its target, also through a view or scalar subquery, is frozen.
INSERT INTO t(prev) SELECT last_insert_rowid() FROM t WHERE id BETWEEN 100 AND 102;
CREATE VIEW vt AS SELECT * FROM t WHERE id BETWEEN 100 AND 102;
INSERT INTO t(prev) SELECT last_insert_rowid() FROM vt;
INSERT INTO t(prev) SELECT last_insert_rowid()+(SELECT count(*) FROM t) FROM src;
SELECT id,prev FROM t ORDER BY id;
-- INSERT triggers force materialization even if their WHEN is false.
CREATE TRIGGER no_fire AFTER INSERT ON t WHEN 0 BEGIN SELECT 1; END;
INSERT INTO t(prev,c,tc) VALUES(last_insert_rowid(),changes(),total_changes()),(last_insert_rowid(),changes(),total_changes());
INSERT INTO t(prev) SELECT last_insert_rowid() FROM src;
SELECT * FROM t ORDER BY id;
DROP TRIGGER no_fire;
-- An uncorrelated scalar subquery stays cached across co-routine yields.
INSERT INTO t(prev) SELECT (SELECT last_insert_rowid()) FROM src;
SELECT id,prev FROM t ORDER BY id;
-- Partial FAIL keeps completed inserts; ABORT undoes them.
CREATE TABLE failures(id INTEGER PRIMARY KEY, prev CHECK(prev<202));
INSERT INTO failures VALUES(200,0);
INSERT OR FAIL INTO failures(prev) VALUES(last_insert_rowid()),(last_insert_rowid()),(last_insert_rowid()),(last_insert_rowid());
SELECT * FROM failures ORDER BY id;
-- GROUP BY can supply a matching ORDER BY without sorting projected values.
INSERT INTO t(prev) SELECT last_insert_rowid() FROM src GROUP BY s ORDER BY s;
INSERT INTO t(prev) SELECT last_insert_rowid() FROM src GROUP BY s ORDER BY s DESC;
INSERT INTO t(prev) SELECT last_insert_rowid() FROM src GROUP BY s ORDER BY count(*);
-- NOT INDEXED still permits the table's natural rowid order.
INSERT INTO t(prev) SELECT last_insert_rowid() FROM src NOT INDEXED ORDER BY rowid DESC;
SELECT id,prev FROM t ORDER BY id;
SELECT changes(),total_changes(),last_insert_rowid();
DELETE FROM failures WHERE id>200;
INSERT INTO failures VALUES(200,0);
INSERT OR ABORT INTO failures(prev) VALUES(last_insert_rowid()),(last_insert_rowid()),(last_insert_rowid());
SELECT * FROM failures ORDER BY id;
