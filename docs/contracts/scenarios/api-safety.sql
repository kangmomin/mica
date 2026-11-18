-- T0c suite (3), part 3: API-action safety scenarios (interleavings with unspecified results).
--
-- SQLite leaves undefined what a statement reads once the table it is reading is changed by
-- another statement of the connection, or after a ROLLBACK of such changes
-- (https://sqlite.org/isolation.html). An active execution is also expired at once by a write of
-- the temp schema cookie or of a temp header field (a temp schema change, or a DROP INDEX of a temp
-- index or a DROP TABLE of a table with temp triggers that writes it and then fails with LOCKED),
-- by the rollback of a transaction in which a statement wrote a schema cookie (a schema change, or
-- a DROP INDEX -- or DROP TABLE of a table with triggers -- that writes the cookie before its lock
-- check and fails with LOCKED; in autocommit mode that statement's own rollback), and by clearing
-- its own LIKE/GLOB pattern parameter; it then aborts if it opens a b-tree cursor later
-- (sqlite3.c:96856; a ROLLBACK also aborts readers that still hold one, sqlite3.c:179581-179610),
-- i.e. depending on its plan (O2 aborts a correlated-subquery reader under V0 but not under
-- V2-V5, whose helper CREATE INDEX turns the expiry advisory). Whether the
-- rest of an execution sees bindings cleared meanwhile depends on the plan as well. Binding after
-- a step that returned an error, before a reset, is an API misuse (sqlite3.h:4661-4664) whose
-- result depends on SQLite's internal expiry state (OK or MISUSE for the same transcript).
-- Only these outcomes are masked:
--   "-- @step? <name> [abort-ok] [positional] [const=C]"
--                     one step of the statement's current execution
--   "-- @drain? <name> [abort-ok] [positional] [const=C]"
--   (flags are separated by spaces or tabs only; any other whitespace is rejected statically)
--                     steps the current execution until it ends (at most 100000 steps)
--   "-- @bind? <name> <i> <lit>"
--                     bind, directly after a compared @step of the statement that returned an
--                     error: OK, MISUSE, or RANGE when i is outside 1..parameter_count; the
--                     statement is then reset and parameter i bound again with a compared @bind
--                     that returns OK if i is in 1..parameter_count (or all cleared), or it is
--                     finalized, before any SQL line and before any directive on this statement
--                     other than @params (directives on other statements may come between)
-- A masked step never starts a new execution: on a statement whose execution has already ended
-- (DONE, an error, reset) it does nothing, so every new execution (@step after the end, @run) is
-- compared exactly. A masked step must follow a compared @step that started the execution, and
-- until a @drain? (or @reset/@run/@finalize) ends the masking, the statement gets no other
-- directive and the scenario runs no DROP (activity is unspecified meanwhile).
-- A masked step must not panic and its outcome must be one of:
--   ROW    with provenance: after every action of the scenario the query is run afresh, on a
--          separate connection that replays the scenario up to that action (never on the compared
--          one), with the statement's bindings at that time; only fresh runs since the execution
--          started (the state at its start included) count. Some such fresh row has the same
--          values in every column outside C (no phantom, torn or garbage rows), and the columns in
--          C -- 0-based result columns that are uncorrelated scalar subqueries, computed once per
--          execution, of a result list without * or t.* (whose expansion the text does not show) --
--          equal those of the execution's first row (an uncorrelated subquery "is
--          evaluated only once and the result reused as necessary", lang_expr.html): O2 returns
--          (2,21,60) after v = v + 1, where (2,21) is a fresh row's x and v and 60 the sum at the
--          start, while a torn (2,31,60) or a recomputed (2,21,63) is rejected. The runner prepares
--          each C item alone, verbatim (SELECT <item>, outside its query), against the schema O2
--          compiled the statement with (at its @prepare, and again when a compared @run or @step
--          re-prepares it): one that names its outer query fails there and the step is
--          INVALID-CONST, a defect of the scenario. A C item writes no double-quoted token and no
--          bare true or false (alone, SQLite reads such a name that nothing resolves as a string
--          or a boolean): it quotes names with backticks or brackets and writes those values as
--          'x', 1 or 0, else the step is INVALID-CONST. So is every masked step of a statement of
--          more than 8 result columns (the provenance compares at most 8). With "positional"
--          the fresh row is also at the same position of its run (the number of rows this
--          execution returned before), for readers whose order the change cannot disturb;
--   DONE   (with "positional" only after as many rows as some such fresh run returned);
--   ERR(step, c) where such a fresh run ended with code c (error provenance: the query's own
--          evaluation errors, e.g. abs() overflow on a changed value);
--   ERR(step, 4 ABORT) only with "abort-ok", on an execution that is eligible: it was running when
--          an abort cause executed and nothing executed since (no SQL line -- a failed prepare
--          included -- and no @run or compared @step of any statement; masked steps and other
--          directives do not count). An execution that a masked step ended under one variant may
--          still run under another (V2-V5 can keep a reader O2 aborted under V0), so it counts as
--          running until its masking ends (@drain?, @reset, @run, @finalize). An abort cause is an
--          action after which O2 can stop a running
--          execution with SQLITE_ABORT: one that made O2 expire every prepared statement at once --
--          a temp header cookie write (temp DDL that changed the temp schema, a temp user_version
--          or schema_version write, even of the same value, a DROP of a temp index or of a table
--          with temp triggers that wrote the temp cookie and then failed with LOCKED) or the
--          rollback of a transaction in which a statement wrote a schema cookie (ROLLBACK, an OR
--          ROLLBACK conflict, RAISE(ROLLBACK), the own rollback of an autocommit statement that
--          failed after writing it; a DROP that wrote the cookie and failed with LOCKED counts
--          though it changed nothing). A no-op IF [NOT] EXISTS, a statement that failed or was
--          skipped before writing a cookie, a header write O2 ignores, the rollback of a
--          transaction in which no statement wrote a schema cookie and an explicit CREATE INDEX
--          (its expiry lets running statements finish) are no cause. A clear_bindings that expires
--          its running execution (a LIKE/GLOB pattern parameter) makes that execution eligible, also
--          when a CREATE INDEX expired it before: the clear's expiry is immediate (sqlite3.c:89992).
--          The compared variants cannot see what an action did, so their masked verdict trusts the
--          flag; the label run reads it from O2's own expiry state (scenrun.c abort_cause) and reports
--          "abort-ok without an executed abort cause right before it" (a defect of the scenario)
--          for every abort-ok on a running execution that was not earned, whether or not O2's own
--          execution is still active. scripts/check-scenarios.py
--          approximates the rule statically (it takes a ROLLBACK/OR ROLLBACK after DDL in the
--          transaction, a temp object change or a clear as a cause, and no @run/@step as one).
-- The provenance sets are recorded on O2. Everything else (steps before the conflicting change,
-- the changes themselves, COMMIT/ROLLBACK, later queries, re-runs of the same statements, PRAGMA
-- integrity_check, the connection counters and is_autocommit after every action) is compared with
-- O2 exactly as in api.sql, and must be identical under all variants V0-V7. Each scenario reads
-- through a table cursor (rowid order), through an index cursor where it applies, and through a
-- materialized sorter (ORDER BY on an expression). Directives, labels and the remaining rules as
-- in api.sql.

-- scenario: writes-to-the-table-being-read
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v TEXT);
CREATE INDEX tv ON t(v);
INSERT INTO t VALUES(1, 'a'), (2, 'b'), (3, 'c'), (4, 'd'), (5, 'e');
-- @prepare c: SELECT x, v FROM t ORDER BY x
-- @prepare i: SELECT v, x FROM t ORDER BY v
-- @prepare m: SELECT x, v FROM t ORDER BY v || ''
-- @step c
-- @step i
-- @step m
INSERT INTO t VALUES(6, 'f'), (0, 'z');
UPDATE t SET v = upper(v) WHERE x % 2 = 0;
DELETE FROM t WHERE x = 3;
UPDATE t SET x = x + 100 WHERE x = 5;
-- @step? c
-- @step? i
-- @step? m
DELETE FROM t WHERE x > 100;
-- @drain? c
-- @drain? i
-- @drain? m
SELECT x, v FROM t ORDER BY x;
PRAGMA integrity_check;
-- @run c
-- @run i
-- @step c
-- @step i
DELETE FROM t;
-- @drain? c
-- @drain? i
SELECT count(*) FROM t;
INSERT INTO t VALUES(7, 'g');
-- @run c
PRAGMA integrity_check;

-- scenario: rollback-and-commit-of-writes-to-the-table-being-read
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v);
CREATE INDEX tv ON t(v);
INSERT INTO t VALUES(1, 'a'), (2, 'b'), (3, 'c');
BEGIN;
INSERT INTO t VALUES(4, 'd');
DELETE FROM t WHERE x = 1;
-- @prepare c: SELECT x, v FROM t ORDER BY x
-- @prepare m: SELECT x, v FROM t ORDER BY v || ''
-- @step c
-- @step m
ROLLBACK;
-- @drain? c
-- @drain? m
SELECT x, v FROM t ORDER BY x;
BEGIN;
-- @step c
-- @step m
UPDATE t SET v = v || '!';
INSERT INTO t VALUES(9, 'i');
COMMIT;
-- @drain? c
-- @drain? m
SELECT x, v FROM t ORDER BY x;
-- @run c
-- @run m
PRAGMA integrity_check;

