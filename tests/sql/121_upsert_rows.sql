-- U5a §3-1: named source cases; expected results come from pinned O2.

-- case: p01-unemitted-rowid-omitted
-- source: u5/scratch/triage-it3/p01-unemitted-rowid-omitted
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=missing;
SELECT id,v,changes(),total_changes(),last_insert_rowid() FROM t;
SELECT 'observe:p01-unemitted-rowid-omitted',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p02-emitted-rowid-null
-- source: u5/scratch/triage-it3/p02-emitted-rowid-null
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,42) ON CONFLICT(id) DO UPDATE SET v=missing;
SELECT id,v FROM t;
SELECT 'observe:p02-emitted-rowid-null',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p03-unemitted-targetless-noindex
-- source: u5/scratch/triage-it3/p03-unemitted-targetless-noindex
CREATE TABLE t(a);
INSERT INTO t(a) VALUES(1) ON CONFLICT DO UPDATE SET missing=1;
SELECT * FROM t;
SELECT 'observe:p03-unemitted-targetless-noindex',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","a",typeof("a") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p04-emitted-targetless-index
-- source: u5/scratch/triage-it3/p04-emitted-targetless-index
CREATE TABLE t(a UNIQUE);
INSERT INTO t(a) VALUES(1) ON CONFLICT DO UPDATE SET missing=1;
SELECT * FROM t;
SELECT 'observe:p04-emitted-targetless-index',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","a",typeof("a") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p14-affinity-fallback
-- source: u5/scratch/triage-it3/p14-affinity-fallback
CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER,s TEXT);
INSERT INTO t VALUES(1,'007',42) ON CONFLICT(id) DO NOTHING;
SELECT id,typeof(v),quote(v),typeof(s),quote(s) FROM t;
INSERT INTO t VALUES(1,'008',43) ON CONFLICT(id) DO UPDATE SET s=typeof(excluded.v)||'/'||typeof(excluded.s);
SELECT id,typeof(v),quote(v),quote(s) FROM t;
SELECT 'observe:p14-affinity-fallback',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v","s",typeof("id"),typeof("v"),typeof("s") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p15-excluded-declared-rowid
-- source: u5/scratch/triage-it3/p15-excluded-declared-rowid
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,k UNIQUE,seen);
INSERT INTO t VALUES(1,'stored',10,'old');
INSERT INTO t VALUES(2,'candidate',10,'new') ON CONFLICT(k) DO UPDATE SET seen=excluded.rowid||'/'||excluded.oid;
SELECT id,rowid,seen,typeof(seen) FROM t;
SELECT 'observe:p15-excluded-declared-rowid',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","k","seen",typeof("id"),typeof("rowid"),typeof("k"),typeof("seen") FROM "t" NOT INDEXED ORDER BY "oid";
SELECT "oid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p22-update-nonunique-upsert
-- source: u5/scratch/triage-it3/p22-update-nonunique-upsert
CREATE TABLE t(id INTEGER PRIMARY KEY,a,b UNIQUE);
CREATE INDEX ia ON t(abs(a));
INSERT INTO t VALUES(1,0,1),(2,0,2);
INSERT INTO t VALUES(1,0,3) ON CONFLICT(id) DO UPDATE SET a=-9223372036854775808,b=2;
SELECT * FROM t ORDER BY id;
SELECT 'observe:p22-update-nonunique-upsert',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","a","b",typeof("id"),typeof("a"),typeof("b") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ia" ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p28-current-timestamp-upsert
-- source: u5/scratch/triage-it3/p28-current-timestamp-upsert
CREATE TABLE t(id INTEGER PRIMARY KEY,updated_at TEXT);
INSERT INTO t VALUES(1,'old');
INSERT INTO t VALUES(1,'candidate') ON CONFLICT(id) DO UPDATE SET updated_at=CASE WHEN 1 THEN 'new' ELSE CURRENT_TIMESTAMP END;
SELECT updated_at FROM t;
SELECT 'observe:p28-current-timestamp-upsert',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","updated_at",typeof("id"),typeof("updated_at") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p30-alias-hiding-upsert
-- source: u5/scratch/triage-it3/p30-alias-hiding-upsert
CREATE TABLE t(k UNIQUE,v);
INSERT INTO t VALUES(1,1);
INSERT INTO t AS x VALUES(1,2) ON CONFLICT(k) DO UPDATE SET v=t.v+10;
INSERT INTO t AS x VALUES(1,2) ON CONFLICT(k) DO UPDATE SET v=x.v+100;
SELECT k,v FROM t;
SELECT 'observe:p30-alias-hiding-upsert',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","k","v",typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p33-prepare-error-order
-- source: u5/scratch/triage-it3/p33-prepare-error-order
CREATE TABLE t(id INTEGER PRIMARY KEY,v,k UNIQUE);
INSERT INTO t VALUES(1,nosuch1,1) ON CONFLICT(id) DO UPDATE SET v=nosuch2;
INSERT INTO t VALUES(1,nosuch1,1) ON CONFLICT(nosuchtarget) DO NOTHING;
INSERT INTO t VALUES(1,1,1) ON CONFLICT(v) DO UPDATE SET v=nosuch2;
INSERT INTO t VALUES(1,1,1) ON CONFLICT(k) DO UPDATE SET v=nosuch2 WHERE nosuch3;
INSERT INTO t(v) VALUES(1) ON CONFLICT(k) DO UPDATE SET nosuchdest=1;
SELECT count(*) FROM t;
SELECT 'observe:p33-prepare-error-order',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v","k",typeof("id"),typeof("v"),typeof("k") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: p4x-edge-update-errors
-- source: u5/scratch/triage-it3/p4x-edge-update-errors
CREATE TABLE keep(x);
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,n NOT NULL CHECK(n>0));
INSERT INTO t VALUES(10,'a',1),(20,'b',2);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(k,n) VALUES('c',3),('a',4) ON CONFLICT(k) DO UPDATE SET n=NULL;
SELECT 'nn',* FROM t ORDER BY id;
SELECT * FROM keep;
SELECT 'nn',changes(),total_changes(),last_insert_rowid();
SELECT * FROM sqlite_sequence;
INSERT INTO t(k,n) VALUES('c',3),('a',4) ON CONFLICT(k) DO UPDATE SET n=-1;
SELECT 'ck',* FROM t ORDER BY id;
SELECT * FROM keep;
SELECT 'ck',changes(),total_changes(),last_insert_rowid();
SELECT * FROM sqlite_sequence;
INSERT INTO t(k,n) VALUES('c',3),('a',4) ON CONFLICT(k) DO UPDATE SET n=abs(-9223372036854775808);
SELECT 'of',* FROM t ORDER BY id;
SELECT * FROM keep;
SELECT 'of',changes(),total_changes(),last_insert_rowid();
SELECT * FROM sqlite_sequence;
COMMIT;
SELECT 'observe:p4x-edge-update-errors',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","n",typeof("id"),typeof("k"),typeof("n") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: arm-nonunique-only
-- source: u5/scratch/it4/edge-journal/arm-nonunique-only.sql
CREATE TABLE t(v);
CREATE INDEX ix ON t(v);
INSERT INTO t(v) VALUES(1) ON CONFLICT DO UPDATE SET v=missing(1);
SELECT rowid,v FROM t;
SELECT 'observe:arm-nonunique-only',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm-null-rowid
-- source: u5/scratch/it4/edge-journal/arm-null-rowid.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,1) ON CONFLICT(id) DO UPDATE SET v=missing(1);
SELECT id,v FROM t;
SELECT 'observe:arm-null-rowid',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm-omitted-rowid
-- source: u5/scratch/it4/edge-journal/arm-omitted-rowid.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(1) ON CONFLICT(id) DO UPDATE SET v=missing(1);
SELECT id,v FROM t;
SELECT 'observe:arm-omitted-rowid',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm-partial-false
-- source: u5/scratch/it4/edge-journal/arm-partial-false.sql
CREATE TABLE t(v);
CREATE UNIQUE INDEX ix ON t(v) WHERE 0;
INSERT INTO t(v) VALUES(1) ON CONFLICT DO UPDATE SET v=missing(1);
SELECT rowid,v FROM t;
SELECT 'observe:arm-partial-false',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm-unique-unrelated-target
-- source: u5/scratch/it4/edge-journal/arm-unique-unrelated-target.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE);
INSERT INTO t(v) VALUES(1) ON CONFLICT(id) DO UPDATE SET v=missing(1);
SELECT id,v FROM t;
SELECT 'observe:arm-unique-unrelated-target',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm-zero-where
-- source: u5/scratch/it4/edge-journal/arm-zero-where.sql
CREATE TABLE t(v UNIQUE);
INSERT INTO t(v) VALUES(1) ON CONFLICT(v) DO UPDATE SET v=missing(1) WHERE 0;
SELECT rowid,v FROM t;
SELECT 'observe:arm-zero-where',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_and_oid_targetless_aggregate
-- source: u5/scratch/it4/edge/arm_declared_rowid_and_oid_targetless_aggregate.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(oid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_and_oid_targetless_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_and_oid_targetless_fn_arity
-- source: u5/scratch/it4/edge/arm_declared_rowid_and_oid_targetless_fn_arity.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(oid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_and_oid_targetless_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_and_oid_targetless_fn_name
-- source: u5/scratch/it4/edge/arm_declared_rowid_and_oid_targetless_fn_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(oid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_and_oid_targetless_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_and_oid_targetless_lhs_name
-- source: u5/scratch/it4/edge/arm_declared_rowid_and_oid_targetless_lhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(oid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_and_oid_targetless_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_and_oid_targetless_rhs_name
-- source: u5/scratch/it4/edge/arm_declared_rowid_and_oid_targetless_rhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(oid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_and_oid_targetless_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_and_oid_targetless_where_fn
-- source: u5/scratch/it4/edge/arm_declared_rowid_and_oid_targetless_where_fn.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(oid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_and_oid_targetless_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_and_oid_targetless_where_name
-- source: u5/scratch/it4/edge/arm_declared_rowid_and_oid_targetless_where_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(oid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_and_oid_targetless_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_targetless_aggregate
-- source: u5/scratch/it4/edge/arm_declared_rowid_targetless_aggregate.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_targetless_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_targetless_fn_arity
-- source: u5/scratch/it4/edge/arm_declared_rowid_targetless_fn_arity.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_targetless_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_targetless_fn_name
-- source: u5/scratch/it4/edge/arm_declared_rowid_targetless_fn_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_targetless_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_targetless_lhs_name
-- source: u5/scratch/it4/edge/arm_declared_rowid_targetless_lhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_targetless_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_targetless_rhs_name
-- source: u5/scratch/it4/edge/arm_declared_rowid_targetless_rhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_targetless_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_targetless_where_fn
-- source: u5/scratch/it4/edge/arm_declared_rowid_targetless_where_fn.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_targetless_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_declared_rowid_targetless_where_name
-- source: u5/scratch/it4/edge/arm_declared_rowid_targetless_where_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_declared_rowid_targetless_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "oid","id","rowid","v",typeof("id"),typeof("rowid"),typeof("v") FROM "t" NOT INDEXED ORDER BY "oid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_null_aggregate
-- source: u5/scratch/it4/edge/arm_implicit_null_aggregate.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT(rowid) DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_null_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_null_fn_arity
-- source: u5/scratch/it4/edge/arm_implicit_null_fn_arity.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT(rowid) DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_null_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_null_fn_name
-- source: u5/scratch/it4/edge/arm_implicit_null_fn_name.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT(rowid) DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_null_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_null_lhs_name
-- source: u5/scratch/it4/edge/arm_implicit_null_lhs_name.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT(rowid) DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_null_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_null_rhs_name
-- source: u5/scratch/it4/edge/arm_implicit_null_rhs_name.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT(rowid) DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_null_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_null_where_fn
-- source: u5/scratch/it4/edge/arm_implicit_null_where_fn.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT(rowid) DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_null_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_null_where_name
-- source: u5/scratch/it4/edge/arm_implicit_null_where_name.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT(rowid) DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_null_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_omitted_aggregate
-- source: u5/scratch/it4/edge/arm_implicit_omitted_aggregate.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(rowid) DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_omitted_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_omitted_fn_arity
-- source: u5/scratch/it4/edge/arm_implicit_omitted_fn_arity.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(rowid) DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_omitted_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_omitted_fn_name
-- source: u5/scratch/it4/edge/arm_implicit_omitted_fn_name.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(rowid) DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_omitted_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_omitted_lhs_name
-- source: u5/scratch/it4/edge/arm_implicit_omitted_lhs_name.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(rowid) DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_omitted_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_omitted_rhs_name
-- source: u5/scratch/it4/edge/arm_implicit_omitted_rhs_name.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(rowid) DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_omitted_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_omitted_where_fn
-- source: u5/scratch/it4/edge/arm_implicit_omitted_where_fn.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(rowid) DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_omitted_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_implicit_omitted_where_name
-- source: u5/scratch/it4/edge/arm_implicit_omitted_where_name.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(rowid) DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_implicit_omitted_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_null_rowid_aggregate
-- source: u5/scratch/it4/edge/arm_ipk_null_rowid_aggregate.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,42) ON CONFLICT(id) DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_null_rowid_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_null_rowid_fn_arity
-- source: u5/scratch/it4/edge/arm_ipk_null_rowid_fn_arity.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,42) ON CONFLICT(id) DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_null_rowid_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_null_rowid_fn_name
-- source: u5/scratch/it4/edge/arm_ipk_null_rowid_fn_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,42) ON CONFLICT(id) DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_null_rowid_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_null_rowid_lhs_name
-- source: u5/scratch/it4/edge/arm_ipk_null_rowid_lhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,42) ON CONFLICT(id) DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_null_rowid_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_null_rowid_rhs_name
-- source: u5/scratch/it4/edge/arm_ipk_null_rowid_rhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,42) ON CONFLICT(id) DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_null_rowid_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_null_rowid_where_fn
-- source: u5/scratch/it4/edge/arm_ipk_null_rowid_where_fn.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,42) ON CONFLICT(id) DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_null_rowid_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_null_rowid_where_name
-- source: u5/scratch/it4/edge/arm_ipk_null_rowid_where_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(id,v) VALUES(NULL,42) ON CONFLICT(id) DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_null_rowid_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_omitted_rowid_aggregate
-- source: u5/scratch/it4/edge/arm_ipk_omitted_rowid_aggregate.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_omitted_rowid_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_omitted_rowid_fn_arity
-- source: u5/scratch/it4/edge/arm_ipk_omitted_rowid_fn_arity.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_omitted_rowid_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_omitted_rowid_fn_name
-- source: u5/scratch/it4/edge/arm_ipk_omitted_rowid_fn_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_omitted_rowid_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_omitted_rowid_lhs_name
-- source: u5/scratch/it4/edge/arm_ipk_omitted_rowid_lhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_omitted_rowid_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_omitted_rowid_rhs_name
-- source: u5/scratch/it4/edge/arm_ipk_omitted_rowid_rhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_omitted_rowid_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_omitted_rowid_where_fn
-- source: u5/scratch/it4/edge/arm_ipk_omitted_rowid_where_fn.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_omitted_rowid_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_ipk_omitted_rowid_where_name
-- source: u5/scratch/it4/edge/arm_ipk_omitted_rowid_where_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_ipk_omitted_rowid_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_rowid_with_unique_aggregate
-- source: u5/scratch/it4/edge/arm_rowid_with_unique_aggregate.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_rowid_with_unique_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_rowid_with_unique_fn_arity
-- source: u5/scratch/it4/edge/arm_rowid_with_unique_fn_arity.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_rowid_with_unique_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_rowid_with_unique_fn_name
-- source: u5/scratch/it4/edge/arm_rowid_with_unique_fn_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_rowid_with_unique_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_rowid_with_unique_lhs_name
-- source: u5/scratch/it4/edge/arm_rowid_with_unique_lhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_rowid_with_unique_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_rowid_with_unique_rhs_name
-- source: u5/scratch/it4/edge/arm_rowid_with_unique_rhs_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_rowid_with_unique_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_rowid_with_unique_where_fn
-- source: u5/scratch/it4/edge/arm_rowid_with_unique_where_fn.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_rowid_with_unique_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_rowid_with_unique_where_name
-- source: u5/scratch/it4/edge/arm_rowid_with_unique_where_name.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT(id) DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_rowid_with_unique_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","v",typeof("id"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targeted_partial_false_aggregate
-- source: u5/scratch/it4/edge/arm_targeted_partial_false_aggregate.sql
CREATE TABLE t(v); CREATE UNIQUE INDEX ux ON t(v) WHERE 0;
INSERT INTO t(v) VALUES(42) ON CONFLICT(v) WHERE 0 DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targeted_partial_false_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targeted_partial_false_fn_arity
-- source: u5/scratch/it4/edge/arm_targeted_partial_false_fn_arity.sql
CREATE TABLE t(v); CREATE UNIQUE INDEX ux ON t(v) WHERE 0;
INSERT INTO t(v) VALUES(42) ON CONFLICT(v) WHERE 0 DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_targeted_partial_false_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targeted_partial_false_fn_name
-- source: u5/scratch/it4/edge/arm_targeted_partial_false_fn_name.sql
CREATE TABLE t(v); CREATE UNIQUE INDEX ux ON t(v) WHERE 0;
INSERT INTO t(v) VALUES(42) ON CONFLICT(v) WHERE 0 DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targeted_partial_false_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targeted_partial_false_lhs_name
-- source: u5/scratch/it4/edge/arm_targeted_partial_false_lhs_name.sql
CREATE TABLE t(v); CREATE UNIQUE INDEX ux ON t(v) WHERE 0;
INSERT INTO t(v) VALUES(42) ON CONFLICT(v) WHERE 0 DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_targeted_partial_false_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targeted_partial_false_rhs_name
-- source: u5/scratch/it4/edge/arm_targeted_partial_false_rhs_name.sql
CREATE TABLE t(v); CREATE UNIQUE INDEX ux ON t(v) WHERE 0;
INSERT INTO t(v) VALUES(42) ON CONFLICT(v) WHERE 0 DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targeted_partial_false_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targeted_partial_false_where_fn
-- source: u5/scratch/it4/edge/arm_targeted_partial_false_where_fn.sql
CREATE TABLE t(v); CREATE UNIQUE INDEX ux ON t(v) WHERE 0;
INSERT INTO t(v) VALUES(42) ON CONFLICT(v) WHERE 0 DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targeted_partial_false_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targeted_partial_false_where_name
-- source: u5/scratch/it4/edge/arm_targeted_partial_false_where_name.sql
CREATE TABLE t(v); CREATE UNIQUE INDEX ux ON t(v) WHERE 0;
INSERT INTO t(v) VALUES(42) ON CONFLICT(v) WHERE 0 DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targeted_partial_false_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" WHERE 0 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_nonunique_aggregate
-- source: u5/scratch/it4/edge/arm_targetless_nonunique_aggregate.sql
CREATE TABLE t(v); CREATE INDEX ix ON t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_nonunique_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_nonunique_fn_arity
-- source: u5/scratch/it4/edge/arm_targetless_nonunique_fn_arity.sql
CREATE TABLE t(v); CREATE INDEX ix ON t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_nonunique_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_nonunique_fn_name
-- source: u5/scratch/it4/edge/arm_targetless_nonunique_fn_name.sql
CREATE TABLE t(v); CREATE INDEX ix ON t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_nonunique_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_nonunique_lhs_name
-- source: u5/scratch/it4/edge/arm_targetless_nonunique_lhs_name.sql
CREATE TABLE t(v); CREATE INDEX ix ON t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_nonunique_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_nonunique_rhs_name
-- source: u5/scratch/it4/edge/arm_targetless_nonunique_rhs_name.sql
CREATE TABLE t(v); CREATE INDEX ix ON t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_nonunique_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_nonunique_where_fn
-- source: u5/scratch/it4/edge/arm_targetless_nonunique_where_fn.sql
CREATE TABLE t(v); CREATE INDEX ix ON t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_nonunique_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_nonunique_where_name
-- source: u5/scratch/it4/edge/arm_targetless_nonunique_where_name.sql
CREATE TABLE t(v); CREATE INDEX ix ON t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_nonunique_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ix" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_null_aggregate
-- source: u5/scratch/it4/edge/arm_targetless_null_aggregate.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_null_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_null_fn_arity
-- source: u5/scratch/it4/edge/arm_targetless_null_fn_arity.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_null_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_null_fn_name
-- source: u5/scratch/it4/edge/arm_targetless_null_fn_name.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_null_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_null_lhs_name
-- source: u5/scratch/it4/edge/arm_targetless_null_lhs_name.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_null_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_null_rhs_name
-- source: u5/scratch/it4/edge/arm_targetless_null_rhs_name.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_null_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_null_where_fn
-- source: u5/scratch/it4/edge/arm_targetless_null_where_fn.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_null_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_null_where_name
-- source: u5/scratch/it4/edge/arm_targetless_null_where_name.sql
CREATE TABLE t(v);
INSERT INTO t(rowid,v) VALUES(NULL,42) ON CONFLICT DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_null_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_omitted_aggregate
-- source: u5/scratch/it4/edge/arm_targetless_omitted_aggregate.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_omitted_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_omitted_fn_arity
-- source: u5/scratch/it4/edge/arm_targetless_omitted_fn_arity.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_omitted_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_omitted_fn_name
-- source: u5/scratch/it4/edge/arm_targetless_omitted_fn_name.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_omitted_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_omitted_lhs_name
-- source: u5/scratch/it4/edge/arm_targetless_omitted_lhs_name.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_omitted_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_omitted_rhs_name
-- source: u5/scratch/it4/edge/arm_targetless_omitted_rhs_name.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_omitted_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_omitted_where_fn
-- source: u5/scratch/it4/edge/arm_targetless_omitted_where_fn.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_omitted_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_omitted_where_name
-- source: u5/scratch/it4/edge/arm_targetless_omitted_where_name.sql
CREATE TABLE t(v);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_omitted_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_unique_aggregate
-- source: u5/scratch/it4/edge/arm_targetless_unique_aggregate.sql
CREATE TABLE t(v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=sum(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_unique_aggregate',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_unique_fn_arity
-- source: u5/scratch/it4/edge/arm_targetless_unique_fn_arity.sql
CREATE TABLE t(v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=abs();
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_unique_fn_arity',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_unique_fn_name
-- source: u5/scratch/it4/edge/arm_targetless_unique_fn_name.sql
CREATE TABLE t(v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_unique_fn_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_unique_lhs_name
-- source: u5/scratch/it4/edge/arm_targetless_unique_lhs_name.sql
CREATE TABLE t(v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET missing=1;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_unique_lhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_unique_rhs_name
-- source: u5/scratch/it4/edge/arm_targetless_unique_rhs_name.sql
CREATE TABLE t(v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_unique_rhs_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_unique_where_fn
-- source: u5/scratch/it4/edge/arm_targetless_unique_where_fn.sql
CREATE TABLE t(v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=1 WHERE nonexistent(1);
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_unique_where_fn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: arm_targetless_unique_where_name
-- source: u5/scratch/it4/edge/arm_targetless_unique_where_name.sql
CREATE TABLE t(v UNIQUE);
INSERT INTO t(v) VALUES(42) ON CONFLICT DO UPDATE SET v=1 WHERE missing;
SELECT count(*) FROM t;
SELECT 'observe:arm_targetless_unique_where_name',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","v",typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: all_rowid_shadows
-- source: u5/scratch/it4/edge/all_rowid_shadows.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,rowid TEXT,oid TEXT,_rowid_ TEXT,k UNIQUE,seen);
INSERT INTO t VALUES(1,'old-r','old-o','old-u',1,NULL);
INSERT INTO t AS x VALUES(2,'new-r','new-o','new-u',1,NULL) ON CONFLICT(k) DO UPDATE SET seen=excluded.id||'/'||excluded.rowid||'/'||excluded.oid||'/'||excluded._rowid_||'/'||x.id||'/'||x.rowid;
SELECT * FROM t;
SELECT changes(),total_changes(),last_insert_rowid();
SELECT 'observe:all_rowid_shadows',changes(),total_changes(),last_insert_rowid();
SELECT "id","id","rowid","oid","_rowid_","k","seen",typeof("id"),typeof("rowid"),typeof("oid"),typeof("_rowid_"),typeof("k"),typeof("seen") FROM "t" NOT INDEXED ORDER BY "id";
SELECT "id",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "id";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: update_index_order_variants
-- source: u5/scratch/it4/edge/update_index_order_variants.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,u,v,w);
CREATE UNIQUE INDEX ux ON t(u);
CREATE INDEX nx ON t(abs(v));
INSERT INTO t VALUES(1,1,1,0),(2,2,2,0);
INSERT INTO t VALUES(1,3,3,0) ON CONFLICT(id) DO UPDATE SET u=2,v=-9223372036854775808;
SELECT * FROM t ORDER BY id;
DROP INDEX nx;
DROP INDEX ux;
CREATE INDEX nx ON t(abs(v));
CREATE UNIQUE INDEX ux ON t(u);
INSERT INTO t VALUES(1,3,3,0) ON CONFLICT(id) DO UPDATE SET u=2,v=-9223372036854775808;
SELECT * FROM t ORDER BY id;
DROP INDEX nx;
CREATE INDEX nx ON t(abs(v)) WHERE w>0;
INSERT INTO t VALUES(1,3,3,0) ON CONFLICT(id) DO UPDATE SET u=2,v=-9223372036854775808;
SELECT * FROM t ORDER BY id;
INSERT INTO t VALUES(1,3,3,0) ON CONFLICT(id) DO UPDATE SET v=-9223372036854775808;
SELECT * FROM t ORDER BY id;
INSERT INTO t VALUES(1,3,3,0) ON CONFLICT(id) DO UPDATE SET w=1;
SELECT * FROM t ORDER BY id;
PRAGMA integrity_check;
SELECT 'observe:update_index_order_variants',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","u","v","w",typeof("id"),typeof("u"),typeof("v"),typeof("w") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "nx" WHERE w>0 ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: literal-partial-target
-- source: u5/scratch/it4/logic-bound-partial-target.sql
CREATE TABLE t(id INTEGER PRIMARY KEY,k TEXT,flag,seen);
CREATE UNIQUE INDEX allk ON t(k COLLATE BINARY);
CREATE UNIQUE INDEX partk ON t(k COLLATE NOCASE) WHERE flag=1;
INSERT INTO t VALUES(1,'a',0,'old1'),(2,'A',1,'old2');
INSERT INTO t VALUES(3,'a',1,'hit') ON CONFLICT(k) WHERE flag=1 DO UPDATE SET seen=excluded.seen;
SELECT * FROM t ORDER BY id;
SELECT 'observe:literal-partial-target',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","id","k","flag","seen",typeof("id"),typeof("k"),typeof("flag"),typeof("seen") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "allk" ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "partk" WHERE flag=1 ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: b4
-- source: u5/scratch/v5/b4.sql
CREATE TABLE t(k UNIQUE,v NOT NULL);
INSERT INTO t VALUES(1,10);
INSERT INTO t VALUES(1,20),(2,(SELECT max(v) FROM t)) ON CONFLICT(k) DO UPDATE SET v=excluded.v;
SELECT * FROM t ORDER BY k;
SELECT 'observe:b4',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","k","v",typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: cs-nn
-- source: u5/scratch/v5/cs-nn.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL,seen);
INSERT INTO t VALUES(10,'a',10,NULL);
INSERT INTO t(k,v) VALUES('b',20),('a',30),('b',40),('c',50) ON CONFLICT(k) DO UPDATE SET v=excluded.v,seen=changes()||'/'||total_changes()||'/'||last_insert_rowid()||'/'||excluded.id;
SELECT * FROM t ORDER BY id;
SELECT * FROM sqlite_sequence;
SELECT changes(),total_changes(),last_insert_rowid();
INSERT INTO t(k,v) VALUES('a',60),('b',70) ON CONFLICT(k) DO UPDATE SET v=excluded.v WHERE 0;
SELECT * FROM sqlite_sequence;
SELECT changes(),total_changes(),last_insert_rowid();
SELECT 'observe:cs-nn',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v","seen",typeof("id"),typeof("k"),typeof("v"),typeof("seen") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "t";
-- case: g8-target-terms-0
-- source: u5/scratch/it5/edge-g8-terms-0.sql
CREATE TABLE t(k,v);
CREATE UNIQUE INDEX ux ON t(k,k);
CREATE TABLE q(x);
INSERT INTO t VALUES(1,10);
INSERT INTO t VALUES(1,20) ON CONFLICT(k,?) DO UPDATE SET v=excluded.v;
SELECT * FROM t;
SELECT 'observe:g8-target-terms-0',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "q" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","k","v",typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "q";
DROP TABLE IF EXISTS "t";
-- case: g8-target-terms-2
-- source: u5/scratch/it5/edge-g8-terms-2.sql
CREATE TABLE t(k,v);
CREATE UNIQUE INDEX ux ON t(k,k);
CREATE TABLE q(x);
INSERT INTO t VALUES(1,10);
INSERT INTO t VALUES(1,20) ON CONFLICT(k,(SELECT abs(-9223372036854775808))) DO UPDATE SET v=excluded.v;
SELECT * FROM t;
SELECT 'observe:g8-target-terms-2',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "q" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","k","v",typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "ux" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "q";
DROP TABLE IF EXISTS "t";
-- case: edge-later-values-overflow
-- source: u5/scratch/it5/edge-later-values-overflow.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL);
INSERT INTO t VALUES(10,1,10);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(k,v) VALUES(2,11),(3,abs(-9223372036854775808)) ON CONFLICT(k) DO NOTHING;
SELECT 'row',id,k,v FROM t ORDER BY id;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;
SELECT 'after',changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;
SELECT 'observe:edge-later-values-overflow',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: edge-values-materialized-error
-- source: u5/scratch/it5/edge-values-materialized-error.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL);
INSERT INTO t VALUES(10,1,10);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(k,v) VALUES(2,11),(3,(SELECT abs(-9223372036854775808) FROM t)) ON CONFLICT(k) DO NOTHING;
SELECT 'row',id,k,v FROM t ORDER BY id;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;
SELECT 'after',changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;
SELECT 'observe:edge-values-materialized-error',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: edge-later-values-overflow-plain
-- source: u5/scratch/it5/edge-later-values-overflow-plain.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL);
INSERT INTO t VALUES(10,1,10);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(k,v) VALUES(2,11),(3,abs(-9223372036854775808));
SELECT 'row',id,k,v FROM t ORDER BY id;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;
SELECT 'after',changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;
SELECT 'observe:edge-later-values-overflow-plain',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

DROP TABLE IF EXISTS "keep";
DROP TABLE IF EXISTS "t";
-- case: edge-values-materialized-error-plain
-- source: u5/scratch/it5/edge-values-materialized-error-plain.sql
CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,k UNIQUE,v NOT NULL);
INSERT INTO t VALUES(10,1,10);
CREATE TABLE keep(x);
BEGIN;
INSERT INTO keep VALUES(42);
INSERT INTO t(k,v) VALUES(2,11),(3,(SELECT abs(-9223372036854775808) FROM t));
SELECT 'row',id,k,v FROM t ORDER BY id;
SELECT 'keep',count(*) FROM keep;
SELECT 'counter',changes(),total_changes(),last_insert_rowid();
SELECT 'seq',name,seq FROM sqlite_sequence;
COMMIT;
SELECT 'after',changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;
SELECT 'observe:edge-values-materialized-error-plain',changes(),total_changes(),last_insert_rowid();
SELECT "rowid","x",typeof("x") FROM "keep" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","name","seq",typeof("name"),typeof("seq") FROM "sqlite_sequence" NOT INDEXED ORDER BY "rowid";
SELECT "rowid","id","k","v",typeof("id"),typeof("k"),typeof("v") FROM "t" NOT INDEXED ORDER BY "rowid";
SELECT "rowid",* FROM "t" INDEXED BY "sqlite_autoindex_t_1" ORDER BY "rowid";
PRAGMA integrity_check;

-- case: update-where-before-set-snapshot-and-table-order
CREATE TABLE update_order(id INTEGER PRIMARY KEY,a,b,v NOT NULL);
INSERT INTO update_order VALUES(1,10,20,0);
INSERT INTO update_order VALUES(1,1,2,0) ON CONFLICT(id) DO UPDATE SET a=abs(-9223372036854775808) WHERE 0;
INSERT INTO update_order VALUES(1,1,2,0) ON CONFLICT(id) DO UPDATE SET a=abs(-9223372036854775808) WHERE NULL;
INSERT INTO update_order VALUES(1,1,2,0) ON CONFLICT(id) DO UPDATE SET b=a,a=b;
SELECT 'snapshot',rowid,*,typeof(a),typeof(b) FROM update_order NOT INDEXED;
INSERT INTO update_order VALUES(1,1,2,0) ON CONFLICT(id) DO UPDATE SET b=abs(-9223372036854775808),a='a' LIKE 'a' ESCAPE 'xx';
SELECT 'table-order',rowid,*,typeof(a),typeof(b) FROM update_order NOT INDEXED;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: update-column-mask
CREATE TABLE update_mask(id INTEGER PRIMARY KEY,k UNIQUE,v NOT NULL,untouched CHECK(untouched<>9 OR changes()=0));
CREATE TABLE counter_source(x);
DELETE FROM counter_source;
INSERT INTO update_mask VALUES(1,1,1,9);
INSERT INTO counter_source VALUES(1);
INSERT INTO update_mask VALUES(1,2,2,8) ON CONFLICT(id) DO UPDATE SET v=excluded.v;
SELECT 'update-column-mask',rowid,*,typeof(v) FROM update_mask NOT INDEXED ORDER BY rowid;
SELECT rowid,k FROM update_mask INDEXED BY sqlite_autoindex_update_mask_1 ORDER BY k;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: excluded-affinity-check-timing-and-real
CREATE TABLE ex_before(id INTEGER PRIMARY KEY,v INTEGER,r REAL,seen);
INSERT INTO ex_before VALUES(1,1,1.0,NULL);
INSERT INTO ex_before VALUES(1,'007',2,NULL) ON CONFLICT(id) DO UPDATE SET seen=typeof(excluded.v)||'/'||typeof(excluded.r)||'/'||(excluded.v=7);
SELECT 'excluded-before',rowid,*,typeof(v),typeof(r),typeof(seen) FROM ex_before NOT INDEXED;
CREATE TABLE ex_after(id INTEGER PRIMARY KEY,v INTEGER,r REAL,seen,CHECK(v>0));
INSERT INTO ex_after VALUES(1,1,1.0,NULL);
INSERT INTO ex_after VALUES(1,'007',2,NULL) ON CONFLICT(id) DO UPDATE SET seen=typeof(excluded.v)||'/'||typeof(excluded.r)||'/'||(excluded.v='7');
SELECT 'excluded-after',rowid,*,typeof(v),typeof(r),typeof(seen) FROM ex_after NOT INDEXED;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: candidate-constraint-order-and-uncovered-abort
CREATE TABLE row_order(id INTEGER PRIMARY KEY,k UNIQUE,v NOT NULL);
INSERT INTO row_order VALUES(1,1,10),(2,2,20);
INSERT INTO row_order VALUES(1,2,30) ON CONFLICT(k) DO UPDATE SET v=excluded.v;
SELECT 'index-before-rowid',rowid,* FROM row_order NOT INDEXED ORDER BY rowid;
INSERT INTO row_order VALUES(1,2,40) ON CONFLICT(id) DO UPDATE SET v=excluded.v;
SELECT 'rowid-before-index',rowid,* FROM row_order NOT INDEXED ORDER BY rowid;
INSERT INTO row_order VALUES(3,3,30),(1,4,40) ON CONFLICT(k) DO NOTHING;
SELECT 'uncovered-abort',rowid,*,typeof(k),typeof(v) FROM row_order NOT INDEXED ORDER BY rowid;
SELECT rowid,k FROM row_order INDEXED BY sqlite_autoindex_row_order_1 ORDER BY k;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: partial-membership-null-composite-same-row-repeated
CREATE TABLE partial_row(k,v,flag NOT NULL);
CREATE UNIQUE INDEX partial_row_k ON partial_row(k) WHERE flag=1;
CREATE UNIQUE INDEX partial_row_kv ON partial_row(k,v);
INSERT INTO partial_row VALUES(1,10,1),(NULL,1,1),(NULL,1,1);
INSERT INTO partial_row VALUES(1,20,1) ON CONFLICT(k) WHERE flag=1 DO UPDATE SET flag=0;
INSERT INTO partial_row VALUES(1,30,1),(1,40,1) ON CONFLICT(k) WHERE flag=1 DO UPDATE SET v=excluded.v;
SELECT 'partial-membership',rowid,*,typeof(k),typeof(v),typeof(flag) FROM partial_row NOT INDEXED ORDER BY rowid;
SELECT rowid,k FROM partial_row INDEXED BY partial_row_k WHERE flag=1 ORDER BY k;
SELECT rowid,k,v FROM partial_row INDEXED BY partial_row_kv ORDER BY k,v,rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: update-mask-notnull-strength-reduction
CREATE TABLE mask_strength(id INTEGER PRIMARY KEY,a NOT NULL,b, CHECK(a IS NULL OR b<>9 OR changes()=0));
DELETE FROM counter_source;
DELETE FROM counter_source;
INSERT INTO mask_strength VALUES(1,1,9);
SELECT * FROM mask_strength;
INSERT INTO mask_strength VALUES(1,2,8) ON CONFLICT(id) DO UPDATE SET a=2;
SELECT rowid,*,typeof(a),typeof(b) FROM mask_strength NOT INDEXED;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: candidate-notnull-check-before-uniqueness
CREATE TABLE candidate_priority(id INTEGER PRIMARY KEY,k UNIQUE,v NOT NULL CHECK(v>0),n);
INSERT INTO candidate_priority VALUES(1,1,10,1);
INSERT INTO candidate_priority VALUES(1,1,NULL,1) ON CONFLICT DO NOTHING;
INSERT INTO candidate_priority VALUES(1,1,-1,1) ON CONFLICT DO NOTHING;
SELECT rowid,*,typeof(v),typeof(n) FROM candidate_priority NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM candidate_priority INDEXED BY sqlite_autoindex_candidate_priority_1 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: candidate-nonunique-before-after-covered-conflict
CREATE INDEX candidate_abs ON candidate_priority(abs(n));
INSERT INTO candidate_priority VALUES(2,1,10,-9223372036854775808) ON CONFLICT DO NOTHING;
INSERT INTO candidate_priority VALUES(2,1,10,-9223372036854775808) ON CONFLICT(k) DO NOTHING;
CREATE UNIQUE INDEX candidate_newest ON candidate_priority(k);
INSERT INTO candidate_priority VALUES(2,1,10,-9223372036854775808) ON CONFLICT DO NOTHING;
SELECT rowid,*,typeof(v),typeof(n) FROM candidate_priority NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM candidate_priority INDEXED BY sqlite_autoindex_candidate_priority_1 ORDER BY rowid;
SELECT rowid,* FROM candidate_priority INDEXED BY candidate_abs ORDER BY rowid;
SELECT rowid,* FROM candidate_priority INDEXED BY candidate_newest ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: excluded-comparison-has-no-column-collation
CREATE TABLE excluded_comparison(id INTEGER PRIMARY KEY,k TEXT COLLATE NOCASE,v);
INSERT INTO excluded_comparison VALUES(1,'a',NULL);
INSERT INTO excluded_comparison VALUES(1,'a',NULL) ON CONFLICT(id) DO UPDATE SET v=(excluded.k='A')||'/'||(k='A');
SELECT rowid,*,typeof(k),typeof(v) FROM excluded_comparison NOT INDEXED;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: candidate-defaults-index-affinity-and-noop-counters
CREATE TABLE default_candidate(id INTEGER PRIMARY KEY AUTOINCREMENT,k TEXT DEFAULT 'a',v INTEGER DEFAULT '007',seen NOT NULL DEFAULT 'old');
CREATE UNIQUE INDEX default_candidate_k ON default_candidate(k) WHERE typeof(v)='integer';
CREATE INDEX default_candidate_bad ON default_candidate(abs(-9223372036854775808)) WHERE typeof(v)='text';
INSERT INTO default_candidate(k) VALUES('a');
INSERT INTO default_candidate(k) VALUES('a') ON CONFLICT DO UPDATE SET seen=typeof(excluded.v)||'/'||excluded.v;
SELECT changes(),total_changes(),last_insert_rowid();
SELECT rowid,*,typeof(k),typeof(v),typeof(seen) FROM default_candidate NOT INDEXED ORDER BY rowid;
INSERT INTO default_candidate(k,v) VALUES('a','007') ON CONFLICT(k) WHERE typeof(v)='integer' DO UPDATE SET v=v;
SELECT changes(),total_changes(),last_insert_rowid();
INSERT INTO default_candidate(k) VALUES('a') ON CONFLICT DO NOTHING;
SELECT changes(),total_changes(),last_insert_rowid();
SELECT rowid,*,typeof(k),typeof(v),typeof(seen) FROM default_candidate NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM default_candidate INDEXED BY default_candidate_k WHERE typeof(v)='integer' ORDER BY rowid;
SELECT rowid,* FROM default_candidate INDEXED BY default_candidate_bad WHERE typeof(v)='text' ORDER BY rowid;
SELECT name,seq FROM sqlite_sequence ORDER BY name;
PRAGMA integrity_check;
