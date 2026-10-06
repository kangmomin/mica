-- T0c suite (3), part 2: API-action scenarios (statement lifetime, interleaving, parameters).
--
-- Same format, labels and comparison as catalog.sql, plus these directives on retained
-- statements (every frozen Connection/Statement entry point is exercised here against O2):
--   "-- @step <name>"              one step: ROW(typed values) | DONE | ERR(step, primary code)
--   "-- @reset <name>"             reset (its return value is not compared)
--   "-- @finalize <name>"          release the statement (drop it)
--   "-- @bind <name> <i> <lit>"    bind one SQL literal to parameter i (1-9 digits). <lit> is exactly
--                                  NULL (any case), 'text' (with '' for a quote), x'hex' (an even
--                                  number of hex digits), or an optional sign followed by a decimal
--                                  integer or real (digits, optional fraction, optional exponent) or
--                                  by 0x and hex digits; the bound value is the value the same
--                                  literal has in SQL, as each side gets it by evaluating SELECT <lit>
--                                  on its own engine (a decimal integer beyond 64 bits is a REAL).
--                                  OK | ERR(bind, primary code): anything else (spaces, an expression),
--                                  or a literal SQL rejects (an oversized hex literal,
--                                  -0x8000000000000000, an unterminated text) is ERR(bind, 1) with
--                                  nothing bound; one longer than 511 bytes is INVALID(literal)
--   "-- @clear <name>"             clear_bindings
--   "-- @params <name> <names...>" parameter_count and parameter_index of each name (0 = none)
-- After every action the connection counters (last_insert_rowid, changes, total_changes) and
-- is_autocommit are compared as well; @prepare also records the result column signature
-- cols=[N,len:name,...] (the count, then each name prefixed by its byte length, so no two shapes
-- print alike), and the result of every execution prints it again -- @run, @step, a masked step
-- that is not INVALID-CONST and each statement of an SQL line, cols=[0] when it has no columns --
-- so a shape a re-preparation changed shows even on an empty result. A line may hold several
-- statements and a trailing comment
-- (prepare consumes them through its tail). Directive words and flags are separated by spaces or
-- tabs only (scripts/check-scenarios.py rejects any other whitespace among a directive's words and
-- flags; its SQL text or literal may hold any). A statement handle <name> is 1-63 of [a-z0-9-],
-- compared whole, and is declared from its @prepare until its @finalize whatever the outcome
-- (catalog.sql): at most 32 handles are declared at once, and a declared handle is not prepared
-- again; that, or a malformed directive (an unknown verb, an argument the verb does not take, an
-- unknown or repeated flag), stops the run.
--
-- Rules for this file:
--   * every SELECT that is stepped partially has an ORDER BY on a unique key, so the row
--     sequence is plan-independent;
--   * no statement observes plans or what the helper variants change (schema tables,
--     index_list/index_info/index_xinfo, schema_version, EXPLAIN, INDEXED BY, ANALYZE); the
--     generator lane rule (plan §6.3-1) does not apply to these fixed scenarios, so PRAGMAs the
--     helpers leave unchanged (table_info, integrity_check) are allowed; every scenario must give
--     identical outcomes on O2 under all variants V0-V7 (checked by scripts/check-scenarios.py
--     statically and by H0 on O2);
--   * retained statements (@prepare) are queries or DML (SELECT, VALUES, PRAGMA reads, INSERT,
--     REPLACE, UPDATE, DELETE; no OR ROLLBACK); DDL, transaction control and header writes run
--     as SQL lines;
--   * interleavings whose results SQLite leaves undefined are not compared here; they are exercised
--     for safety only by api-safety.sql (see there). In particular, while another statement is
--     started (statically; H0 checks "active" on O2), no statement changes (or tries to change) the
--     temp schema or a temp header field and no transaction that ran DDL is rolled back (SQLite
--     then expires the active execution at once: it aborts if it opens a cursor later, which
--     depends on its plan), no compared step continues an execution that SQLite expired in another
--     way (a DROP INDEX, or a DROP TABLE of a table with triggers, that fails with LOCKED beside a
--     reader has written the schema cookie before the lock check, and in autocommit mode its own
--     rollback expires every statement: the scenarios below reset that reader next; H0's label run
--     reads every expiry from O2 itself, and an execution stays expired for this rule even if a
--     later CREATE INDEX lets O2 finish it), a started statement is never cleared with
--     clear_bindings (whether the rest of that execution sees the new NULLs depends on the plan),
--     no compared step continues an execution after another action changed its inputs -- the tables
--     and views it reads (per schema; where SQLite names no schema for a read, in every schema that
--     has the table), the schema for schema tables and metadata PRAGMAs, the connection counters
--     for changes(), total_changes() and last_insert_rowid(), everything for other PRAGMAs or when
--     not all inputs can be tracked -- by a net change (also through a ROLLBACK; a failed write
--     whose table effects were fully rolled back, even one with rolled-back trigger effects, a
--     trigger that does not fire, a no-op DDL or an index build leaves every table's rows as they
--     were, though the counters or the schema may change -- but an OR FAIL write's partial effects
--     do change them; inputs are not static, so only H0 checks this, on O2) -- and a statement
--     whose step returned an error is reset before it is bound again (see Binding).
-- A statement is active from its first step until it returns DONE or an error, is reset, or
-- is released. The next step after DONE or an error restarts the statement (implicit reset).
-- An active statement is a *database reader* when it reads main or temp (a table, view, the
-- schema tables, or a PRAGMA that reads the database); a statement over constants only (SELECT
-- without FROM, VALUES) is not. DROP TABLE/DROP INDEX fail with LOCKED while any other active
-- statement is a database reader (O2 counts reading VMs, nVdbeRead, sqlite3.c:99350).
-- Re-preparation (plan §6.2 (h)): before an execution starts, a statement is re-prepared if the
-- main or temp schema changed since it was (re)prepared, and a PRAGMA statement before every
-- execution after its first; it then runs against the current schema (a temp object shadows a
-- main one of the same name, * re-expands, bindings are kept). If the re-preparation fails, the
-- step returns that error and the next step tries again. An active execution is never
-- re-prepared. Mica evaluates a PRAGMA's first execution against the current state too, but SQLite
-- may report the state at its preparation there (it computes some PRAGMA values when it compiles
-- them -- page_size, index_list of a table created since), so that first execution is not compared
-- after a state change: retained PRAGMAs run once before any SQL line or retained DML execution
-- follows their @prepare. A PRAGMA schema_version write while statements are prepared
-- is excluded (pragma.html: a reused value runs them "using an obsolete schema"; sqlite3.c:139949).
-- Binding (plan §6.2 (d)): bind is OK while the statement is unstarted (after prepare or reset;
-- RANGE for an index outside 1..parameter_count) and MISUSE without effect while it is active or
-- after it returned DONE. Binding after a step that returned an error, before a reset, is an API
-- misuse (sqlite3.h:4661) whose result depends on SQLite internals: this file resets first, and
-- api-safety.sql covers it with a masked @bind?.

