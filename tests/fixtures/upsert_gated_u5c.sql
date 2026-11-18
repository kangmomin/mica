-- case: p05-journal-func-values-upsert
-- source: u5/scratch/triage-it3/p05-journal-func-values-upsert
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(abs(2)),(3) ON CONFLICT DO NOTHING;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;

-- case: p08-journal-func-set
-- source: u5/scratch/triage-it3/p08-journal-func-set
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v); INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1),(3,2) ON CONFLICT DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;

-- case: p09-journal-nofunc-set
-- source: u5/scratch/triage-it3/p09-journal-nofunc-set
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v); INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1),(3,2) ON CONFLICT DO UPDATE SET v=excluded.v;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;

-- case: p10-journal-func-unemitted
-- source: u5/scratch/triage-it3/p10-journal-func-unemitted
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(1),(2) ON CONFLICT(id) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;

-- case: p11-journal-func-emitted-null
-- source: u5/scratch/triage-it3/p11-journal-func-emitted-null
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(id,v) VALUES(NULL,1),(NULL,2) ON CONFLICT(id) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;

-- case: p12-journal-inline-coalesce
-- source: u5/scratch/triage-it3/p12-journal-inline-coalesce
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(coalesce(2,0)),(3) ON CONFLICT DO NOTHING;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;

-- case: p4x-journal-partial-full-function
-- source: u5/scratch/triage-it3/p4x-journal-partial-full-function
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t VALUES(9223372036854775806,'a',1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(k,v) VALUES('b',2),('c',3) ON CONFLICT(k) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep',count(*) FROM keep;
SELECT 'row',id,k,v FROM t;
SELECT 'counters',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',seq FROM sqlite_sequence WHERE name='t';
COMMIT;

-- case: b3
-- source: u5/scratch/v5/b3.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t VALUES(9223372036854775806,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1),(3,2) ON CONFLICT(k) DO NOTHING;
SELECT 'keep',count(*) FROM keep;
COMMIT;

-- case: agent-dead-where
-- source: u5/scratch/it4/agent-dead-where.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1),(3,2) ON CONFLICT DO UPDATE SET v=excluded.v WHERE 1 OR abs(excluded.v);
SELECT 'keep',count(*) FROM keep;
SELECT 't',id,k,v FROM t;
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;

-- case: agent-exists-projection
-- source: u5/scratch/it4/agent-exists-projection.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,EXISTS(SELECT abs(1))),(3,2) ON CONFLICT DO NOTHING;
SELECT 'keep',count(*) FROM keep;
SELECT 't',id,k,v FROM t;
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;

-- case: agent-rowid-mismatch-nothing
-- source: u5/scratch/it4/agent-rowid-mismatch-nothing.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t VALUES(11,1),('abc',2) ON CONFLICT(id) DO NOTHING;
SELECT 'row',id,v FROM t;
SELECT 'keep',count(*) FROM keep;
SELECT 'counters',changes(),total_changes(),last_insert_rowid();
COMMIT;
SELECT 'after',count(*) FROM t;

-- case: agent-rowid-mismatch-update
-- source: u5/scratch/it4/agent-rowid-mismatch-update.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t VALUES(11,1),('abc',2) ON CONFLICT(id) DO UPDATE SET v=excluded.v;
SELECT 'row',id,v FROM t;
SELECT 'keep',count(*) FROM keep;
SELECT 'counters',changes(),total_changes(),last_insert_rowid();
COMMIT;
SELECT 'after',count(*) FROM t;

-- case: agent-rowid-mismatch-function-update
-- source: u5/scratch/it4/agent-rowid-mismatch-function-update.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t VALUES(11,1),('abc',2) ON CONFLICT(id) DO UPDATE SET v=abs(excluded.v);
SELECT 'row',id,v FROM t;
SELECT 'keep',count(*) FROM keep;
SELECT 'counters',changes(),total_changes(),last_insert_rowid();
COMMIT;
SELECT 'after',count(*) FROM t;

-- case: arch-journal-exists_list-upsert
-- source: u5/scratch/it4/arch-journal-exists_list-upsert.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v);
INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(EXISTS(SELECT abs(2))),(3) ON CONFLICT DO NOTHING;
SELECT 'keep',count(*) FROM keep;
COMMIT;

-- case: values-exists-projection-upsert
-- source: u5/scratch/it4/edge-journal/values-exists-projection-upsert.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v);
INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(v) VALUES(EXISTS(SELECT abs(7))),(3) ON CONFLICT DO NOTHING;
SELECT count(*) FROM keep;
COMMIT;

-- case: scalar-expression-index-upsert
-- source: u5/scratch/it4/edge-journal/scalar-expression-index-upsert.sql
CREATE TABLE aux(v);
INSERT INTO aux VALUES(7);
CREATE INDEX ia ON aux(abs(v));
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v,w);
INSERT INTO t VALUES(9223372036854775807,1,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(v) VALUES((SELECT abs(v) FROM aux INDEXED BY ia)),(3) ON CONFLICT DO NOTHING;
SELECT count(*) FROM keep;
COMMIT;

