-- DISTINCT, GROUP BY, aggregate DISTINCT and compound SELECT keep SQLite's representative row
-- among values that compare equal (NOCASE, INTEGER/REAL, embedded NUL, invalid UTF-8); the
-- outer query shows its type and every byte.
SELECT x, hex(x) FROM (SELECT 'Z' COLLATE NOCASE AS x UNION SELECT column1 FROM (VALUES('a'),('z')));
SELECT x, hex(x) FROM (SELECT 'c' COLLATE NOCASE AS x UNION SELECT column1 FROM (VALUES('a'),('C')));
SELECT x, typeof(x) FROM (SELECT column1 AS x FROM (VALUES(2),(4)) UNION SELECT column1 FROM (VALUES(1),(3),(4.0)));
SELECT x, typeof(x) FROM (SELECT column1 AS x FROM (VALUES(2.0),(4)) UNION SELECT column1 FROM (VALUES(2),(4.0)) UNION SELECT 4);
SELECT hex(x) FROM (SELECT CAST(x'610078' AS TEXT) COLLATE NOCASE AS x UNION SELECT CAST(x'410078' AS TEXT));
SELECT hex(x) FROM (SELECT CAST(x'ff61' AS TEXT) COLLATE NOCASE AS x UNION SELECT CAST(x'ff41' AS TEXT) UNION SELECT CAST(x'fe' AS TEXT));
SELECT hex(x), typeof(x) FROM (SELECT x'00ff' AS x UNION SELECT x'00ff' UNION SELECT CAST(x'00ff' AS TEXT));
SELECT hex(x) FROM (SELECT DISTINCT column1 COLLATE NOCASE AS x FROM (VALUES('b'),('B'),('a'),('A'),(CAST(x'620063' AS TEXT)),(CAST(x'420063' AS TEXT))));
SELECT x, typeof(x) FROM (SELECT DISTINCT column1 AS x FROM (VALUES(1),(1.0),(2.0),(2),(NULL),(NULL)));
SELECT hex(x), typeof(x) FROM (SELECT DISTINCT column1 COLLATE RTRIM AS x FROM (VALUES('a '),('a'),('a  '),(CAST(x'ff20' AS TEXT)),(CAST(x'ff' AS TEXT))));
SELECT x, typeof(x), hex(y) FROM (SELECT DISTINCT max(v) AS x, k COLLATE NOCASE AS y FROM (SELECT column1 AS k, column2 AS v FROM (VALUES('a',1),('A',1.0),('b',2))) GROUP BY k);
SELECT hex(x), typeof(x), n FROM (SELECT DISTINCT k COLLATE NOCASE AS x, count(*) AS n FROM (SELECT column1 AS k FROM (VALUES('q'),('Q'),('Q'),('r'))) GROUP BY k);
SELECT hex(k), count(*) FROM (SELECT column1 AS k FROM (VALUES('x'),('X'),('y'),(CAST(x'780061' AS TEXT)),(CAST(x'580061' AS TEXT)))) GROUP BY k COLLATE NOCASE ORDER BY 1;
SELECT k, typeof(k), count(*) FROM (SELECT column1 AS k FROM (VALUES(1.0),(1),(2),(2.0),(NULL),(NULL))) GROUP BY k ORDER BY 1;
SELECT hex(min(k)), hex(max(k)), count(*) FROM (SELECT column1 AS k FROM (VALUES('a'),('A'),('b'))) GROUP BY k COLLATE NOCASE ORDER BY 3;
SELECT hex(group_concat(DISTINCT x)) FROM (SELECT column1 COLLATE NOCASE AS x FROM (VALUES('b'),('B'),('a'),('b'),(CAST(x'610062' AS TEXT)),(CAST(x'410062' AS TEXT))));
SELECT count(DISTINCT x), sum(DISTINCT x), typeof(sum(DISTINCT x)) FROM (SELECT column1 AS x FROM (VALUES(1),(1.0),(2),(2.5),(NULL)));
SELECT sum(DISTINCT x), typeof(sum(DISTINCT x)), total(DISTINCT x) FROM (SELECT column1 AS x FROM (VALUES(1.0),(1),(2)));
SELECT g, hex(group_concat(DISTINCT x)), count(DISTINCT x) FROM (SELECT column1 AS g, column2 COLLATE NOCASE AS x FROM (VALUES(1,'a'),(2,'A'),(1,'A'),(2,'a'),(1,'b'))) GROUP BY g ORDER BY g;
SELECT x, typeof(x) FROM (SELECT column1 AS x FROM (VALUES(1.0),(2),(3)) INTERSECT SELECT column1 FROM (VALUES(1),(2.0),(5)));
SELECT hex(x) FROM (SELECT column1 COLLATE NOCASE AS x FROM (VALUES('a'),('B'),('c')) EXCEPT SELECT column1 FROM (VALUES('A'),('C')));
SELECT hex(x) FROM (SELECT column1 COLLATE NOCASE AS x FROM (VALUES('b'),('B'),('a')) INTERSECT SELECT column1 FROM (VALUES('B'),('A')));
SELECT x FROM (SELECT column1 AS x FROM (VALUES(1),(2)) UNION ALL SELECT 2 UNION SELECT 3 EXCEPT SELECT 1);
SELECT a, b, hex(c) FROM (SELECT 1 AS a, 'x' COLLATE NOCASE AS b, 'p' AS c UNION SELECT 1.0, 'X', 'p' UNION SELECT 1, 'x', 'P');