-- scenario: active-statement-blocks-drop
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v);
CREATE TABLE u(y);
CREATE VIEW w AS SELECT y FROM u;
CREATE TRIGGER u_ins AFTER INSERT ON u BEGIN SELECT 1; END;
INSERT INTO t VALUES(1, 'a'), (2, 'b'), (3, 'c');
-- @prepare s: SELECT x, v FROM t ORDER BY x
-- @step s
DROP TABLE t;
DROP VIEW w;
DROP TRIGGER u_ins;
DROP TABLE u;
CREATE INDEX uy ON u(y);
-- @step s
-- @step s
DROP INDEX uy;
-- @reset s
DROP INDEX uy;
DROP TABLE u;
-- @run s
DROP TABLE t;

-- scenario: drop-is-blocked-only-by-database-readers
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY);
CREATE TABLE u(y);
CREATE INDEX uy ON u(y);
CREATE TABLE p(a, b);
CREATE TEMP TABLE tt(z INTEGER PRIMARY KEY);
INSERT INTO t VALUES(3), (1), (2);
INSERT INTO tt VALUES(1), (2);
-- @prepare k: SELECT 1 AS k ORDER BY k
-- @prepare v: VALUES(1), (2)
-- @step k
-- @step v
DROP INDEX uy;
CREATE INDEX uy ON u(y);
-- @step k
-- @step v
-- @step v
-- @prepare m: SELECT x FROM t ORDER BY -x
-- @step m
DROP INDEX uy;
-- @reset m
-- @prepare g: PRAGMA table_info(p)
-- @step g
DROP TABLE u;
-- @reset g
-- @prepare z: SELECT z FROM tt ORDER BY z
-- @step z
DROP TABLE u;
-- @reset z
DROP TABLE u;

