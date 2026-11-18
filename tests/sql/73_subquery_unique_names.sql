-- sqlite3ColumnsFromExprList strips suffixes and keeps one counter per column.
SELECT [a:2] FROM (SELECT 1 a,2 a,3 AS "a:1");
SELECT [A:3] FROM (SELECT 1 a,2 a,3 AS "a:1",4 AS A);
SELECT [a:1],[a:2] FROM (SELECT 1 AS "a:1",2 AS "a:1");
SELECT [a:2] FROM (SELECT 1 a,2 AS "a:01",3 AS "a:01",4 AS "a:01");
SELECT [a::1] FROM (SELECT 1 AS "a:",2 AS "a:");
CREATE VIEW v AS SELECT 1 a,2 a,3 AS "a:1",4 AS A;
PRAGMA table_info(v);
SELECT * FROM v;
CREATE TABLE c AS SELECT * FROM v;
PRAGMA table_info(c);
SELECT * FROM c;
CREATE TABLE c2 AS SELECT 1 AS "x:12",2 AS "x:12",3 x;
PRAGMA table_info(c2);
SELECT sql FROM sqlite_schema WHERE name IN ('c','c2') ORDER BY name;
