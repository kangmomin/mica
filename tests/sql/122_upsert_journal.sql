-- U5a §3-1: named source cases; expected results come from pinned O2.

-- case: a1
-- source: u5/scratch/v5/a1.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1) ON CONFLICT DO UPDATE SET v=excluded.v WHERE 1 OR abs(excluded.v);
SELECT 'keep',count(*) FROM keep;
COMMIT;
SELECT 'observe:a1',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: a2
-- source: u5/scratch/v5/a2.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL);
INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1),(3,2) ON CONFLICT DO UPDATE SET v=excluded.v WHERE 1 OR abs(excluded.v);
SELECT 'keep',count(*) FROM keep;
COMMIT;
SELECT 'observe:a2',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: a3
-- source: u5/scratch/v5/a3.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v CHECK(1));
INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(EXISTS(SELECT abs(2))),(3) ON CONFLICT DO NOTHING;
SELECT 'keep',count(*) FROM keep;
COMMIT;
SELECT 'observe:a3',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: a4
-- source: u5/scratch/v5/a4.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,u UNIQUE,v);
INSERT INTO t VALUES(9223372036854775807,1,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,u,v) VALUES(2,2,1),(3,3,2) ON CONFLICT(k) DO NOTHING;
SELECT 'keep',count(*) FROM keep;
COMMIT;
SELECT 'observe:a4',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","u","v",typeof("id"),typeof("k"),typeof("u"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_2" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: a5
-- source: u5/scratch/v5/a5.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t VALUES(9223372036854775806,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(id,k,v) VALUES(NULL,2,1),(NULL,3,2) ON CONFLICT(k) DO NOTHING;
SELECT 'keep',count(*) FROM keep;
COMMIT;
SELECT 'observe:a5',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: b1
-- source: u5/scratch/v5/b1.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,u UNIQUE,v NOT NULL CHECK(v>=0));
INSERT INTO t VALUES(9223372036854775807,1,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,u,v) VALUES(2,2,1) ON CONFLICT(k) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep',count(*) FROM keep;
COMMIT;
SELECT 'observe:b1',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","u","v",typeof("id"),typeof("k"),typeof("u"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_2" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: b2
-- source: u5/scratch/v5/b2.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t VALUES(9223372036854775806,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(id,k,v) VALUES(NULL,2,1),(NULL,3,2) ON CONFLICT(id) DO NOTHING;
SELECT 'keep',count(*) FROM keep;
COMMIT;
SELECT 'observe:b2',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: nn-p05-journal-func-values-upsert
-- source: u5/scratch/v5/nn-p05-journal-func-values-upsert.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v NOT NULL); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(abs(2)),(3) ON CONFLICT DO NOTHING;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:nn-p05-journal-func-values-upsert',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: nn-p08-journal-func-set
-- source: u5/scratch/v5/nn-p08-journal-func-set.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL); INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1),(3,2) ON CONFLICT DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:nn-p08-journal-func-set',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: nn-p09-journal-nofunc-set
-- source: u5/scratch/v5/nn-p09-journal-nofunc-set.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL); INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1),(3,2) ON CONFLICT DO UPDATE SET v=excluded.v;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:nn-p09-journal-nofunc-set',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: nn-p10-journal-func-unemitted
-- source: u5/scratch/v5/nn-p10-journal-func-unemitted.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v NOT NULL); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(1),(2) ON CONFLICT(id) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:nn-p10-journal-func-unemitted',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: nn-p11-journal-func-emitted-null
-- source: u5/scratch/v5/nn-p11-journal-func-emitted-null.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v NOT NULL); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(id,v) VALUES(NULL,1),(NULL,2) ON CONFLICT(id) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:nn-p11-journal-func-emitted-null',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: nn-p12-journal-inline-coalesce
-- source: u5/scratch/v5/nn-p12-journal-inline-coalesce.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v NOT NULL); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(coalesce(2,0)),(3) ON CONFLICT DO NOTHING;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:nn-p12-journal-inline-coalesce',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: nn-p4x-journal-partial-full-function
-- source: u5/scratch/v5/nn-p4x-journal-partial-full-function.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL);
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
SELECT 'observe:nn-p4x-journal-partial-full-function',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: sr-p05-journal-func-values-upsert
-- source: u5/scratch/v5/sr-p05-journal-func-values-upsert.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(abs(2)) ON CONFLICT DO NOTHING;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:sr-p05-journal-func-values-upsert',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: sr-p08-journal-func-set
-- source: u5/scratch/v5/sr-p08-journal-func-set.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v); INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1) ON CONFLICT DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:sr-p08-journal-func-set',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: sr-p09-journal-nofunc-set
-- source: u5/scratch/v5/sr-p09-journal-nofunc-set.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v); INSERT INTO t VALUES(9223372036854775807,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES(2,1) ON CONFLICT DO UPDATE SET v=excluded.v;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:sr-p09-journal-nofunc-set',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: sr-p10-journal-func-unemitted
-- source: u5/scratch/v5/sr-p10-journal-func-unemitted.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(1) ON CONFLICT(id) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:sr-p10-journal-func-unemitted',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: sr-p11-journal-func-emitted-null
-- source: u5/scratch/v5/sr-p11-journal-func-emitted-null.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(id,v) VALUES(NULL,1) ON CONFLICT(id) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:sr-p11-journal-func-emitted-null',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: sr-p12-journal-inline-coalesce
-- source: u5/scratch/v5/sr-p12-journal-inline-coalesce.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v); INSERT INTO t VALUES(9223372036854775807,1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(v) VALUES(coalesce(2,0)) ON CONFLICT DO NOTHING;
SELECT 'keep', count(*) FROM keep;
COMMIT;
SELECT 'after-commit', count(*) FROM keep;
SELECT 'observe:sr-p12-journal-inline-coalesce',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: sr-p4x-journal-partial-full-function
-- source: u5/scratch/v5/sr-p4x-journal-partial-full-function.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t VALUES(9223372036854775806,'a',1);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(k,v) VALUES('b',2) ON CONFLICT(k) DO UPDATE SET v=abs(excluded.v);
SELECT 'keep',count(*) FROM keep;
SELECT 'row',id,k,v FROM t;
SELECT 'counters',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',seq FROM sqlite_sequence WHERE name='t';
COMMIT;
SELECT 'observe:sr-p4x-journal-partial-full-function',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: g7-partial-where0
-- source: u5/scratch/it5/independent-uncovered-false-partial-outcome.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,u,v);
CREATE UNIQUE INDEX ux ON t(u) WHERE 0;
INSERT INTO t VALUES(9223372036854775806,1,1,0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,u,v) VALUES(2,2,1),(3,3,2) ON CONFLICT(k) DO NOTHING;
SELECT 'keep',count(*) FROM keep;
SELECT 'rows',id,k,u,v FROM t NOT INDEXED ORDER BY id;
SELECT 'sequence',seq FROM sqlite_sequence WHERE name='t';
SELECT 'counters',changes(),total_changes(),last_insert_rowid();
COMMIT;
PRAGMA integrity_check;
SELECT 'observe:g7-partial-where0',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","u","v",typeof("id"),typeof("k"),typeof("u"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: g7-expr-partial-where0
-- source: u5/scratch/it5/edge-agent-unique_expression_partial_false-full.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
CREATE UNIQUE INDEX u ON t(v+1) WHERE 0;
INSERT INTO t(id,k,v) VALUES(9223372036854775806,'seed',0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES('a',1),('b',2) ON CONFLICT(k) DO NOTHING;
SELECT 'row',id,k,v FROM t ORDER BY id;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;
SELECT 'committed-keep',count(*) FROM keep;
SELECT 'observe:g7-expr-partial-where0',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "u" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: g7-text-pk
-- source: u5/scratch/it5/edge-agent-pk_text-mismatch.sql
CREATE TABLE t(p TEXT PRIMARY KEY,v);
INSERT INTO t(rowid,p,v) VALUES(10,0,'seed');
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(rowid,p,v) VALUES(11,1,'a'),('bad',2,'b') ON CONFLICT(rowid) DO NOTHING;
SELECT 'row',rowid,p,v FROM t ORDER BY rowid;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
COMMIT;
SELECT 'committed-keep',count(*) FROM keep;
SELECT 'observe:g7-text-pk',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","p","v",typeof("p"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: g7-int-pk
-- source: u5/scratch/it5/edge-agent-pk_int-mismatch.sql
CREATE TABLE t(p INT PRIMARY KEY,v);
INSERT INTO t(rowid,p,v) VALUES(10,0,'seed');
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(rowid,p,v) VALUES(11,1,'a'),('bad',2,'b') ON CONFLICT(rowid) DO NOTHING;
SELECT 'row',rowid,p,v FROM t ORDER BY rowid;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
COMMIT;
SELECT 'committed-keep',count(*) FROM keep;
SELECT 'observe:g7-int-pk',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","p","v",typeof("p"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: g7-ipk-desc
-- source: u5/scratch/it5/edge-agent-pk_integer_desc-mismatch.sql
CREATE TABLE t(p INTEGER PRIMARY KEY DESC,v);
INSERT INTO t(rowid,p,v) VALUES(10,0,'seed');
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(rowid,p,v) VALUES(11,1,'a'),('bad',2,'b') ON CONFLICT(rowid) DO NOTHING;
SELECT 'row',rowid,p,v FROM t ORDER BY rowid;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
COMMIT;
SELECT 'committed-keep',count(*) FROM keep;
SELECT 'observe:g7-ipk-desc',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","p","v",typeof("p"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: g7-oid-null
-- source: u5/scratch/it5/edge-agent-explicit_null_oid_index-full.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v);
INSERT INTO t(id,k,v) VALUES(9223372036854775806,'seed',0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(oid,k,v) VALUES(NULL,'a',1),(NULL,'b',2) ON CONFLICT(k) DO NOTHING;
SELECT 'row',id,k,v FROM t ORDER BY id;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;
SELECT 'committed-keep',count(*) FROM keep;
SELECT 'observe:g7-oid-null',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: g7-null-unique
-- source: u5/scratch/it5/edge-agent-unique_null_keys-full.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v UNIQUE);
INSERT INTO t(id,k,v) VALUES(9223372036854775806,'seed',0);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(1);
INSERT INTO t(k,v) VALUES('a',NULL),('b',NULL) ON CONFLICT(k) DO NOTHING;
SELECT 'row',id,k,v FROM t ORDER BY id;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;
SELECT 'committed-keep',count(*) FROM keep;
SELECT 'observe:g7-null-unique',changes(),total_changes(),last_insert_rowid();
SELECT rowid,x,typeof(x) FROM keep NOT INDEXED ORDER BY rowid;
SELECT rowid,name,seq,typeof(name),typeof(seq) FROM sqlite_sequence NOT INDEXED ORDER BY rowid;
SELECT rowid,id,k,v,typeof(id),typeof(k),typeof(v) FROM t NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM t INDEXED BY sqlite_autoindex_t_1 ORDER BY rowid;
SELECT rowid,* FROM t INDEXED BY sqlite_autoindex_t_2 ORDER BY rowid;
PRAGMA integrity_check;
