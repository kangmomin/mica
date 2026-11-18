-- U5a cr1: child-first resolution of NULL predicates (sqlite3.c:107113–107125).
CREATE TABLE nested_null(k,a NOT NULL,v);
CREATE UNIQUE INDEX ux_null ON nested_null(k) WHERE (a IS NULL) IS NOT NULL;
INSERT INTO nested_null VALUES(1,2,3);
INSERT INTO nested_null VALUES(1,2,4) ON CONFLICT(k) WHERE 1 DO UPDATE SET v=excluded.v;
SELECT *,changes(),total_changes(),last_insert_rowid() FROM nested_null;

-- Target terms are name-resolved but never evaluated (153489–153559).
CREATE TABLE target_terms(k,v);
CREATE UNIQUE INDEX ux_terms ON target_terms(k,k);
INSERT INTO target_terms VALUES(1,10);
INSERT INTO target_terms VALUES(1,20) ON CONFLICT(k,(SELECT 1,2)) DO UPDATE SET v=excluded.v;
INSERT INTO target_terms VALUES(1,30) ON CONFLICT(k,(1,2)) DO UPDATE SET v=excluded.v;
INSERT INTO target_terms VALUES(1,40) ON CONFLICT(k,v COLLATE missing) DO UPDATE SET v=excluded.v;
INSERT INTO target_terms VALUES(1,50) ON CONFLICT(k,(SELECT (1,2))) DO UPDATE SET v=excluded.v;
INSERT INTO target_terms VALUES(1,60) ON CONFLICT(k,(SELECT v COLLATE missing)) DO UPDATE SET v=excluded.v;
INSERT INTO target_terms VALUES(1,70) ON CONFLICT(k,(SELECT 1 WHERE 1 COLLATE missing)) DO UPDATE SET v=excluded.v;
INSERT INTO target_terms VALUES(1,80) ON CONFLICT(k,(SELECT (SELECT 1,2))) DO UPDATE SET v=excluded.v;
INSERT INTO target_terms VALUES(1,90) ON CONFLICT(k,(SELECT 1 ORDER BY 1 COLLATE missing)) DO UPDATE SET v=excluded.v;
INSERT INTO target_terms VALUES(1,100) ON CONFLICT(k,(SELECT 1 UNION SELECT 2 ORDER BY 1 COLLATE missing)) DO UPDATE SET v=excluded.v;
SELECT *,changes(),total_changes(),last_insert_rowid() FROM target_terms;

CREATE TABLE ignored_where(k UNIQUE,v);
INSERT INTO ignored_where VALUES(1,10);
INSERT INTO ignored_where VALUES(1,20) ON CONFLICT(k) WHERE (1,2) DO UPDATE SET v=excluded.v;
INSERT INTO ignored_where VALUES(1,30) ON CONFLICT(k) WHERE v COLLATE missing DO UPDATE SET v=excluded.v;
SELECT *,changes(),total_changes(),last_insert_rowid() FROM ignored_where;
PRAGMA integrity_check;
