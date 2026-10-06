-- Statements whose current results match SQLite 3.45.1 only because several of Mica's existing
-- evaluation differences cancel out (E1 code review 6). A change to view INSERT rowids, REPLACE
-- reseeking or DML evaluation order (E2, #12, #47) must keep them matching.
-- A view's INSTEAD OF trigger receives the first duplicate target's value as rowid.
CREATE TABLE log(x);
CREATE VIEW outer_v AS SELECT 0 AS a;
CREATE VIEW inner_v AS SELECT 0 AS a;
CREATE TRIGGER inner_insert INSTEAD OF INSERT ON inner_v BEGIN
  INSERT INTO log VALUES(new.a);
END;
CREATE TRIGGER outer_insert INSTEAD OF INSERT ON outer_v BEGIN
  INSERT INTO inner_v(rowid,a) VALUES(new.a,7);
END;
INSERT INTO outer_v(a,a) VALUES(5,'x');
SELECT x FROM log;
SELECT changes(),total_changes();
DROP VIEW outer_v; DROP VIEW inner_v; DROP TABLE log;
-- SQLite raises the overflow while initializing the statement, before the view rowid check.
CREATE TABLE log(x);
CREATE VIEW v AS SELECT 0 AS a;
CREATE TRIGGER vi INSTEAD OF INSERT ON v BEGIN
  SELECT abs(-9223372036854775808);
  INSERT INTO log VALUES(new.a);
END;
INSERT INTO v(rowid,a) VALUES('x',CASE
  WHEN changes()=0 OR
       ((1 BETWEEN NULL AND abs(-9223372036854775808)) IS NULL)
  THEN 7 ELSE 8 END);
SELECT count(*) FROM log;
SELECT changes(),total_changes();
DROP VIEW v; DROP TABLE log;
-- A view rowid that is never checked because RAISE(IGNORE) is reached first.
CREATE TABLE src(n);
CREATE VIEW v AS SELECT 0 AS a;
CREATE TRIGGER vi INSTEAD OF INSERT ON v BEGIN SELECT RAISE(IGNORE); END;
CREATE TRIGGER ai AFTER INSERT ON src BEGIN
 INSERT INTO v(rowid,a) VALUES('x',
   CASE WHEN (new.n AND RAISE(IGNORE)) COLLATE BINARY THEN 1 ELSE 2 END);
END;
INSERT INTO src VALUES(0);
SELECT count(*) FROM src;
SELECT changes(),total_changes();
DROP TABLE src; DROP VIEW v;
CREATE TABLE log(a);
CREATE VIEW v AS SELECT 0 AS a;
CREATE TRIGGER vi INSTEAD OF INSERT ON v BEGIN
 SELECT abs(-9223372036854775808);
 INSERT INTO log VALUES(new.a);
END;
INSERT INTO v(rowid,a) VALUES(
 CASE WHEN (changes() AND abs(-9223372036854775808 + changes())) COLLATE BINARY
      THEN 5 ELSE 'x' END,
 7
);
SELECT count(*) FROM log;
SELECT changes(),total_changes();
DROP VIEW v; DROP TABLE log;
-- REPLACE whose DELETE trigger removes the original row: the new index key is still evaluated.
PRAGMA recursive_triggers=ON;
CREATE TABLE t(id INTEGER PRIMARY KEY,a);
CREATE INDEX ia ON t(abs(a));
INSERT INTO t VALUES(1,1),(2,2);
CREATE TRIGGER ad AFTER DELETE ON t WHEN old.id=2 BEGIN
  DELETE FROM t WHERE id=1;
END;
UPDATE OR REPLACE t SET id=2,a=-9223372036854775808 WHERE id=1;
SELECT id,a FROM t NOT INDEXED ORDER BY id;
SELECT id,a FROM t INDEXED BY ia ORDER BY abs(a);
SELECT changes(),total_changes();
PRAGMA integrity_check;
DROP TABLE t;
PRAGMA recursive_triggers=ON;
CREATE TABLE t(id INTEGER PRIMARY KEY,a UNIQUE,b);
CREATE INDEX ib ON t(b);
INSERT INTO t VALUES(1,1,10),(2,2,20),(3,3,30);
CREATE TRIGGER ad AFTER DELETE ON t WHEN old.id=2 BEGIN
  UPDATE t SET id=CASE WHEN id=1 THEN 4 ELSE RAISE(IGNORE) END WHERE id IN (1,3);
END;
CREATE TRIGGER au AFTER UPDATE ON t WHEN new.id=1 BEGIN SELECT RAISE(ABORT,'constraint failed'); END;
UPDATE OR REPLACE t SET a=2 WHERE id=1;
SELECT id,a,b FROM t NOT INDEXED ORDER BY id;
SELECT id,b FROM t INDEXED BY ib ORDER BY b,id;
SELECT changes(),total_changes();
PRAGMA integrity_check;
DROP TABLE t;
PRAGMA recursive_triggers=ON;
CREATE TABLE t(id INTEGER PRIMARY KEY,a);
CREATE INDEX ia ON t(abs(a));
INSERT INTO t VALUES(1,1),(2,2),(3,3),(4,4);
CREATE TRIGGER ad AFTER DELETE ON t WHEN old.id IN (2,4) BEGIN
 DELETE FROM t WHERE id=old.id-1; END;
UPDATE OR REPLACE t SET id=id+1,
 a=CASE WHEN id=1 THEN 10 ELSE -9223372036854775808 END WHERE id IN (1,3);
SELECT id,a FROM t NOT INDEXED ORDER BY id;
SELECT id,a FROM t INDEXED BY ia ORDER BY abs(a);
SELECT changes(),total_changes();
PRAGMA integrity_check;
DROP TABLE t;
PRAGMA recursive_triggers=OFF;
PRAGMA recursive_triggers=OFF;
CREATE TABLE t(id INTEGER PRIMARY KEY,a);
CREATE INDEX ia ON t(abs(a));
INSERT INTO t VALUES(1,1),(2,2),(3,3),(4,4);
CREATE TRIGGER ad AFTER DELETE ON t WHEN old.id IN (2,4) BEGIN
 DELETE FROM t WHERE id=old.id-1; END;
UPDATE OR REPLACE t SET id=id+1,
 a=CASE WHEN id=1 THEN 10 ELSE -9223372036854775808 END WHERE id IN (1,3);
SELECT id,a FROM t NOT INDEXED ORDER BY id;
SELECT id,a FROM t INDEXED BY ia ORDER BY abs(a);
SELECT changes(),total_changes();
PRAGMA integrity_check;
