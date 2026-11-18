-- Composite/descending index order must not change two-pass rowid processing.
CREATE TABLE t(id INTEGER PRIMARY KEY, k TEXT, v INTEGER);
CREATE INDEX tk ON t(k DESC,v DESC);
CREATE TABLE log(op,id,k,v,c,tc);
INSERT INTO t VALUES(5,'group',50),(3,'group',30),(2,'group',20),(1,'group',10),(9,'other',90);
CREATE TRIGGER bu BEFORE UPDATE ON t BEGIN INSERT INTO log VALUES('bu',OLD.id,OLD.k,OLD.v,changes(),total_changes()); END;
CREATE TRIGGER au AFTER UPDATE ON t BEGIN INSERT INTO log VALUES('au',NEW.id,NEW.k,NEW.v,changes(),total_changes()); END;
UPDATE t SET k='new',v=v+1 WHERE k='group';
SELECT changes(),total_changes();
SELECT * FROM log ORDER BY rowid;
SELECT * FROM t ORDER BY id;
DELETE FROM log;
CREATE TRIGGER bd BEFORE DELETE ON t BEGIN INSERT INTO log VALUES('bd',OLD.id,OLD.k,OLD.v,changes(),total_changes()); END;
CREATE TRIGGER ad AFTER DELETE ON t BEGIN INSERT INTO log VALUES('ad',OLD.id,OLD.k,OLD.v,changes(),total_changes()); END;
-- A BEFORE/AFTER program can change the later candidate set. Re-read snapshots,
-- but do not add newly matching rows or re-test predicates after earlier writes.
CREATE TRIGGER move_after AFTER UPDATE ON t WHEN OLD.id=1 BEGIN
  UPDATE t SET k='moved',v=v+10 WHERE id=2;
  DELETE FROM t WHERE id=3;
  INSERT INTO t VALUES(6,'new',60);
END;
UPDATE t SET v=v+1 WHERE k='new';
SELECT changes(),total_changes();
SELECT * FROM t ORDER BY id;
SELECT * FROM log ORDER BY rowid;
DROP TRIGGER move_after;
DELETE FROM log;
UPDATE t SET id=id-20 WHERE id<6;
SELECT changes();
SELECT * FROM log ORDER BY rowid;
DELETE FROM log;
DELETE FROM t WHERE id<=-15;
SELECT changes(),total_changes();
SELECT * FROM log ORDER BY rowid;
SELECT * FROM t ORDER BY id;
-- Views must retain their materialized INSTEAD OF trigger path.
CREATE VIEW tv AS SELECT id,k,v FROM t;
CREATE TRIGGER vu INSTEAD OF UPDATE ON tv BEGIN UPDATE t SET v=NEW.v WHERE id=OLD.id; END;
CREATE TRIGGER vd INSTEAD OF DELETE ON tv BEGIN DELETE FROM t WHERE id=OLD.id; END;
UPDATE tv SET v=v+100 WHERE id=6;
SELECT changes();
DELETE FROM tv WHERE k='other';
SELECT changes();
SELECT * FROM t ORDER BY id;
PRAGMA integrity_check;
