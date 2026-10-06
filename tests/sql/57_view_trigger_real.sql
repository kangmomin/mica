-- instead-of-new-real-affinity: differential regression against SQLite 3.45.1.
CREATE TABLE t(r REAL, i INTEGER, s TEXT);
CREATE TABLE log(a, b, c);
CREATE VIEW v AS SELECT r, i, s FROM t;
CREATE TRIGGER tr INSTEAD OF INSERT ON v BEGIN INSERT INTO log VALUES (new.r, new.i, new.s); END;
INSERT INTO v VALUES (10, '7', 5);
SELECT a, typeof(a), b, typeof(b), c, typeof(c) FROM log;

INSERT INTO v VALUES ('10','7',5);
INSERT INTO v VALUES (NULL,NULL,NULL);
INSERT INTO v VALUES (X'3130',7,5);
SELECT a,typeof(a),b,typeof(b),c,typeof(c) FROM log ORDER BY rowid;
CREATE TRIGGER tu INSTEAD OF UPDATE ON v BEGIN INSERT INTO log VALUES(new.r,new.i,new.s); INSERT INTO log VALUES(old.r,old.i,old.s); END;
CREATE TRIGGER td INSTEAD OF DELETE ON v BEGIN INSERT INTO log VALUES(old.r,old.i,old.s); END;
INSERT INTO t VALUES (1,2,'x');
UPDATE v SET r=10,i='7',s=5;
UPDATE v SET r='11',i='8',s=6;
DELETE FROM v;
SELECT a,typeof(a),b,typeof(b),c,typeof(c) FROM log ORDER BY rowid;
