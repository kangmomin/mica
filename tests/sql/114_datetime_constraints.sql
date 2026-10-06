-- Runtime PURE_DATE checks occur only at date.c impurity sites.
CREATE TABLE ck0(x CHECK(date('now')));
INSERT INTO ck0 VALUES(1);
SELECT * FROM ck0;
CREATE TABLE ck1(x CHECK(date()));
INSERT INTO ck1 VALUES(1);
SELECT * FROM ck1;
CREATE TABLE ck2(x CHECK(time('now')));
INSERT INTO ck2 VALUES(1);
SELECT * FROM ck2;
CREATE TABLE ck3(x CHECK(datetime('subsec')));
INSERT INTO ck3 VALUES(1);
SELECT * FROM ck3;
CREATE TABLE ck4(x CHECK(julianday('subsecond')));
INSERT INTO ck4 VALUES(1);
SELECT * FROM ck4;
CREATE TABLE ck5(x CHECK(unixepoch()));
INSERT INTO ck5 VALUES(1);
SELECT * FROM ck5;
CREATE TABLE ck6(x CHECK(strftime('%Y')));
INSERT INTO ck6 VALUES(1);
SELECT * FROM ck6;
CREATE TABLE ck7(x CHECK(strftime() IS NULL));
INSERT INTO ck7 VALUES(1);
SELECT * FROM ck7;
CREATE TABLE ck8(x CHECK(date(NULL,'localtime')));
INSERT INTO ck8 VALUES(1);
SELECT * FROM ck8;
CREATE TABLE ck9(x CHECK(date('bad','localtime')));
INSERT INTO ck9 VALUES(1);
SELECT * FROM ck9;
CREATE TABLE ck10(x CHECK(date('now',NULL)));
INSERT INTO ck10 VALUES(1);
SELECT * FROM ck10;
CREATE TABLE ck11(x CHECK(datetime('2000-01-01Z','localtime')));
INSERT INTO ck11 VALUES(1);
SELECT * FROM ck11;
CREATE TABLE ck12(x CHECK(datetime('2000-01-01 00:00Z','utc')));
INSERT INTO ck12 VALUES(1);
SELECT * FROM ck12;
CREATE TABLE ck13(x CHECK(datetime('2000-01-01','localtime')));
INSERT INTO ck13 VALUES(1);
SELECT * FROM ck13;
CREATE TABLE ck14(x CHECK(timediff(NULL,'now')));
INSERT INTO ck14 VALUES(1);
SELECT * FROM ck14;
CREATE TABLE ck15(x CHECK(timediff('now',NULL)));
INSERT INTO ck15 VALUES(1);
SELECT * FROM ck15;
CREATE TABLE ck16(x CHECK(CASE WHEN 1 THEN 1 ELSE date('now') END));
INSERT INTO ck16 VALUES(1);
SELECT * FROM ck16;
CREATE TABLE ck17(x CHECK(date('2000-01-01') IS NOT NULL));
INSERT INTO ck17 VALUES(1);
SELECT * FROM ck17;
CREATE TABLE indexed(x);
CREATE INDEX prohibited ON indexed(CURRENT_DATE);
CREATE INDEX prohibited ON indexed(x) WHERE CURRENT_DATE;
CREATE INDEX prohibited ON indexed(CURRENT_TIME);
CREATE INDEX prohibited ON indexed(x) WHERE CURRENT_TIME;
CREATE INDEX prohibited ON indexed(CURRENT_TIMESTAMP);
CREATE INDEX prohibited ON indexed(x) WHERE CURRENT_TIMESTAMP;
CREATE INDEX prohibited ON indexed("CURRENT_TIMESTAMP"(x));
CREATE INDEX prohibited ON indexed(x) WHERE "CURRENT_TIMESTAMP"(x);
CREATE INDEX date_index ON indexed(date(x));
INSERT INTO indexed VALUES('2000-01-01');
INSERT INTO indexed VALUES('now');
SELECT * FROM indexed;
-- O2 = /workspace/best-of-opus-5.5-opus/oracle/o2build/sqlite3
-- O2 command: O2 -batch :memory: < tests/sql/114_datetime_constraints.sql
-- UPDATE and a colliding REPLACE each report "non-deterministic use of date()
-- in an index"; after each failure the row remains 1|2000-01-01.
UPDATE indexed SET x='now';
SELECT rowid,x FROM indexed;
INSERT OR REPLACE INTO indexed(rowid,x) VALUES(1,'now');
SELECT rowid,x FROM indexed;
DROP INDEX date_index;
CREATE INDEX partial_date ON indexed(x) WHERE date(x) IS NOT NULL;
INSERT INTO indexed VALUES('now');
-- The same O2 command gives the same errors/unchanged row for a partial WHERE.
UPDATE indexed SET x='now';
SELECT rowid,x FROM indexed;
INSERT OR REPLACE INTO indexed(rowid,x) VALUES(1,'now');
SELECT rowid,x FROM indexed;
DROP INDEX partial_date;
CREATE INDEX constant_date ON indexed(date('now'));
SELECT * FROM indexed;
CREATE TABLE normal_default(x DEFAULT (date('now'))); INSERT INTO normal_default DEFAULT VALUES; SELECT typeof(x),length(x) FROM normal_default; DELETE FROM normal_default;

-- Same O2 command: UPDATE reports "non-deterministic use of date() in a CHECK
-- constraint" and leaves 2000-01-01 in the table.
CREATE TABLE check_update(x CHECK(date(x)));
INSERT INTO check_update VALUES('2000-01-01');
UPDATE check_update SET x='now';
SELECT x FROM check_update;
-- CHECKs run in declaration order: the middle purity error wins over x<100.
-- O2 reports that purity error for (200,'now'), "CHECK constraint failed: x>0"
-- for (0,'now'), and "CHECK constraint failed: x<100" for (200,'2000-01-01').
-- Both counts stay zero.
CREATE TABLE check_order(x,y,CHECK(x>0),CHECK(date(y)),CHECK(x<100));
INSERT INTO check_order VALUES(200,'now');
SELECT count(*) FROM check_order;
INSERT INTO check_order VALUES(0,'now');
INSERT INTO check_order VALUES(200,'2000-01-01');
SELECT count(*) FROM check_order;
