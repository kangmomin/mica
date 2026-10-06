-- P2 §3.1: SQL-visible outcomes of UPDATE index maintenance. Physical index
-- representations are covered separately by storage_review's O2 observers.
CREATE TABLE t(id INTEGER PRIMARY KEY, a, n NUMERIC, r REAL, x TEXT,
               c TEXT COLLATE NOCASE, b, e, f, u);
CREATE INDEX ia ON t(a);
CREATE INDEX inum ON t(n);
CREATE INDEX ir ON t(r);
CREATE INDEX ix ON t(x);
CREATE INDEX ic ON t(c);
CREATE INDEX ie ON t(abs(e));
CREATE INDEX iadd ON t(a+0);
CREATE INDEX ip ON t(a) WHERE b>0;
CREATE INDEX ipe ON t(e) WHERE e>0;
CREATE INDEX im ON t(a,b DESC);
CREATE UNIQUE INDEX iu ON t(u DESC);
INSERT INTO t VALUES(1,1,1,1,'1','Key',1,1,0,10),
                    (2,1.0,2.5,2.5,'2','two',0,-2,0,20),
                    (3,'1','3',3,'3','THREE',1,3.0,0,30);

-- Unindexed UPDATE: table scan and every index still see the same keys/rowids.
UPDATE t SET f=f+1;
SELECT changes(),total_changes();
SELECT * FROM t NOT INDEXED ORDER BY id;
SELECT id,a,typeof(a) FROM t INDEXED BY ia ORDER BY a,id;
SELECT id,n,typeof(n) FROM t INDEXED BY inum ORDER BY n,id;
SELECT id,r,typeof(r) FROM t INDEXED BY ir ORDER BY r,id;
SELECT id,x,typeof(x) FROM t INDEXED BY ix ORDER BY x,id;
SELECT id,c,hex(c) FROM t INDEXED BY ic ORDER BY c,id;
SELECT id,abs(e),typeof(abs(e)) FROM t INDEXED BY ie ORDER BY abs(e),id;
SELECT id,a+0,typeof(a+0) FROM t INDEXED BY iadd ORDER BY a+0,id;
SELECT id,a FROM t INDEXED BY ip WHERE b>0 ORDER BY a,id;
SELECT id,e FROM t INDEXED BY ipe WHERE e>0 ORDER BY e,id;
SELECT id,a,b FROM t INDEXED BY im ORDER BY a,b DESC,id;
SELECT id,u FROM t INDEXED BY iu ORDER BY u DESC,id;
PRAGMA integrity_check;

UPDATE t SET a=a,n=n,r=r,x=x,c=c,b=b,e=e,u=u;
SELECT changes(),total_changes();
PRAGMA integrity_check;
UPDATE t SET a=1.0,n=1.0,r=1.0,x=1.0,u=10.0 WHERE id=1;
SELECT changes(),total_changes();
SELECT id,a,typeof(a),n,typeof(n),r,typeof(r),x,typeof(x),u,typeof(u)
  FROM t NOT INDEXED ORDER BY id;
SELECT id,a,typeof(a) FROM t INDEXED BY ia ORDER BY a,id;
SELECT id,u,typeof(u) FROM t INDEXED BY iu ORDER BY u DESC,id;
UPDATE t SET a=1 WHERE id=2;
UPDATE t SET a=1,n='1',r='1',x=1 WHERE id=3;
SELECT changes(),total_changes();
SELECT id,a,typeof(a),n,typeof(n),r,typeof(r),x,typeof(x) FROM t ORDER BY id;
UPDATE t SET a='1',n=1,r=1,x='1' WHERE id=3;
SELECT id,a,typeof(a),n,typeof(n),r,typeof(r),x,typeof(x) FROM t ORDER BY id;
UPDATE t SET a=0.0 WHERE id=1;
UPDATE t SET a=-0.0 WHERE id=1;
SELECT a,typeof(a),quote(a),hex(a) FROM t INDEXED BY ia WHERE a=0;
UPDATE t SET a=2 WHERE id=1;
UPDATE t SET c='KEY' WHERE id=1;
SELECT id,c,hex(c) FROM t INDEXED BY ic ORDER BY c,id;
PRAGMA integrity_check;

