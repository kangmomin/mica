-- Function registration, parse-time arity, CURRENT keywords, and f(*) lowering.
-- O2 = /workspace/best-of-opus-5.5-opus/oracle/o2build/sqlite3
-- O2 command: TZ=<UTC|America/New_York|Asia/Seoul> O2 :memory: "<SELECT below>".
-- Fraction suffixes are 2E2C2727 (-0.5) and 2E2E2C27 (-0.25). Use the last
-- four characters: the datetime year can gain a sign in some time zones.
SELECT hex(substr(time('-4713-11-24 12:00:00','-0.5 seconds','localtime','subsec'),-4));
SELECT hex(substr(time('-4713-11-24 12:00:00','-0.25 seconds','localtime','subsec'),-4));
SELECT hex(substr(datetime('-4713-11-24 12:00:00','-0.5 seconds','localtime','subsec'),-4));
SELECT hex(substr(datetime('-4713-11-24 12:00:00','-0.25 seconds','localtime','subsec'),-4));
-- O2 command for each statement: O2 :memory: '<SELECT below>'.
-- All 128-argument calls report "too many arguments on function <raw token>",
-- including quotes/brackets/backticks, before integer-zero AND folding.
SELECT "date"(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT 0 AND "date"(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT [Date](1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT 0 AND [Date](1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT `DaTe`(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT 0 AND `DaTe`(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT DaTe(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT 0 AND DaTe(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT nosuch(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT 0 AND nosuch(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT count(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT 0 AND count(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT max(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT 0 AND max(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1);
SELECT length(date()), length(time()), length(datetime()), typeof(julianday()), typeof(unixepoch()), strftime();
SELECT length(CURRENT_DATE), length(CURRENT_TIME), length(CURRENT_TIMESTAMP), CURRENT_DATE=date('now'), CURRENT_TIME=time('now'), CURRENT_TIMESTAMP=datetime('now');
SELECT length(date(*)), typeof(julianday(*)), typeof(unixepoch(*)), strftime(*), length(time(*)), length(datetime(*));
SELECT char(*) UNION ALL SELECT 'x' ORDER BY char();
SELECT count(*) UNION ALL SELECT 2 ORDER BY count();
SELECT char() UNION ALL SELECT 'x' ORDER BY char(*);
SELECT timediff(*);
SELECT timediff('2000-01-01');
SELECT timediff('2000-01-01','2000-01-01','subsec');
SELECT abs(*);
SELECT 0 AND timediff(*);
SELECT 0 AND "CURRENT_TIME"(1);
SELECT current_time();
SELECT current_date();
SELECT current_timestamp();
SELECT "CURRENT_TIME"(1);
SELECT length("CURRENT_TIMESTAMP"(*)), length("current_date"());
SELECT strftime(NULL,abs(-9223372036854775808));
SELECT date('2000-01-01','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec');
SELECT 0 AND date('2000-01-01','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec');
SELECT date('2000-01-01','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec');
SELECT 0 AND date('2000-01-01','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec','subsec');
CREATE TABLE clocks(id, d DEFAULT CURRENT_DATE, t DEFAULT CURRENT_TIME, ts DEFAULT CURRENT_TIMESTAMP);
INSERT INTO clocks(id) VALUES(1),(2);
SELECT id,typeof(d),length(d),typeof(t),length(t),typeof(ts),length(ts),d=substr(ts,1,10),t=substr(ts,12) FROM clocks ORDER BY id;
SELECT count(DISTINCT ts) FROM clocks;
CREATE VIEW clock_view AS SELECT CURRENT_TIMESTAMP= datetime('now') AS same; SELECT * FROM clock_view;
DELETE FROM clocks;
CREATE TABLE current_check(x CHECK(length(CURRENT_DATE)=10 AND length(CURRENT_TIME)=8 AND length(CURRENT_TIMESTAMP)=19)); INSERT INTO current_check VALUES(1); SELECT * FROM current_check;
CREATE TABLE bad_default(x DEFAULT (date(?)));
CREATE TABLE fixed_default(x DEFAULT (date('2000-02-29'))); INSERT INTO fixed_default DEFAULT VALUES; SELECT * FROM fixed_default;