-- scenario: reset-release-or-completion-ends-activity
-- requires: E2
CREATE TABLE a(x INTEGER PRIMARY KEY);
CREATE TABLE b(x INTEGER PRIMARY KEY);
CREATE TABLE c(x INTEGER PRIMARY KEY);
CREATE TABLE d(x INTEGER PRIMARY KEY);
INSERT INTO a VALUES(1), (2);
INSERT INTO b VALUES(1), (2);
INSERT INTO c VALUES(1);
-- @prepare sa: SELECT x FROM a ORDER BY x
-- @prepare sb: SELECT x FROM b ORDER BY x
-- @prepare sc: SELECT x FROM c ORDER BY x
-- @step sa
-- @step sb
-- @step sc
DROP TABLE d;
-- @reset sa
DROP TABLE d;
-- @finalize sb
DROP TABLE d;
-- @step sc
DROP TABLE d;
-- @step sa
DROP TABLE c;
-- @reset sa
DROP TABLE c;
-- @step sc

-- scenario: step-after-done-or-error-restarts
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY);
INSERT INTO t VALUES(1), (2);
-- @prepare s: SELECT x FROM t ORDER BY x
-- @step s
-- @step s
-- @step s
-- @step s
-- @prepare i: INSERT INTO t VALUES(?1)
-- @bind i 1 3
-- @step i
-- @step i
-- @step i
-- @reset i
-- @bind i 1 4
-- @step i
-- @run s

-- scenario: failed-repreparation-is-retried-and-keeps-bindings
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY);
-- @prepare s: SELECT x, ?1 FROM t ORDER BY x
-- @bind s 1 41
DROP TABLE t;
-- @step s
-- @step s
CREATE TABLE t(x INTEGER PRIMARY KEY);
INSERT INTO t VALUES(1);
-- @step s
-- @bind s 1 42
-- @step s
-- @bind s 1 42
-- @reset s
-- @bind s 1 42
-- @step s

-- scenario: statements-reprepare-against-the-current-schema
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY);
INSERT INTO t VALUES(1), (2);
CREATE VIEW w AS SELECT * FROM t;
-- @prepare s: SELECT * FROM t ORDER BY 1
-- @prepare p: PRAGMA table_info(w)
-- @prepare q: SELECT x FROM t ORDER BY x
-- @prepare u: PRAGMA user_version
-- @run s
-- @run p
-- @run q
-- @run u
PRAGMA user_version = 7;
-- @run u
CREATE TEMP TABLE t(x INTEGER PRIMARY KEY);
INSERT INTO temp.t VALUES(10);
-- @run q
-- @run s
DROP TABLE temp.t;
-- @run q
DROP TABLE t;
-- @step p
-- @step s
-- @step p
CREATE TABLE t(a INTEGER PRIMARY KEY, b);
INSERT INTO t VALUES(5, 'five');
-- @run p
-- @run s
-- @step s
-- @bind s 1 1
-- @step s
-- @bind s 1 1

