-- SQLITE_FUNC_SLOCHNG functions are constant within one query (not deterministic schema functions).
CREATE TABLE t(x,y); INSERT INTO t VALUES(-9223372036854775808,1);
SELECT sum(abs(x)) FROM t GROUP BY y HAVING typeof(CURRENT_DATE)='integer';
SELECT sum(abs(x)) FROM t GROUP BY y HAVING typeof(CURRENT_TIME)='integer';
SELECT sum(abs(x)) FROM t GROUP BY y HAVING typeof(CURRENT_TIMESTAMP)='integer';
SELECT sum(abs(x)) FROM t GROUP BY y HAVING typeof("current_date"())='integer';
SELECT sum(abs(x)) FROM t GROUP BY y HAVING typeof(date('now'))='integer';
SELECT sum(abs(x)) FROM t GROUP BY y HAVING typeof(date())='integer';
SELECT 1 IN (1,CURRENT_DATE,abs(-9223372036854775808));
SELECT 1 IN (1,abs(-9223372036854775808)+CURRENT_DATE);
SELECT 1 IN (1,date(x),abs(-9223372036854775808)) FROM t;
SELECT abs(x) FROM t WHERE typeof(CURRENT_DATE)='integer';