-- Same key entering/leaving a partial index whose WHERE names another column.
UPDATE t SET b=1 WHERE id=2;
SELECT id,a,typeof(a) FROM t INDEXED BY ip WHERE b>0 ORDER BY a,id;
UPDATE t SET b=0 WHERE id=1;
SELECT id,a,typeof(a) FROM t INDEXED BY ip WHERE b>0 ORDER BY a,id;
-- abs(e) stays equal under a sign change; partial e>0 membership changes.
UPDATE t SET e=-e WHERE id IN (1,2);
SELECT id,abs(e),typeof(abs(e)) FROM t INDEXED BY ie ORDER BY abs(e),id;
SELECT id,e FROM t INDEXED BY ipe WHERE e>0 ORDER BY e,id;
UPDATE t SET e=1.0 WHERE id=1;
SELECT id,abs(e),typeof(abs(e)) FROM t INDEXED BY ie ORDER BY abs(e),id;
SELECT id,a+0,typeof(a+0) FROM t INDEXED BY iadd ORDER BY a+0,id;
PRAGMA integrity_check;

-- IPK and explicit rowid assignments keep every index's rowid current.
UPDATE t SET id=id+100 WHERE id=1;
UPDATE t SET rowid=rowid+100 WHERE id=2;
SELECT changes(),total_changes();
SELECT id,a,b FROM t NOT INDEXED ORDER BY id;
SELECT rowid,a,b FROM t INDEXED BY im ORDER BY a,b DESC,rowid;
SELECT rowid,u FROM t INDEXED BY iu ORDER BY u DESC,rowid;
PRAGMA integrity_check;

CREATE TABLE log(event,id,old_a,new_a);
CREATE TRIGGER bu BEFORE UPDATE OF f ON t WHEN old.id=101 BEGIN
  UPDATE t SET a=40.0 WHERE id=old.id;
  INSERT INTO log VALUES('before',old.id,old.a,new.a);
END;
CREATE TRIGGER au AFTER UPDATE OF f ON t WHEN old.id=101 BEGIN
  UPDATE t SET a=a+1.0 WHERE id=102;
  INSERT INTO log VALUES('after',old.id,old.a,new.a);
END;
UPDATE t SET f=f+1 WHERE id IN (101,102);
SELECT changes(),total_changes();
SELECT * FROM log ORDER BY rowid;
SELECT id,a,typeof(a),f FROM t NOT INDEXED ORDER BY id;
SELECT id,a,typeof(a) FROM t INDEXED BY ia ORDER BY a,id;
SELECT id,a+0,typeof(a+0) FROM t INDEXED BY iadd ORDER BY a+0,id;
PRAGMA integrity_check;

-- UNIQUE errors, retained FAIL prefix, and a REPLACE victim with many indexes.
UPDATE OR ABORT t SET u=99;
SELECT changes(),total_changes();
SELECT id,u FROM t INDEXED BY iu ORDER BY u DESC,id;
PRAGMA integrity_check;
UPDATE OR FAIL t SET u=99;
SELECT changes(),total_changes();
SELECT id,u FROM t INDEXED BY iu ORDER BY u DESC,id;
PRAGMA integrity_check;
UPDATE OR IGNORE t SET u=99;
SELECT changes(),total_changes();
SELECT id,u FROM t INDEXED BY iu ORDER BY u DESC,id;
UPDATE OR REPLACE t SET u=20 WHERE id=101;
SELECT changes(),total_changes();
SELECT id,a,b,u FROM t NOT INDEXED ORDER BY id;
SELECT id,a,b FROM t INDEXED BY im ORDER BY a,b DESC,id;
SELECT id,u FROM t INDEXED BY iu ORDER BY u DESC,id;
SELECT id,abs(e) FROM t INDEXED BY ie ORDER BY abs(e),id;
PRAGMA integrity_check;
