-- Independent cursors coexist on the same tree, including nested correlations.
CREATE TABLE t(a INTEGER PRIMARY KEY,b,c TEXT COLLATE NOCASE);
INSERT INTO t VALUES(1,10,'a'),(2,20,'B'),(3,20,'b'),(4,NULL,'d');
SELECT a FROM t WHERE b IN (SELECT b FROM t WHERE a<3);
SELECT a,(SELECT sum(i.b) FROM t AS i WHERE i.a<=o.a) FROM t AS o;
SELECT a FROM t AS o WHERE EXISTS(SELECT 1 FROM t AS i WHERE i.b=o.b AND i.a<>o.a);
SELECT count(*) FROM t AS o WHERE b>(SELECT avg(i.b) FROM t AS i WHERE i.a<o.a);
SELECT a FROM t AS o WHERE b=(SELECT max(i.b) FROM t AS i WHERE i.a<=o.a) LIMIT 2 OFFSET 1;
SELECT a,(SELECT count(*) FROM t AS i WHERE EXISTS(SELECT 1 FROM t AS j WHERE j.a=i.a AND j.b=o.b)) FROM t AS o;
SELECT * FROM (SELECT a,c FROM t WHERE b=20) ORDER BY a DESC LIMIT 1;
CREATE VIEW v AS SELECT a,c FROM t WHERE b=20;
SELECT * FROM v;
-- Shapes that retain materialized sources, and existing access/order paths.
SELECT DISTINCT c FROM t ORDER BY c;
SELECT c,count(*),sum(b) FROM t GROUP BY c ORDER BY c;
SELECT count(DISTINCT c),group_concat(c ORDER BY b DESC,a) FROM t;
SELECT o.a,i.a FROM t AS o JOIN t AS i ON i.b=o.b ORDER BY o.a,i.a;
SELECT o.a,i.a FROM t AS o LEFT JOIN t AS i ON i.a=o.b ORDER BY o.a;
SELECT a FROM t WHERE a>=2 LIMIT 2;
CREATE INDEX tc ON t(c);
SELECT a,c FROM t WHERE c='b';
SELECT a,c FROM t ORDER BY c DESC;
SELECT count(*) FROM t NOT INDEXED WHERE b=20;
SELECT count(*) FROM t INDEXED BY tc WHERE b=20;
-- DML must retain its snapshot and existing live-source behavior.
INSERT INTO t SELECT a+10,b,c FROM t WHERE a<3;
UPDATE t SET b=(SELECT count(*) FROM t AS i WHERE i.a<t.a) WHERE a>10;
DELETE FROM t WHERE a IN (SELECT a FROM t WHERE a>10);
SELECT * FROM t;
CREATE TEMP TABLE tt(a,b);
INSERT INTO tt VALUES(1,10),(2,20),(3,30);
SELECT a,(SELECT sum(i.b) FROM temp.tt AS i WHERE i.a<=o.a) FROM temp.tt AS o;
SELECT a FROM temp.tt AS o WHERE b>(SELECT avg(i.b) FROM temp.tt AS i WHERE i.a<o.a);
SELECT a FROM t AS o WHERE EXISTS(SELECT 1 FROM temp.tt AS i WHERE i.a=o.a);
