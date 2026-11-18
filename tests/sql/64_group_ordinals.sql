-- group-by-term-ordinal-message: differential regression against SQLite 3.45.1.
CREATE TABLE t(a, b);
SELECT count(*) FROM t GROUP BY a, 5;
SELECT count(*) FROM t GROUP BY a, b, 7;

SELECT count(*) FROM t GROUP BY a,b,a,7;
SELECT count(*) FROM t GROUP BY a,a,a,a,a,a,a,a,a,a,7;
SELECT count(*) FROM t GROUP BY a,a,a,a,a,a,a,a,a,a,a,7;
SELECT count(*) FROM t GROUP BY a,a,a,a,a,a,a,a,a,a,a,a,7;
