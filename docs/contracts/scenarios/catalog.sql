-- T0c suite (3): catalog and schema-generation scenarios.
--
-- Format: each scenario starts with a "scenario:" marker comment and runs on a fresh in-memory
-- connection. The following "requires:" comment names the earliest engine stage whose
-- capabilities cover every statement of the scenario (prefix closure, prepared-statement
-- actions included):
--   E1  DDL (tables, indexes, and views/triggers as stored schema objects), INSERT ... VALUES,
--       UPDATE/DELETE without subqueries, transactions, the frozen PRAGMAs;
--   E2  plus single-table SELECT (including sqlite_schema / sqlite_temp_schema), compounds and
--       VALUES lists of such SELECTs, and retained prepared statements;
--   E3  plus joins, subqueries and executing views (engine stage E3);
--   E4  plus firing triggers.
-- Stage Ek accepts the scenarios labelled E1..Ek; I1 requires every scenario. No scenario uses
-- EXPLAIN: plan output is the optimizer's (stage E5), outside these labels.
--
-- Each statement is executed in order on Mica and on O2; outcomes are compared under the typed
-- policy of docs/contracts/comparison.md (normal lane: exact typed rows; error lane: phase +
-- primary result code), together with is_autocommit() after every statement.
-- Directives: "-- @prepare <name>: <sql>" prepares one statement and keeps it (PREPARED). The handle
-- is declared from its @prepare until its @finalize, whatever the outcome: a prepare error,
-- ERR(prepare, primary code), or SQL holding only comments and empty ';' statements, EMPTY, keeps no
-- statement, a later directive naming that handle prints NO SUCH STATEMENT and the run goes on, and
-- @finalize releases it. SQL holding only whitespace, or more than one statement, is a malformed
-- directive (the run stops at a second statement after a first that prepares). scripts/check-
-- scenarios.py rejects both, and any directive but @finalize on a handle whose @prepare is EMPTY
-- (statically known to hold none); a prepare error only O2 reveals leaves the run going on.
-- "-- @run <name>" resets it, steps it to completion and compares the outcome. Retained statements
-- follow the rules of api.sql (re-preparation, PRAGMA first executions, no schema_version write
-- while statements are prepared).

-- scenario: schema-cookie-follows-commits-and-rollbacks
-- requires: E1
PRAGMA schema_version;
CREATE TABLE a(x);
PRAGMA schema_version;
BEGIN;
CREATE TABLE b(x);
CREATE TABLE c(x);
PRAGMA schema_version;
ROLLBACK;
PRAGMA schema_version;
BEGIN;
CREATE INDEX a_x ON a(x);
DROP INDEX a_x;
COMMIT;
PRAGMA schema_version;
INSERT INTO a VALUES(3), (1), (2);
CREATE INDEX a_live ON a(x);
PRAGMA schema_version;
REINDEX;
REINDEX a_live;
REINDEX a;
PRAGMA schema_version;
CREATE TABLE IF NOT EXISTS a(y);
DROP TABLE IF EXISTS nosuch;
PRAGMA schema_version;
PRAGMA user_version = 42;
PRAGMA user_version;
PRAGMA schema_version;

-- scenario: ddl-rollback-restores-catalog
-- requires: E2
CREATE TABLE keep(x);
BEGIN;
CREATE TABLE t(x, y);
CREATE INDEX t_y ON t(y);
CREATE VIEW v AS SELECT x FROM t;
CREATE TRIGGER t_del AFTER DELETE ON t BEGIN INSERT INTO keep VALUES(old.x); END;
INSERT INTO t VALUES(1, 2);
SELECT rowid, type, name, tbl_name, sql FROM sqlite_schema ORDER BY rowid;
ROLLBACK;
SELECT rowid, type, name, tbl_name, sql FROM sqlite_schema ORDER BY rowid;
SELECT count(*) FROM keep;
CREATE TABLE t(z);
CREATE INDEX t_y ON t(z);
SELECT rowid, type, name, tbl_name, sql FROM sqlite_schema ORDER BY rowid;
PRAGMA schema_version;

-- scenario: drop-table-rollback-restores-table-indexes-and-data
-- requires: E2
CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT UNIQUE, c);
CREATE INDEX t_c ON t(c DESC);
INSERT INTO t VALUES(1, 'one', 10), (2, 'two', 20), (3, 'three', 30);
PRAGMA index_list(t);
BEGIN;
DROP TABLE t;
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;
SELECT * FROM t;
ROLLBACK;
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;
PRAGMA index_list(t);
PRAGMA index_xinfo(t_c);
SELECT a, b, c FROM t ORDER BY c DESC;
INSERT INTO t VALUES(4, 'one', 40);
SELECT a FROM t WHERE c > 15 ORDER BY a;
PRAGMA integrity_check;

