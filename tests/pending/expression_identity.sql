-- Task #23: implement SQLite 3.45.1 expression identity, including parser rewrites.
-- U4 identity cases that differ between base and O2 are retained here.
-- O2 outputs below use .mode quote; rows are separated by /, errors omit line numbers.
-- Run: pinned-sqlite3 -batch -cmd ".mode quote" :memory: < this-file
CREATE TABLE t(g,x);
INSERT INTO t VALUES('a',1),('a',2),('a',2),('b',1),('b',1),('b',2);
-- From 116:11; O2: 0 / 3
SELECT count(*) FILTER (WHERE x=1) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x=1);
-- From 116:12; O2: 0 / 3
SELECT 0 UNION ALL SELECT count(*) FILTER (WHERE x=1) FROM t ORDER BY count() FILTER (WHERE x=1);
-- From 116:25; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x DESC);
-- From 116:26; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x NULLS LAST);
-- From 116:27; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x DESC) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x DESC NULLS FIRST);
-- From 116:28; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY g);
-- From 116:29; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x,g);
-- From 116:30; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x);
-- From 116:31; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x);
-- From 116:32; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x COLLATE binary) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x COLLATE nocase);
-- From 116:34; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x) FILTER (WHERE x=1) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x) FILTER (WHERE x=2);
-- From 116:38; O2: 'text',6
-- Base lacks date(); retained with the other U4 identity fixtures.
SELECT typeof(date(*)),count(*) FROM t GROUP BY date() HAVING date(*)=date();
-- From 116:40; O2: 0 / 6
SELECT count(*) FILTER (WHERE x BETWEEN 1 AND 2) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x BETWEEN 1 AND 2);
-- From 116:42; O2: 0 / 6
SELECT count(*) FILTER (WHERE x IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE x IN (1,2));
-- From 116:43; O2: 0 / 6
SELECT count(*) FILTER (WHERE x IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE ((x IN (1,2))));
-- From 116:46; O2: 0 / 3
SELECT count(*) FILTER (WHERE CASE WHEN x=1 THEN 1 ELSE 0 END) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE CASE WHEN X=1 THEN 1 ELSE 0 END);
-- From 116:48; O2: 0 / 6
SELECT count(*) FILTER (WHERE (CASE x WHEN 1 THEN 1 ELSE 0 END)+1) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE (CASE X WHEN 1 THEN 1 ELSE 0 END)+1);
-- From 116:49; O2: 0 / 3
SELECT count(*) FILTER (WHERE x LIKE '1') FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE X LIKE '1');
-- From 116:52; O2: 0 / 6
SELECT count(*) FILTER (WHERE true) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE true);
-- From 116:54; O2: 0 / 0
SELECT count(*) FILTER (WHERE x IS NULL) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE X IS NULL);
-- From 116:59; O2: 1st ORDER BY term does not match any column in the result set
SELECT group_concat(x ORDER BY x IN (1,2)) FROM t UNION ALL SELECT '' ORDER BY group_concat(x ORDER BY x IN (1));
-- From 116:61; O2: 0 / 3
SELECT count(*) FILTER (WHERE x LIKE '1') FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE like('1',x));
-- From 116:62; O2: 0 / 3
SELECT count(*) FILTER (WHERE x NOT LIKE '1') FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE NOT(like('1',x)));
-- From 116:63; O2: 0 / 0
SELECT count(*) FILTER (WHERE x NOT BETWEEN 1 AND 2) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE NOT(x BETWEEN 1 AND 2));
-- From 116:64; O2: 0 / 0
SELECT count(*) FILTER (WHERE x NOT IN (1,2)) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE NOT(x IN (1,2)));
-- From 116:66; O2: 0 / 6
SELECT count(*) FILTER (WHERE 01) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE 1);
-- From 116:68; O2: 0 / 3
SELECT count(*) FILTER (WHERE x=1) FROM t UNION ALL SELECT 0 ORDER BY count() FILTER (WHERE t.x=1);
-- From 116:71; O2: 0 / 3
SELECT 0 UNION ALL SELECT count(*) FILTER (WHERE x=1) FROM t ORDER BY count() FILTER (WHERE t.x=1);
-- From 113:30; O2: '' / 'x'
SELECT char(*) UNION ALL SELECT 'x' ORDER BY char();
-- From 113:31; O2: 1 / 2
SELECT count(*) UNION ALL SELECT 2 ORDER BY count();
-- From 113:32; O2: '' / 'x'
SELECT char() UNION ALL SELECT 'x' ORDER BY char(*);
