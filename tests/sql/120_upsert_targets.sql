-- case: target-order-collation
CREATE TABLE target_order(id INTEGER PRIMARY KEY, a, b, v NOT NULL);
CREATE UNIQUE INDEX target_order_ab ON target_order(a,b);
INSERT INTO target_order VALUES(1,'a',2,10);
INSERT INTO target_order(a,b,v) VALUES('a',2,20) ON CONFLICT(b DESC,a ASC) DO NOTHING;
SELECT 'target-order-collation',rowid,*,typeof(a),typeof(b),typeof(v) FROM target_order NOT INDEXED ORDER BY rowid;
SELECT rowid,a,b FROM target_order INDEXED BY target_order_ab ORDER BY a,b;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-collate-omitted-same-different
CREATE TABLE target_collation(k TEXT COLLATE NOCASE, v NOT NULL);
CREATE UNIQUE INDEX target_collation_nc ON target_collation(k COLLATE NOCASE);
INSERT INTO target_collation VALUES('a',1);
INSERT INTO target_collation VALUES('A',2) ON CONFLICT(k) DO NOTHING;
INSERT INTO target_collation VALUES('A',3) ON CONFLICT(k COLLATE nocase) DO NOTHING;
INSERT INTO target_collation VALUES('A',4) ON CONFLICT(k COLLATE binary) DO NOTHING;
SELECT 'target-collate-omitted-same-different',rowid,*,typeof(k),typeof(v) FROM target_collation NOT INDEXED ORDER BY rowid;
SELECT rowid,k FROM target_collation INDEXED BY target_collation_nc ORDER BY k;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-expression-structure-and-integer-tokens
CREATE TABLE target_expr(a, b, v NOT NULL);
CREATE UNIQUE INDEX target_expr_sum ON target_expr(a+b);
CREATE UNIQUE INDEX target_expr_int ON target_expr(a+01) WHERE b=01;
INSERT INTO target_expr VALUES(2,1,10);
INSERT INTO target_expr VALUES(2,1,20) ON CONFLICT(a+b) DO NOTHING;
INSERT INTO target_expr VALUES(2,1,20) ON CONFLICT(b+a) DO NOTHING;
INSERT INTO target_expr VALUES(2,1,20) ON CONFLICT(a+1) WHERE b=1 DO NOTHING;
INSERT INTO target_expr VALUES(2,1,20) ON CONFLICT(a+1) WHERE 1=b DO NOTHING;
SELECT 'target-expression-structure',rowid,*,typeof(a),typeof(b),typeof(v) FROM target_expr NOT INDEXED ORDER BY rowid;
SELECT rowid,a+b FROM target_expr INDEXED BY target_expr_sum ORDER BY a+b;
SELECT rowid,a+1 FROM target_expr INDEXED BY target_expr_int WHERE b=1 ORDER BY a+1;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-full-index-ignores-where-and-rowid-alias
CREATE TABLE target_rowid(id INTEGER PRIMARY KEY, k UNIQUE, v);
INSERT INTO target_rowid VALUES(1,10,20);
INSERT INTO target_rowid VALUES(2,10,30) ON CONFLICT(k) WHERE v=999 DO NOTHING;
INSERT INTO target_rowid VALUES(1,11,30) ON CONFLICT(oid) WHERE v=999 DO NOTHING;
INSERT INTO target_rowid VALUES(1,11,30) ON CONFLICT(id COLLATE binary) DO NOTHING;
INSERT INTO target_rowid VALUES(1,11,30) ON CONFLICT((id)) DO NOTHING;
SELECT 'target-rowid-alias',rowid,*,typeof(k),typeof(v) FROM target_rowid NOT INDEXED ORDER BY rowid;
SELECT rowid,k FROM target_rowid INDEXED BY sqlite_autoindex_target_rowid_1 ORDER BY k;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-nonbijective-unused-terms
CREATE TABLE target_repeat(k, v);
CREATE UNIQUE INDEX target_repeat_kk ON target_repeat(k,k);
INSERT INTO target_repeat VALUES(1,10);
INSERT INTO target_repeat VALUES(1,20) ON CONFLICT(k,v) DO NOTHING;
INSERT INTO target_repeat VALUES(1,20) ON CONFLICT(k,?) DO NOTHING;
INSERT INTO target_repeat VALUES(1,20) ON CONFLICT(k,(SELECT abs(-9223372036854775808))) DO NOTHING;
SELECT 'target-nonbijective-unused-terms',rowid,*,typeof(k),typeof(v) FROM target_repeat NOT INDEXED ORDER BY rowid;
SELECT rowid,k,k FROM target_repeat INDEXED BY target_repeat_kk ORDER BY k,k;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-desc-ipk-and-declared-rowid
CREATE TABLE target_desc(id INTEGER PRIMARY KEY DESC, rowid TEXT UNIQUE, v);
INSERT INTO target_desc VALUES(1,'a',10);
INSERT INTO target_desc VALUES(1,'b',20) ON CONFLICT(id) DO NOTHING;
INSERT INTO target_desc VALUES(2,'a',20) ON CONFLICT(rowid) DO NOTHING;
SELECT 'target-desc-ipk-is-index',oid,*,typeof(id),typeof(rowid),typeof(v) FROM target_desc NOT INDEXED ORDER BY oid;
SELECT oid,id FROM target_desc INDEXED BY sqlite_autoindex_target_desc_1 ORDER BY id;
SELECT oid,rowid FROM target_desc INDEXED BY sqlite_autoindex_target_desc_2 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-diagnostics
INSERT INTO target_rowid VALUES(1,2,3) ON CONFLICT(v) DO NOTHING ON CONFLICT(k) DO NOTHING;
INSERT INTO target_rowid VALUES(1,2,3) ON CONFLICT(k) DO NOTHING ON CONFLICT(v) DO NOTHING;
INSERT INTO target_rowid VALUES(1,2,3) ON CONFLICT(k) DO NOTHING ON CONFLICT(id) DO NOTHING ON CONFLICT(v) DO NOTHING;
INSERT INTO target_rowid SELECT 1,2,3 WHERE 0 ON CONFLICT(v) DO NOTHING;
INSERT INTO target_rowid VALUES(1,2,3) ON CONFLICT(k NULLS FIRST) DO NOTHING;
INSERT INTO target_rowid VALUES(1,2,3) ON CONFLICT(k NULLS LAST) DO NOTHING;
-- grammar-default-values, grammar-targetless-successor, grammar-select-ambiguity
INSERT INTO target_rowid DEFAULT VALUES ON CONFLICT DO NOTHING;
INSERT INTO target_rowid VALUES(1,2,3) ON CONFLICT DO NOTHING ON CONFLICT(k) DO NOTHING;
INSERT INTO target_rowid SELECT 1,2,3 FROM (SELECT 0) ON CONFLICT(k) DO NOTHING;
-- view-diagnostic-without-instead / view-diagnostic-with-instead
CREATE VIEW target_view AS SELECT * FROM target_rowid;
INSERT INTO target_view VALUES(1,2,3) ON CONFLICT DO NOTHING;
CREATE TRIGGER target_view_insert INSTEAD OF INSERT ON target_view BEGIN SELECT 1; END;
INSERT INTO target_view VALUES(1,2,3) ON CONFLICT DO NOTHING;
SELECT 'target-diagnostics',rowid,*,typeof(k),typeof(v) FROM target_rowid NOT INDEXED ORDER BY rowid;
SELECT rowid,k FROM target_rowid INDEXED BY sqlite_autoindex_target_rowid_1 ORDER BY k;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-isnull
CREATE TABLE identity_0(a ,v);
CREATE UNIQUE INDEX identity_ix_0 ON identity_0(a ISNULL);
INSERT INTO identity_0 VALUES(1,1);
INSERT INTO identity_0 VALUES(1,2) ON CONFLICT(a IS NULL) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_0 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_0 INDEXED BY identity_ix_0 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-notnull
CREATE TABLE identity_1(a ,v);
CREATE UNIQUE INDEX identity_ix_1 ON identity_1(a NOTNULL);
INSERT INTO identity_1 VALUES(1,1);
INSERT INTO identity_1 VALUES(1,2) ON CONFLICT(a IS NOT NULL) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_1 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_1 INDEXED BY identity_ix_1 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-in-single
CREATE TABLE identity_2(a ,v);
CREATE UNIQUE INDEX identity_ix_2 ON identity_2(a IN (1));
INSERT INTO identity_2 VALUES(1,1);
INSERT INTO identity_2 VALUES(1,2) ON CONFLICT(a=+1) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_2 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_2 INDEXED BY identity_ix_2 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-not-in-single
CREATE TABLE identity_3(a ,v);
CREATE UNIQUE INDEX identity_ix_3 ON identity_3(a NOT IN (1));
INSERT INTO identity_3 VALUES(1,1);
INSERT INTO identity_3 VALUES(1,2) ON CONFLICT(NOT(a=+1)) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_3 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_3 INDEXED BY identity_ix_3 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-pattern
CREATE TABLE identity_4(a ,v);
CREATE UNIQUE INDEX identity_ix_4 ON identity_4(a LIKE 'x');
INSERT INTO identity_4 VALUES(1,1);
INSERT INTO identity_4 VALUES(1,2) ON CONFLICT(like('x',a)) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_4 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_4 INDEXED BY identity_ix_4 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-not-between
CREATE TABLE identity_5(a ,v);
CREATE UNIQUE INDEX identity_ix_5 ON identity_5(a NOT BETWEEN 1 AND 3);
INSERT INTO identity_5 VALUES(1,1);
INSERT INTO identity_5 VALUES(1,2) ON CONFLICT(NOT(a BETWEEN 1 AND 3)) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_5 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_5 INDEXED BY identity_ix_5 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-boolean-token
CREATE TABLE identity_6(a ,v);
CREATE UNIQUE INDEX identity_ix_6 ON identity_6(a=TRUE);
INSERT INTO identity_6 VALUES(1,1);
INSERT INTO identity_6 VALUES(1,2) ON CONFLICT(a=true) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_6 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_6 INDEXED BY identity_ix_6 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-blob-token
CREATE TABLE identity_7(a ,v);
CREATE UNIQUE INDEX identity_ix_7 ON identity_7(a=X'AB');
INSERT INTO identity_7 VALUES(1,1);
INSERT INTO identity_7 VALUES(1,2) ON CONFLICT(a=x'ab') DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_7 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_7 INDEXED BY identity_ix_7 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-cast-token
CREATE TABLE identity_8(a ,v);
CREATE UNIQUE INDEX identity_ix_8 ON identity_8(CAST(a AS INT));
INSERT INTO identity_8 VALUES(1,1);
INSERT INTO identity_8 VALUES(1,2) ON CONFLICT(CAST(a AS int)) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_8 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_8 INDEXED BY identity_ix_8 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-notnull-strength
CREATE TABLE identity_9(a NOT NULL,v);
CREATE UNIQUE INDEX identity_ix_9 ON identity_9(a ISNULL);
INSERT INTO identity_9 VALUES(1,1);
INSERT INTO identity_9 VALUES(1,2) ON CONFLICT(0 COLLATE binary) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_9 NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_9 INDEXED BY identity_ix_9 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-parser-identity-not-in-list
CREATE TABLE identity_in(a,b,v);
CREATE UNIQUE INDEX identity_in_ix ON identity_in(a NOT IN (b,2));
INSERT INTO identity_in VALUES(1,2,1);
INSERT INTO identity_in VALUES(1,2,2) ON CONFLICT(NOT(a IN (b,2))) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(b),typeof(v) FROM identity_in NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_in INDEXED BY identity_in_ix ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-column-index-collate-canonicalization
CREATE TABLE identity_collate(a,v);
CREATE UNIQUE INDEX identity_collate_ix ON identity_collate(a COLLATE nocase COLLATE binary);
INSERT INTO identity_collate VALUES(1,1);
INSERT INTO identity_collate VALUES(1,2) ON CONFLICT(a COLLATE binary) DO UPDATE SET v=excluded.v;
INSERT INTO identity_collate VALUES(1,3) ON CONFLICT(a COLLATE binary COLLATE binary) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_collate NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_collate INDEXED BY identity_collate_ix ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-first-match-full-and-partial-collations
CREATE TABLE first_match(k,flag,v);
CREATE UNIQUE INDEX first_partial ON first_match(k COLLATE NOCASE) WHERE flag=1;
CREATE UNIQUE INDEX first_full ON first_match(k COLLATE BINARY);
INSERT INTO first_match VALUES('a',0,'old1'),('A',1,'old2');
INSERT INTO first_match VALUES('a',1,'hit-full') ON CONFLICT(k) WHERE flag=1 DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(k),typeof(flag),typeof(v) FROM first_match NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM first_match INDEXED BY first_full ORDER BY rowid;
SELECT rowid,* FROM first_match INDEXED BY first_partial WHERE flag=1 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
DROP INDEX first_partial;
CREATE UNIQUE INDEX first_partial ON first_match(k COLLATE NOCASE) WHERE flag=1;
INSERT INTO first_match VALUES('a',1,'hit-partial') ON CONFLICT(k) WHERE flag=1 DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(k),typeof(flag),typeof(v) FROM first_match NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM first_match INDEXED BY first_full ORDER BY rowid;
SELECT rowid,* FROM first_match INDEXED BY first_partial WHERE flag=1 ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;

-- case: target-double-quoted-literal-null-strength-reduction
CREATE TABLE identity_dqs(a,v);
CREATE UNIQUE INDEX identity_dqs_ix ON identity_dqs("literal" IS NULL);
INSERT INTO identity_dqs VALUES(1,1);
INSERT INTO identity_dqs VALUES(1,2) ON CONFLICT(0 COLLATE binary) DO UPDATE SET v=excluded.v;
SELECT rowid,*,typeof(a),typeof(v) FROM identity_dqs NOT INDEXED ORDER BY rowid;
SELECT rowid,* FROM identity_dqs INDEXED BY identity_dqs_ix ORDER BY rowid;
SELECT changes(),total_changes(),last_insert_rowid();
PRAGMA integrity_check;