-- scenario: rollback-of-schema-change-with-active-readers
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v);
CREATE TABLE w(y);
CREATE TABLE o(q INTEGER PRIMARY KEY);
INSERT INTO t VALUES(1, 'a'), (2, 'b'), (3, 'c');
INSERT INTO w VALUES(10), (20);
INSERT INTO o VALUES(5), (6), (7);
BEGIN;
CREATE TABLE n(z);
INSERT INTO n VALUES(1);
CREATE INDEX tv ON t(v);
INSERT INTO w VALUES(30);
-- @prepare c: SELECT x, v FROM t ORDER BY x
-- @prepare m: SELECT y FROM w ORDER BY y + 0
-- @prepare r: SELECT q FROM o ORDER BY q
-- @step c
-- @step m
-- @step r
ROLLBACK;
-- @drain? c abort-ok positional
-- @drain? m abort-ok positional
-- @drain? r abort-ok positional
SELECT z FROM n;
SELECT x, v FROM t ORDER BY x;
SELECT y FROM w ORDER BY y;
SELECT q FROM o ORDER BY q;
CREATE INDEX tv ON t(v);
CREATE TABLE n(z);
-- @run c
-- @run m
-- @run r
PRAGMA integrity_check;

-- scenario: rollback-of-schema-change-with-reader-opened-before
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY);
INSERT INTO t VALUES(1), (2), (3), (4);
-- @prepare c: SELECT x FROM t ORDER BY x
-- @step c
BEGIN;
DROP TABLE t;
-- @step c
CREATE TABLE u(y);
INSERT INTO t VALUES(5);
ROLLBACK;
-- @drain? c abort-ok positional
SELECT y FROM u;
SELECT x FROM t ORDER BY x;
-- @run c
PRAGMA integrity_check;

