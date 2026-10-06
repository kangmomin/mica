-- create-unique-index-error-precedence: differential regression against SQLite 3.45.1.
CREATE TABLE t(b);
INSERT INTO t VALUES (1), (-1), (-9223372036854775808);
CREATE UNIQUE INDEX i ON t(abs(b));

SELECT name FROM sqlite_schema WHERE type='index' ORDER BY name;
CREATE INDEX ordinary ON t(abs(b));
CREATE UNIQUE INDEX partial_ok ON t(abs(b)) WHERE b>0;
CREATE UNIQUE INDEX partial_bad ON t(abs(b)) WHERE b<>0;
CREATE TABLE duplicate(a,b);
INSERT INTO duplicate VALUES(1,1),(1,2),(2,-9223372036854775808);
CREATE UNIQUE INDEX multikey ON duplicate(a,abs(b));
CREATE UNIQUE INDEX dupkey ON duplicate(a);
SELECT name FROM sqlite_schema WHERE type='index' ORDER BY name;
