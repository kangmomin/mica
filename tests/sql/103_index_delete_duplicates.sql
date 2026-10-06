-- An index entry is deleted by seeking its whole key and rowid (OP_IdxDelete, sqlite3.c:99059-99090),
-- not by scanning every entry that shares the key: duplicate-heavy, NOCASE, DESC, expression,
-- partial and UNIQUE indexes after DELETE, UPDATE (key, non-key and rowid), REPLACE, triggers and
-- statement rollback.
CREATE TABLE n(i INTEGER PRIMARY KEY);
INSERT INTO n VALUES(0),(1),(2),(3),(4),(5),(6),(7),(8),(9);
CREATE TABLE t(id INTEGER PRIMARY KEY, a, b TEXT, c, d);
CREATE INDEX t_a ON t(a);
CREATE INDEX t_b ON t(b COLLATE NOCASE);
CREATE INDEX t_cd ON t(c DESC, d);
CREATE INDEX t_e ON t(abs(a) % 3);
CREATE INDEX t_p ON t(d) WHERE d > 2;
CREATE UNIQUE INDEX t_u ON t(d, id);
INSERT INTO t SELECT x.i*100 + y.i*10 + z.i + 1, (x.i*100 + y.i*10 + z.i) % 4,
  CASE (x.i + y.i + z.i) % 3 WHEN 0 THEN 'x' WHEN 1 THEN 'X' ELSE 'y' END, (y.i + z.i) % 2, z.i % 5
  FROM n AS x, n AS y, n AS z;
SELECT count(*), sum(a), sum(c), sum(d) FROM t;
DELETE FROM t WHERE id % 7 = 0;
UPDATE t SET a = a + 1 WHERE id % 5 = 0;
UPDATE t SET b = upper(b) WHERE id % 11 = 0;
UPDATE t SET c = 1 - c WHERE id % 13 = 0;
UPDATE t SET id = id + 5000 WHERE id % 17 = 0;
UPDATE t SET d = d + 3 WHERE id % 19 = 0;
INSERT OR REPLACE INTO t VALUES(3, 9, 'Z', 0, 4);
DELETE FROM t WHERE b = 'x';
PRAGMA integrity_check;
SELECT count(*), sum(a), sum(c), sum(d), sum(id) FROM t;
SELECT id, a, b, c, d FROM t WHERE id IN (3, 5, 10, 22, 5017, 5034) ORDER BY id;
SELECT count(*) FROM t INDEXED BY t_a WHERE a = 2;
SELECT count(*) FROM t INDEXED BY t_b WHERE b = 'y';
SELECT count(*) FROM t INDEXED BY t_p WHERE d > 2;
-- A failing row rolls the statement back, index entries included.
UPDATE t SET d = CASE WHEN id = 500 THEN abs(-9223372036854775808) ELSE d + 1 END;
PRAGMA integrity_check;
SELECT count(*), sum(d) FROM t;
BEGIN;
DELETE FROM t WHERE a = 1;
UPDATE t SET b = 'Y' WHERE b = 'y';
ROLLBACK;
PRAGMA integrity_check;
SELECT count(*), sum(a) FROM t WHERE b = 'y';
-- Deletes from inside a trigger, recursive triggers off and on.
CREATE TABLE log(x);
CREATE TRIGGER tr AFTER UPDATE OF a ON t BEGIN
  DELETE FROM t WHERE id = new.id + 1;
  INSERT INTO log VALUES(new.id);