-- scenario: autoindex-numbering-and-index-list-order
-- requires: E2
CREATE TABLE t(a UNIQUE, b, c, d, PRIMARY KEY(c), UNIQUE(b, d));
CREATE INDEX t_b ON t(b DESC);
CREATE TABLE u(x INTEGER PRIMARY KEY, y UNIQUE ON CONFLICT REPLACE, z);
CREATE INDEX u_z ON u(z);
CREATE UNIQUE INDEX u_zy ON u(z, y);
SELECT rowid, type, name, tbl_name, sql FROM sqlite_schema ORDER BY rowid;
PRAGMA table_info(t);
PRAGMA index_list(t);
PRAGMA index_list(u);
PRAGMA index_xinfo(sqlite_autoindex_t_1);
PRAGMA index_xinfo(sqlite_autoindex_t_2);
PRAGMA index_xinfo(sqlite_autoindex_t_3);
PRAGMA index_info(t_b);
PRAGMA index_xinfo(t_b);
BEGIN;
DROP INDEX t_b;
CREATE INDEX t_b ON t(b DESC);
CREATE INDEX t_a ON t(a);
PRAGMA index_list(t);
ROLLBACK;
PRAGMA index_list(t);
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;
CREATE INDEX t_d ON t(d);
DROP INDEX t_b;
CREATE INDEX t_b ON t(b DESC);
PRAGMA index_list(t);
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;
DROP TABLE u;
CREATE TABLE v(w);
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;

-- scenario: failed-ddl-statement-is-atomic
-- requires: E2
CREATE TABLE t(x);
INSERT INTO t VALUES(1), (1), (2);
BEGIN;
CREATE TABLE u(y);
CREATE UNIQUE INDEX t_x ON t(x);
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;
INSERT INTO u VALUES(5);
COMMIT;
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;
SELECT y FROM u;
CREATE TABLE u(z);
DROP TABLE nosuch;
PRAGMA schema_version;

-- scenario: prepared-statement-sees-schema-changes
-- requires: E2
CREATE TABLE t(a, b);
INSERT INTO t VALUES(1, 2);
-- @prepare s: SELECT * FROM t
-- @run s
DROP TABLE t;
-- @run s
CREATE TABLE t(a, b, c);
INSERT INTO t VALUES(7, 8, 9);
-- @run s
BEGIN;
DROP TABLE t;
CREATE TABLE t(q);
INSERT INTO t VALUES('in txn');
-- @run s
ROLLBACK;
-- @run s

-- scenario: temp-shadows-main
-- requires: E2
CREATE TABLE t(x);
INSERT INTO t VALUES('main');
CREATE TEMP TABLE t(x);
INSERT INTO t VALUES('temp');
SELECT x FROM t;
SELECT x FROM main.t;
SELECT x FROM temp.t;
SELECT rowid, type, name FROM sqlite_temp_schema ORDER BY rowid;
BEGIN;
DROP TABLE temp.t;
SELECT x FROM t;
ROLLBACK;
SELECT x FROM t;
DROP TABLE t;
SELECT x FROM t;
PRAGMA temp.schema_version;
PRAGMA main.schema_version;

-- scenario: names-are-case-insensitive
-- requires: E2
CREATE TABLE Mixed(Col);
INSERT INTO MIXED(COL) VALUES(1);
SELECT col FROM mixed;
CREATE TABLE mixed(x);
CREATE INDEX IDX ON mixed(col);
CREATE INDEX idx ON mixed(col);
DROP INDEX Idx;
SELECT rowid, name, tbl_name FROM sqlite_schema ORDER BY rowid;

-- scenario: statement-error-inside-transaction-keeps-ddl
-- requires: E2
BEGIN;
CREATE TABLE a(x PRIMARY KEY);
INSERT INTO a VALUES(1);
INSERT INTO a VALUES(1);
INSERT INTO nosuch VALUES(1);
CREATE TABLE a(y);
COMMIT;
SELECT x FROM a;
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;

-- scenario: dangling-view-fails-at-use
-- requires: E3
CREATE TABLE dst(y);
INSERT INTO dst VALUES(1);
CREATE VIEW v AS SELECT y FROM dst;
SELECT y FROM v;
DROP TABLE dst;
SELECT rowid, name FROM sqlite_schema ORDER BY rowid;
SELECT y FROM v;
CREATE TABLE dst(y);
INSERT INTO dst VALUES(3);
SELECT y FROM v;
BEGIN;
DROP VIEW v;
ROLLBACK;
SELECT y FROM v;

-- scenario: restored-trigger-fires
-- requires: E4
CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT);
CREATE TABLE log(m);
CREATE TRIGGER t_del AFTER DELETE ON t BEGIN INSERT INTO log VALUES(old.b); END;
INSERT INTO t VALUES(1, 'one'), (2, 'two');
BEGIN;
DROP TABLE t;
ROLLBACK;
DELETE FROM t WHERE a = 2;
SELECT m FROM log;
BEGIN;
DROP TRIGGER t_del;
DELETE FROM t WHERE a = 1;
ROLLBACK;
SELECT m FROM log;
DELETE FROM t WHERE a = 1;
SELECT m FROM log ORDER BY m;

-- scenario: dangling-trigger-target-fails-at-use
-- requires: E4
CREATE TABLE src(x);
CREATE TABLE dst(y);
CREATE TRIGGER src_ins AFTER INSERT ON src BEGIN INSERT INTO dst VALUES(new.x); END;
INSERT INTO src VALUES(1);
SELECT y FROM dst;
DROP TABLE dst;
INSERT INTO src VALUES(2);
SELECT x FROM src;
CREATE TABLE dst(y);
INSERT INTO src VALUES(3);
SELECT y FROM dst;