-- scenario: rolled-back-schema-is-seen-by-the-next-execution
-- requires: E2
CREATE TABLE k(c PRIMARY KEY);
INSERT INTO k VALUES(1);
BEGIN;
CREATE TABLE r(z INTEGER PRIMARY KEY);
INSERT INTO r VALUES(7);
-- @prepare a: SELECT z FROM r ORDER BY z
-- @run a
ROLLBACK;
-- @step a
BEGIN;
CREATE TABLE r(z INTEGER PRIMARY KEY);
INSERT INTO r VALUES(8);
-- @run a
INSERT OR ROLLBACK INTO k VALUES(1);
-- @step a
CREATE TABLE r(z INTEGER PRIMARY KEY);
INSERT INTO r VALUES(9);
-- @step a
-- @step a

-- scenario: pattern-parameters-rebound-between-executions
-- requires: E2
CREATE TABLE t(x TEXT);
INSERT INTO t VALUES('a'), ('a_'), ('ab'), ('b');
-- @prepare l: SELECT x FROM t WHERE x LIKE ?1 ORDER BY x
-- @prepare g: SELECT x FROM t WHERE x GLOB ?1 ORDER BY x
-- @prepare e: SELECT x FROM t WHERE x LIKE ?1 ESCAPE ?2 ORDER BY x
-- @prepare h: SELECT x, ?33 FROM t WHERE x LIKE ?32 ORDER BY x
-- @prepare s: SELECT x, x LIKE ?1 FROM t ORDER BY x
-- @bind l 1 'a%'
-- @bind g 1 'b*'
-- @bind e 1 'a!_'
-- @bind e 2 '!'
-- @bind h 32 'a%'
-- @bind h 33 'p'
-- @bind s 1 'a%'
-- @step l
-- @step g
-- @step e
-- @step h
-- @step s
-- @reset l
-- @reset g
-- @reset e
-- @reset h
-- @reset s
-- @bind l 1 'b%'
-- @clear g
-- @bind e 1 'a%'
-- @bind h 33 'q'
-- @bind s 1 'b%'
-- @run l
-- @run g
-- @run e
-- @run h
-- @run s
-- @reset h
-- @bind h 32 'b%'
-- @run h

-- scenario: commit-and-rollback-with-active-reader-of-untouched-table
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY);
CREATE TABLE u(y);
INSERT INTO t VALUES(1), (2), (3), (4);
BEGIN;
INSERT INTO u VALUES(10);
-- @prepare s: SELECT x FROM t ORDER BY x
-- @step s
COMMIT;
-- @step s
BEGIN;
INSERT INTO u VALUES(20);
UPDATE u SET y = y + 1;
ROLLBACK;
-- @step s
BEGIN;
DELETE FROM u;
COMMIT;
-- @step s
-- @step s
SELECT y FROM u;

-- scenario: commit-with-active-reader-of-changed-table
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v);
INSERT INTO t VALUES(1, 'a'), (2, 'b'), (3, 'c');
BEGIN;
UPDATE t SET v = v || '!' WHERE x >= 2;
INSERT INTO t VALUES(4, 'd');
-- @prepare s: SELECT x, v FROM t ORDER BY x
-- @prepare m: SELECT x, v FROM t ORDER BY v || x
-- @step s
-- @step m
-- @step s
COMMIT;
-- @step s
-- @step m
-- @step s
-- @step s
-- @step m
SELECT x, v FROM t ORDER BY x;

-- scenario: ddl-and-writes-beside-an-active-reader
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v);
CREATE TABLE u(y);
INSERT INTO t VALUES(1, 'one'), (2, 'two'), (3, 'three');
-- @prepare s: SELECT x, v FROM t ORDER BY x
-- @step s
CREATE TABLE n(z);
CREATE INDEX tv ON t(v);
INSERT INTO u VALUES(1), (2);
UPDATE u SET y = y * 10 WHERE y = 2;
INSERT INTO t VALUES(1, 'dup');
-- @step s
-- @step s
-- @step s
-- @run s
SELECT y FROM u ORDER BY y;

