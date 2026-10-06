-- U4 v6 §3 / Rejected Decision 4. Promote after rebasing onto U2a and E1.
-- All expected results below were measured with the pinned O2 3.45.1 shell.
-- These are existing evaluator defects; U4 must not change evaluation order.

-- E1 it3 edge #6: single-VALUES IPK is reevaluated after a BEFORE trigger.
-- This block runs first, so total_changes starts at zero.
CREATE TABLE ids(id INTEGER PRIMARY KEY,ts DEFAULT CURRENT_TIMESTAMP);
CREATE TABLE audit(x);
CREATE TRIGGER before_id BEFORE INSERT ON ids BEGIN INSERT INTO audit VALUES(new.id); END;
INSERT INTO ids(id,ts) VALUES(total_changes()+1,'fixed');
SELECT id,ts FROM ids;
SELECT x FROM audit;
-- O2: 2|fixed / 1

-- E1 it3 edge #5: duplicate target columns use the first occurrence.
CREATE TABLE duplicate_targets(x,ts DEFAULT CURRENT_TIMESTAMP);
INSERT INTO duplicate_targets(x,x,ts) VALUES(1,2,'fixed');
SELECT x,ts FROM duplicate_targets ORDER BY rowid;
-- O2: 1|fixed
INSERT INTO duplicate_targets(x,x,ts) VALUES(3,4,'fixed'),(5,6,'fixed');
INSERT INTO duplicate_targets(x,x,ts) SELECT 7,8,'fixed';
CREATE TABLE source(x);
CREATE TRIGGER duplicates AFTER INSERT ON source BEGIN
  INSERT INTO duplicate_targets(x,x,ts) VALUES(new.x,new.x+1,'fixed');
END;
INSERT INTO source VALUES(9);
SELECT x,ts FROM duplicate_targets ORDER BY rowid;
-- O2: 1|fixed / 3|fixed / 5|fixed / 7|fixed / 9|fixed

-- Duplicate IPK/rowid targets retain the last occurrence (E1 contrast).
CREATE TABLE duplicate_ids(id INTEGER PRIMARY KEY,ts DEFAULT CURRENT_TIMESTAMP);
INSERT INTO duplicate_ids(id,id,ts) VALUES(3,4,'fixed');
INSERT INTO duplicate_ids(id,id,ts) VALUES(5,6,'fixed'),(7,8,'fixed');
INSERT INTO duplicate_ids(id,id,ts) SELECT 9,10,'fixed';
SELECT id,ts FROM duplicate_ids ORDER BY id;
-- O2: 4|fixed / 6|fixed / 8|fixed / 10|fixed

-- E1: supplied columns must not evaluate their DEFAULT expression.
CREATE TABLE overflow_default(x DEFAULT (date(abs(-9223372036854775808))));
INSERT INTO overflow_default(x) VALUES(1);
INSERT INTO overflow_default(x) VALUES(2),(3);
INSERT INTO overflow_default(x) SELECT 4;
CREATE TABLE feed(x);
CREATE TRIGGER supplied_default AFTER INSERT ON feed BEGIN
  INSERT INTO overflow_default(x) VALUES(new.x);
END;
INSERT INTO feed VALUES(5);
SELECT x FROM overflow_default ORDER BY rowid;
-- O2: 1 / 2 / 3 / 4 / 5; no integer-overflow errors.

-- Repeat with an unavailable local-time service: run with TZ=ABC5x for Mica,
-- or with a MemoryVfs without a local-time callback. O2 never evaluates DEFAULT.
CREATE TABLE local_default(x DEFAULT (datetime('2000-01-01','localtime')));
INSERT INTO local_default(x) VALUES(1);
INSERT INTO local_default(x) VALUES(2),(3);
INSERT INTO local_default(x) SELECT 4;
CREATE TABLE local_feed(x);
CREATE TRIGGER supplied_local AFTER INSERT ON local_feed BEGIN
  INSERT INTO local_default(x) VALUES(new.x);
END;
INSERT INTO local_feed VALUES(6);
SELECT x FROM local_default ORDER BY rowid;
-- O2: 1 / 2 / 3 / 4 / 6; no local-time/overflow errors.

-- E1: CHECK NULL OR a date call can short-circuit to a passing NULL.
CREATE TABLE check_or(x CHECK(x OR date('now')));
INSERT INTO check_or VALUES(NULL);
SELECT count(*) FROM check_or;
-- O2: 1; no determinism error.

-- E1: a NULL left operand in a partial-index AND cannot make it TRUE.
CREATE TABLE partial_null(x);
CREATE INDEX partial_date ON partial_null(x) WHERE x AND date('now');
INSERT INTO partial_null VALUES(NULL);
SELECT count(*) FROM partial_null;
-- O2: 1; no determinism error.

CREATE TABLE check_not(x CHECK(NOT(NULL AND date('now'))));
INSERT INTO check_not VALUES(1);
SELECT count(*) FROM check_not;
-- O2: 1; no determinism error.

-- E1: UPDATE only evaluates CHECKs that depend on updated columns.
CREATE TABLE check_update(x,y,ts DEFAULT CURRENT_TIMESTAMP,CHECK(changes()=0 OR date(x)));
DELETE FROM check_update WHERE 0; -- reset changes() before the initial INSERT
INSERT INTO check_update(x,y,ts) VALUES('now',1,'fixed');
UPDATE check_update SET y=2;
SELECT x,y,ts FROM check_update;
-- O2: now|2|fixed; no error from unrelated-column UPDATE.
CREATE TABLE changes_marker(x); INSERT INTO changes_marker VALUES(1);
UPDATE check_update SET x=x;
-- O2: Runtime error: non-deterministic use of date() in a CHECK constraint.

-- E2: UPDATE only maintains expression indexes affected by updated columns.
-- O2 command: /workspace/best-of-opus-5.5-opus/oracle/o2build/sqlite3 -batch
-- :memory: < tests/pending/datetime_eval_paths.sql
-- A writable-schema fixture is necessary to store 'now' under a date(x) index.
-- To compare Mica, run the setup through schema_version below with O2 on a
-- file DB, reopen a copy in each shell, then run just the UPDATE/SELECT probes.
-- Reloading via schema_version (or reopening) makes both shells see date(x).
CREATE TABLE index_update(x,y);
INSERT INTO index_update VALUES('now',1);
CREATE INDEX unrelated_date ON index_update(date('2000-01-01'));
.dbconfig defensive off
PRAGMA writable_schema=ON;
UPDATE sqlite_schema SET sql='CREATE INDEX unrelated_date ON index_update(date(x))' WHERE name='unrelated_date';
PRAGMA writable_schema=OFF;
PRAGMA schema_version=4242;
.dbconfig defensive on
UPDATE index_update SET y=2;
SELECT x,y FROM index_update NOT INDEXED;
-- O2: now|2, without evaluating date(x); Mica reports the index purity error
-- and leaves now|1. The same base defect occurs with abs(x) at i64::MIN.
-- Read the table directly, since this fixture deliberately rewrites the index.
UPDATE index_update SET x=x;
-- O2: Runtime error: non-deterministic use of date() in an index.

-- U2a: a constant term after the rowid does not require sorting extra rows.
CREATE TABLE ordered(id INTEGER PRIMARY KEY,a);
INSERT INTO ordered VALUES(1,1),(2,-9223372036854775808);
SELECT abs(a) FROM ordered ORDER BY id,CURRENT_TIMESTAMP LIMIT 1;
-- O2: 1; base a615372 reports integer overflow (also with literal constant).
