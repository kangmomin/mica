-- ipk-rowid-and-alias-both-named: differential regression against SQLite 3.45.1.
CREATE TABLE t(a INTEGER PRIMARY KEY, b);
INSERT INTO t(rowid, a, b) VALUES (5, 7, 'x');
INSERT INTO t(rowid, a, b) VALUES ('abc', 11, 'y');
SELECT rowid, a, b FROM t ORDER BY rowid;

INSERT INTO t(a,rowid,b) VALUES(13,17,'reverse');
INSERT INTO t(oid,a,b) VALUES('ignored',19,'oid');
INSERT INTO t(_rowid_,a,b) VALUES('ignored',23,'underscore');
INSERT INTO t(a,oid,b) VALUES('ignored',29,'oid-last');
INSERT INTO t(rowid,a,b) VALUES(100,NULL,'allocate');
INSERT INTO t(a,rowid,b) VALUES(100,NULL,'allocate-again');
INSERT INTO t(rowid,oid,a,_rowid_,b) VALUES('bad','bad','bad',41,'four');
SELECT rowid,a,b FROM t ORDER BY rowid;
CREATE TABLE shadow(a INTEGER PRIMARY KEY,rowid,oid,_rowid_);
INSERT INTO shadow(rowid,a,oid,_rowid_) VALUES('r',7,'o','u');
SELECT a,rowid,oid,_rowid_ FROM shadow;