-- scenario: failed-ddl-beside-an-active-reader
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v);
INSERT INTO t VALUES(1, 'a'), (2, 'a'), (3, 'c');
-- @prepare s: SELECT x, v FROM t ORDER BY x
-- @step s
CREATE UNIQUE INDEX tu ON t(v);
-- @step s
-- @reset s
BEGIN;
INSERT INTO t VALUES(4, 'd');
-- @step s
CREATE UNIQUE INDEX tu ON t(v);
-- @step s
-- @step s
-- @step s
-- @step s
COMMIT;
INSERT INTO t VALUES(5, 'a');
-- @run s

-- scenario: rolled-back-and-dormant-trigger-writes-beside-an-active-reader
-- requires: E4
CREATE TABLE t(id INTEGER PRIMARY KEY, v);
CREATE TABLE u(id INTEGER PRIMARY KEY);
INSERT INTO t VALUES(1, 10), (2, 20), (3, 30);
CREATE TRIGGER tb BEFORE INSERT ON t BEGIN UPDATE t SET v = v + 100; END;
CREATE TRIGGER tu AFTER INSERT ON u WHEN new.id < 0 BEGIN UPDATE t SET v = v + 1000; END;
-- @prepare s: SELECT id, v FROM t ORDER BY id
-- @step s
INSERT INTO t VALUES(1, 90);
-- @step s
INSERT INTO u VALUES(1);
-- @step s
-- @step s
-- @run s

-- scenario: temp-table-writes-beside-a-main-reader
-- requires: E2
CREATE TABLE t(id INTEGER PRIMARY KEY, v);
CREATE TEMP TABLE t(id INTEGER PRIMARY KEY, v);
INSERT INTO main.t VALUES(1, 10), (2, 20), (3, 30);
-- @prepare s: SELECT id, v FROM main.t ORDER BY id
-- @step s
INSERT INTO temp.t VALUES(4, 40);
-- @step s
UPDATE temp.t SET v = v + 1;
-- @step s
-- @step s
SELECT id, v FROM t ORDER BY id;

-- scenario: interleaved-readers
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY);
CREATE TABLE u(y TEXT PRIMARY KEY);
INSERT INTO t VALUES(1), (2);
INSERT INTO u VALUES('a'), ('b'), ('c');
-- @prepare s: SELECT x FROM t ORDER BY x
-- @prepare r: SELECT y FROM u ORDER BY y
-- @prepare q: SELECT count(*) FROM u ORDER BY 1
-- @step s
-- @step r
-- @step q
-- @step s
-- @step r
-- @step q
-- @step s
-- @step r
-- @step r
-- @step s

-- scenario: parameters
-- requires: E2
-- @prepare p: SELECT ?1, ?3, :a, @b, $c, ?, :a
-- @params p :a @b $c :nosuch ?1 ?3 ?2
-- @step p
-- @bind p 1 7
-- @step p
-- @bind p 1 7
-- @reset p
-- @bind p 1 7
-- @bind p 3 'x'
-- @bind p 4 2.5
-- @bind p 5 x'00ff'
-- @bind p 6 NULL
-- @bind p 7 -9223372036854775808
-- @bind p 8 1
-- @bind p 0 1
-- @step p
-- @step p
-- @step p
-- @reset p
-- @clear p
-- @step p
-- @prepare n: SELECT 1
-- @params n :a
-- @bind n 1 1
-- @prepare i: INSERT INTO t VALUES(:k, :v)
CREATE TABLE t(k INTEGER PRIMARY KEY, v); INSERT INTO t VALUES(0, 'zero'); -- two statements and a comment
-- @prepare i2: INSERT INTO t VALUES(:k, :v)
-- @bind i2 1 10
-- @bind i2 2 'ten'
-- @step i2
-- @reset i2
-- @bind i2 1 11
-- @step i2
-- @prepare sel: SELECT k, v FROM t ORDER BY k
-- @run sel