-- scenario: evaluation-error-after-a-change-to-the-table-being-read
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v);
INSERT INTO t VALUES(1, 1), (2, 2), (3, 3);
-- @prepare c: SELECT x, abs(v) FROM t ORDER BY x
-- @prepare m: SELECT x, abs(v) FROM t ORDER BY v + 0
-- @step c
-- @step m
UPDATE t SET v = -9223372036854775808 WHERE x = 2;
-- @drain? c positional
-- @drain? m positional
-- @run c
-- @run m
UPDATE t SET v = -2 WHERE x = 2;
-- @run c
-- @run m
PRAGMA integrity_check;

-- scenario: cached-subquery-reader-after-a-change
-- requires: E3
CREATE TABLE t(x INTEGER PRIMARY KEY, v);
INSERT INTO t VALUES(1, 10), (2, 20), (3, 30);
-- @prepare s: SELECT x, v, (SELECT sum(v) FROM t) FROM t ORDER BY x
-- @prepare m: SELECT x, v, (SELECT sum(v) FROM t) FROM t ORDER BY v + 0
-- @step s
-- @step m
UPDATE t SET v = v + 1;
-- @step? s const=2 positional
-- @drain? s const=2 positional
-- @drain? m const=2 positional
-- @run s
-- @run m
PRAGMA integrity_check;

