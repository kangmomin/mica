-- sqlite3GenerateConstraintChecks rechecks keys, not CHECKs, after delete triggers.
PRAGMA recursive_triggers=ON;
CREATE TABLE t(id INTEGER PRIMARY KEY,a UNIQUE,c CHECK(total_changes()<2));
CREATE TABLE log(x);
INSERT INTO t VALUES(1,10,0);
CREATE TRIGGER d AFTER DELETE ON t BEGIN INSERT INTO log VALUES(old.id); END;
INSERT OR REPLACE INTO t VALUES(2,10,0);
SELECT * FROM t;
SELECT changes(),total_changes(),last_insert_rowid();
