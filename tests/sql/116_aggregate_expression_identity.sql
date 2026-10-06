-- O2: sqlite3 :memory: < tests/sql/116_aggregate_expression_identity.sql
-- (the pinned SQLite 3.45.1 shell, also run by scripts/difftest.py).
CREATE TABLE t(g,x);
INSERT INTO t VALUES('a',1),('a',2),('a',2),('b',1),('b',1),('b',2);
-- FILTER is part of identity; count(*) and count() still match. O2: b|2, a|1.
SELECT g,count(*) FILTER (WHERE x=1) FROM t GROUP BY g ORDER BY count() FILTER (WHERE x=2);
SELECT g,count(*) FILTER (WHERE x=1) FROM t GROUP BY g ORDER BY count() FILTER (WHERE x=1);
SELECT g,count(*) FILTER (WHERE x=1) FROM t GROUP BY g HAVING count() FILTER (WHERE x=2)>1 ORDER BY g;
SELECT g,count(*) FILTER (WHERE x=1) FROM t GROUP BY g HAVING count() FILTER (WHERE x=1)>1 ORDER BY g;
-- Matching FILTERs can select an output column from either arm.
SELECT count(*) FILTER (WHERE x=1) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x=1);
SELECT 0 UNION ALL SELECT count(*) FILTER (WHERE x=1) FROM t ORDER BY count() FILTER (WHERE x=1);
-- Each nonmatching compound ORDER BY is an error in O2.
SELECT count(*) FILTER (WHERE x=1) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x=2);
SELECT count(*) FILTER (WHERE x=1) FROM t UNION ALL SELECT 0 ORDER BY count();
SELECT count(*) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x=1);
-- Ordered aggregate identity includes order, length, expression and collation.
SELECT g,group_concat(x ORDER BY x) FROM t GROUP BY g ORDER BY group_concat(x ORDER BY x DESC);
SELECT g,group_concat(x ORDER BY x) FROM t GROUP BY g HAVING group_concat(x ORDER BY x DESC)='2,2,1' ORDER BY g;
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x);
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x ASC);
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x ASC NULLS FIRST);
SELECT group_concat(x ORDER BY x DESC) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x DESC NULLS LAST);
SELECT group_concat(x ORDER BY x COLLATE nocase) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x COLLATE NOCASE);
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x DESC);
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x NULLS LAST);
SELECT group_concat(x ORDER BY x DESC) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x DESC NULLS FIRST);
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY g);
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x,g);
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x);
SELECT group_concat(x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x);
SELECT group_concat(x ORDER BY x COLLATE binary) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x COLLATE nocase);
SELECT group_concat(x ORDER BY x) FILTER (WHERE x=1) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x) FILTER (WHERE x=1);
SELECT group_concat(x ORDER BY x) FILTER (WHERE x=1) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x) FILTER (WHERE x=2);
-- GROUP BY / HAVING still recognize equivalent scalar expressions.
SELECT abs(x),count(*) FILTER (WHERE x=1) FROM t GROUP BY abs(x) HAVING abs((x))=1 ORDER BY abs(x);
SELECT abs(x),count(*) FILTER (WHERE x=2) FROM t GROUP BY abs(x) HAVING abs(x)=2 ORDER BY abs((x));
SELECT typeof(date(*)),count(*) FROM t GROUP BY date() HAVING date(*)=date();
-- Deep clause comparisons ignore source locations and preserve nested identity.
SELECT count(*) FILTER (WHERE x BETWEEN 1 AND 2) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x BETWEEN 1 AND 2);
SELECT count(*) FILTER (WHERE x BETWEEN 1 AND 2) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x BETWEEN 1 AND 1);
SELECT count(*) FILTER (WHERE x IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x IN (1,2));
SELECT count(*) FILTER (WHERE x IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE ((x IN (1,2))));
SELECT count(*) FILTER (WHERE x IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x NOT IN (1,2));
SELECT count(*) FILTER (WHERE x IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x IN (2,1));
SELECT count(*) FILTER (WHERE CASE WHEN x=1 THEN 1 ELSE 0 END) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE CASE WHEN X=1 THEN 1 ELSE 0 END);
SELECT count(*) FILTER (WHERE CASE WHEN x=1 THEN 1 ELSE 0 END) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE CASE WHEN x=1 THEN 0 ELSE 1 END);
SELECT count(*) FILTER (WHERE (CASE x WHEN 1 THEN 1 ELSE 0 END)+1) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE (CASE X WHEN 1 THEN 1 ELSE 0 END)+1);
SELECT count(*) FILTER (WHERE x LIKE '1') FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE X LIKE '1');
SELECT count(*) FILTER (WHERE x LIKE '1' ESCAPE '/') FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x LIKE '1' ESCAPE '!');
SELECT count(*) FILTER (WHERE true) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE TRUE);
SELECT count(*) FILTER (WHERE true) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE true);
SELECT count(*) FILTER (WHERE true) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE false);
SELECT count(*) FILTER (WHERE x IS NULL) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE X IS NULL);
SELECT count(*) FILTER (WHERE x IS NULL) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x IS NOT NULL);
SELECT count(*) FILTER (WHERE (SELECT 1)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE (SELECT 1));
SELECT group_concat(x ORDER BY CASE WHEN x=1 THEN 1 ELSE 0 END) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY CASE WHEN X=1 THEN 1 ELSE 0 END);
SELECT group_concat(x ORDER BY x IN (1,2)) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY X IN (1,2));
SELECT group_concat(x ORDER BY x IN (1,2)) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x IN (1));
-- SQLite's parser represents these alternate spellings with the same tree.
SELECT count(*) FILTER (WHERE x LIKE '1') FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE like('1',x));
SELECT count(*) FILTER (WHERE x NOT LIKE '1') FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE NOT(like('1',x)));
SELECT count(*) FILTER (WHERE x NOT BETWEEN 1 AND 2) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE NOT(x BETWEEN 1 AND 2));
SELECT count(*) FILTER (WHERE x NOT IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE NOT(x IN (1,2)));
SELECT count(*) FILTER (WHERE x IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE NOT(x IN (1,2)));
SELECT count(*) FILTER (WHERE 01) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE 1);
SELECT count(*) FILTER (WHERE 1.0) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE 1.00);
SELECT count(*) FILTER (WHERE x=1) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE t.x=1);
SELECT count(*) FILTER (WHERE x=1) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE absent.x=1);
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY t.x);
SELECT 0 UNION ALL SELECT count(*) FILTER (WHERE x=1) FROM t ORDER BY count() FILTER (WHERE t.x=1);
CREATE TABLE u(x);
INSERT INTO u VALUES(1),(3);
SELECT count(*) FILTER (WHERE t.x=1) FROM t,u UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE u.x=1);