-- scenario: temp-schema-change-beside-active-readers
-- requires: E3
CREATE TABLE t(x INTEGER PRIMARY KEY);
CREATE TABLE u(k INTEGER PRIMARY KEY, w);
INSERT INTO t VALUES(1), (2), (3);
INSERT INTO u VALUES(1, 'a'), (2, 'b'), (3, 'c');
-- @prepare c: SELECT x, (SELECT w FROM u WHERE u.k = t.x) FROM t ORDER BY x
-- @prepare s: SELECT x FROM t ORDER BY x
-- @prepare m: SELECT x FROM t ORDER BY -x
-- @step c
-- @step s
-- @step m
CREATE TEMP TABLE z(a);
-- @drain? c abort-ok positional
-- @drain? s abort-ok positional
-- @drain? m abort-ok positional
-- @step c
-- @step s
PRAGMA temp.user_version = 3;
-- @drain? c abort-ok positional
-- @drain? s abort-ok positional
-- @run c
-- @run s
-- @run m
PRAGMA integrity_check;

-- scenario: clear-bindings-during-an-execution
-- requires: E2
CREATE TABLE t(x INTEGER PRIMARY KEY, v TEXT);
INSERT INTO t VALUES(1, 'a'), (2, 'b'), (3, 'c');
-- @prepare s: SELECT x, ?1 FROM t ORDER BY x
-- @prepare l: SELECT x, v FROM t WHERE v LIKE ?1 ORDER BY x
-- @bind s 1 42
-- @bind l 1 '%'
-- @step s
-- @step l
-- @clear s
-- @clear l
-- @drain? s positional
-- @drain? l abort-ok
-- @step s
-- @step l
-- @reset l
-- @bind l 1 'b%'
-- @run l
-- @run s

-- scenario: bind-after-a-failed-step
-- requires: E2
CREATE TABLE b(x INTEGER PRIMARY KEY, v TEXT);
CREATE VIEW w AS SELECT * FROM b;
CREATE TEMP TABLE n(x INTEGER PRIMARY KEY);
INSERT INTO b VALUES(1, 'a');
INSERT INTO n VALUES(1);
-- @prepare m: SELECT x, ?1 FROM b ORDER BY x
-- @prepare e: SELECT x FROM b WHERE v LIKE ?1 ESCAPE ?2 ORDER BY x
-- @prepare h: SELECT x, ?33 FROM b WHERE v LIKE ?32 ORDER BY x
-- @prepare p: PRAGMA table_info(w)
-- @prepare q: SELECT x, ?1 FROM n ORDER BY x
-- @bind m 1 1
-- @bind e 1 'a'
-- @bind e 2 '!'
-- @bind h 32 'a'
-- @bind q 1 1
-- @run m
-- @run e
-- @run h
-- @run p
-- @run q
-- @reset h
-- @bind h 33 'y'
DROP TABLE b;
-- @step m
-- @bind? m 1 2
-- @reset m
-- @bind m 1 2
-- @step e
-- @bind? e 1 'b'
-- @reset e
-- @bind e 1 'b'
-- @step h
-- @bind? h 33 'z'
-- @reset h
-- @bind h 33 'z'
-- @step p
-- @bind? p 1 1
-- @reset p
-- @bind p 1 1
DROP TABLE n;
-- @step q
-- @bind? q 1 2
-- @reset q
-- @bind q 1 2
CREATE TABLE b(x INTEGER PRIMARY KEY, v TEXT);
CREATE TEMP TABLE n(x INTEGER PRIMARY KEY);
INSERT INTO b VALUES(2, 'b'), (3, 'a');
INSERT INTO n VALUES(4);
-- @step m
-- @step e
-- @step h
-- @step p
-- @step q
