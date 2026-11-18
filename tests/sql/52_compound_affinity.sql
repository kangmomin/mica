-- compound-subquery-column-affinity: differential regression against SQLite 3.45.1.
CREATE TABLE t(n INTEGER, s TEXT);
INSERT INTO t VALUES (10, '10');
SELECT x, x = 10, x = '10' FROM (SELECT n AS x FROM t UNION ALL SELECT s FROM t);
CREATE VIEW v AS SELECT n AS x FROM t UNION ALL SELECT s FROM t;
SELECT x, x = 10, x = '10' FROM v;

SELECT x,typeof(x),x=10,x='10' FROM (SELECT s AS x FROM t UNION ALL SELECT n FROM t);
SELECT x,typeof(x),x='10' FROM (SELECT n AS x FROM t UNION ALL SELECT 10);
SELECT x,typeof(x),x='10' FROM (SELECT n AS x FROM t UNION ALL SELECT '10');
SELECT x,typeof(x),x='10' FROM (SELECT n AS x FROM t UNION ALL SELECT NULL);
SELECT x,typeof(x),x='10' FROM (SELECT n AS x FROM t UNION ALL SELECT x'3130');
SELECT x,typeof(x),x=10 FROM (SELECT s AS x FROM t UNION ALL SELECT 10);
SELECT x,typeof(x),x=10 FROM (SELECT s AS x FROM t UNION ALL SELECT NULL);
SELECT x,typeof(x),x=10 FROM (SELECT s AS x FROM t UNION ALL SELECT CASE WHEN 1 THEN '10' ELSE NULL END);
SELECT x,typeof(x),x='10' FROM (SELECT n AS x FROM t UNION ALL SELECT coalesce(n,0) FROM t);
SELECT x,typeof(x),x='10' FROM (SELECT n AS x FROM t UNION ALL SELECT +s FROM t);
SELECT x,typeof(x),x='10' FROM (SELECT n AS x FROM t UNION ALL SELECT -s FROM t);
SELECT x,typeof(x),x='10' FROM (SELECT n AS x FROM t UNION ALL SELECT CAST(s AS INTEGER) FROM t);
SELECT x,typeof(x),x='10' FROM (SELECT CAST(n AS REAL) AS x FROM t UNION ALL SELECT n FROM t);
CREATE VIEW v2 AS SELECT * FROM v;
SELECT x,typeof(x),x=10,x='10' FROM v2;

-- REAL derived columns restore integer values from later compound arms.
CREATE TABLE real_source(r REAL);
CREATE VIEW real_view AS SELECT r AS x FROM real_source UNION SELECT 3;
SELECT x,typeof(x),length(x) FROM real_view;
SELECT typeof(min(x)),sum(length(x)) FROM real_view;
SELECT x,typeof(x) FROM (SELECT r AS x FROM real_source UNION SELECT 3);
SELECT x,typeof(x) FROM (SELECT r AS x FROM real_source UNION ALL SELECT 3);
SELECT x,typeof(x) FROM (SELECT r AS x FROM real_source UNION SELECT '3');
SELECT x,typeof(x) FROM (SELECT r AS x FROM real_source UNION SELECT x'33');
SELECT x,typeof(x) FROM (SELECT CAST(r AS REAL) AS x FROM real_source UNION SELECT 3);
-- LIKE/GLOB are TK_FUNCTION; their NOT forms have numeric TK_NOT metadata.
SELECT x,typeof(x),x='0' FROM (SELECT r AS x FROM real_source UNION SELECT 'a' LIKE 'b');
SELECT x,typeof(x),x='0' FROM (SELECT r AS x FROM real_source UNION SELECT 'a' GLOB 'b');
SELECT x,typeof(x),x='0' FROM (SELECT r AS x FROM real_source UNION SELECT 'a' LIKE 'b' ESCAPE '!');
SELECT x,typeof(x),x='1' FROM (SELECT r AS x FROM real_source UNION SELECT 'a' NOT LIKE 'b');
SELECT x,typeof(x),x='1' FROM (SELECT r AS x FROM real_source UNION SELECT 'a' NOT GLOB 'b');
