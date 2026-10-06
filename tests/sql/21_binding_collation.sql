CREATE TABLE c(a TEXT COLLATE NOCASE, b INTEGER, z BLOB);
INSERT INTO c VALUES('A',1,'1'),('1',2,1);
SELECT a, CASE a WHEN 'a' THEN 'yes' WHEN 1 THEN 'one' ELSE 'no' END, CASE b WHEN '1' THEN 'yes' ELSE 'no' END FROM c ORDER BY rowid;
SELECT 1=(SELECT a FROM c WHERE rowid=2), '1'=(SELECT b FROM c WHERE rowid=1);
SELECT a = 'a', a COLLATE BINARY = 'a', (a || '') COLLATE NOCASE = 'a', +a='a' FROM c ORDER BY rowid;
SELECT 'A' IN ('a' COLLATE NOCASE), 'A' COLLATE NOCASE IN ('a'), a IN (z) FROM c ORDER BY rowid;
SELECT a AS label FROM c WHERE label='a';
SELECT b AS n FROM c ORDER BY n+1 DESC;
SELECT 'fallback', "fallback", true, false, 2 IS TRUE, 0 IS FALSE, NULL IS TRUE;
CREATE TABLE n(id INTEGER PRIMARY KEY, value);
INSERT INTO n VALUES(3,'v');
.headers on
SELECT rowid, oid, _rowid_, id, n.id, (id), +id, value||'x', 'lit', "missing" FROM n;
SELECT * FROM (SELECT 1 AS x,2 AS x,3 AS X);
.headers off