END;
UPDATE t SET a = 0 WHERE id BETWEEN 100 AND 130;
PRAGMA integrity_check;
SELECT count(*), sum(a) FROM t;
SELECT count(*) FROM log;
PRAGMA recursive_triggers = 1;
INSERT OR REPLACE INTO t SELECT id, a, 'x', c, d FROM t WHERE id BETWEEN 200 AND 260;
PRAGMA integrity_check;
SELECT count(*), sum(a) FROM t WHERE b = 'x';
DELETE FROM t;
PRAGMA integrity_check;
SELECT count(*) FROM t;
-- NULL-containing UNIQUE keys (never in conflict), DELETE triggers, partial-index membership
-- changes, expression keys that become NULL, REPLACE with victims from several constraints, and
-- ABORT/FAIL after earlier indexed writes.
PRAGMA recursive_triggers = 0;
CREATE TABLE u(id INTEGER PRIMARY KEY, a, b, c, d);
CREATE UNIQUE INDEX u_ab ON u(a, b);
CREATE UNIQUE INDEX u_c ON u(c);
CREATE INDEX u_p ON u(a) WHERE b > 0;
CREATE INDEX u_x ON u(a + b);
CREATE INDEX u_d ON u(d);
INSERT INTO u SELECT x.i*100 + y.i*10 + z.i + 1, (x.i*100 + y.i*10 + z.i) % 3,
  CASE WHEN z.i < 7 THEN NULL ELSE x.i*100 + y.i*10 + z.i END,
  CASE WHEN y.i = 0 THEN x.i*10 + z.i ELSE NULL END, z.i % 2
  FROM n AS x, n AS y, n AS z;
SELECT count(*), count(b), count(c), sum(a) FROM u;
PRAGMA integrity_check;
CREATE TABLE ulog(x);
CREATE TRIGGER ud AFTER DELETE ON u WHEN old.id % 10 <> 0 BEGIN
  DELETE FROM u WHERE id = old.id + 1;
  INSERT INTO ulog VALUES(old.id);
END;
DELETE FROM u WHERE id IN (301, 401);
PRAGMA integrity_check;
SELECT count(*), sum(a) FROM u;
SELECT count(*), sum(x) FROM ulog;
PRAGMA recursive_triggers = 1;
DELETE FROM u WHERE id IN (501, 601);
PRAGMA integrity_check;
SELECT count(*), sum(a) FROM u;
SELECT count(*), sum(x) FROM ulog;
DROP TRIGGER ud;
UPDATE u SET b = 1000 + id WHERE id % 9 = 0 AND b IS NULL;
SELECT count(*) FROM u INDEXED BY u_p WHERE b > 0;
UPDATE u SET b = -id WHERE b > 1000;
SELECT count(*) FROM u INDEXED BY u_p WHERE b > 0;
UPDATE u SET b = NULL WHERE id % 4 = 0;
SELECT count(*) FROM u INDEXED BY u_x WHERE a + b IS NULL;
DELETE FROM u WHERE b IS NULL AND id % 3 = 0;
PRAGMA integrity_check;
SELECT count(*), count(b), count(c), sum(a), sum(d) FROM u;
SELECT id, a, b, c, d FROM u WHERE id IN (8, 101, 109) ORDER BY id;
INSERT OR REPLACE INTO u(id, a, b, c, d) VALUES(8, 0, 108, 10, 1);
PRAGMA integrity_check;
SELECT id, a, b, c, d FROM u WHERE id IN (8, 101, 109) OR c = 10 ORDER BY id;
SELECT count(*), sum(a), sum(d) FROM u;
SELECT id, c FROM u WHERE id IN (2, 3, 4) ORDER BY id;
UPDATE OR ABORT u SET c = 2 WHERE id IN (2, 3, 4);
PRAGMA integrity_check;
SELECT id, c FROM u WHERE id IN (2, 3, 4) ORDER BY id;
UPDATE OR FAIL u SET c = 2 WHERE id IN (2, 3, 4);
PRAGMA integrity_check;
SELECT id, c FROM u WHERE id IN (2, 3, 4) ORDER BY id;
SELECT count(*), sum(c) FROM u INDEXED BY u_c WHERE c IS NOT NULL;
DELETE FROM u;
PRAGMA integrity_check;
SELECT count(*) FROM u;
