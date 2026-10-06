-- empty-in-list-not-constant: differential regression against SQLite 3.45.1.
CREATE TABLE t(c INT);
INSERT INTO t VALUES (-9223372036854775808);
SELECT count(*) FROM t WHERE abs(c) IN ();
SELECT count(*) FROM t WHERE abs(c) NOT IN ();
SELECT x'' IS (1 IN ()), 5 IS NOT (1 NOT IN ());

SELECT absent IN (),absent NOT IN ();
SELECT abs(-9223372036854775808) IN (),abs(-9223372036854775808) NOT IN ();
SELECT NULL IN (),NULL NOT IN ();
SELECT 0 IS (1 IN ()),NULL IS (1 IN ()),5 IS (1 NOT IN ()),0 IS NOT (1 NOT IN ());
SELECT 'abc' IS (1 IN ()),X'' IS (1 IN ()),5 IS NOT (1 NOT IN ());
CREATE TABLE bools(false,true);
INSERT INTO bools VALUES(7,8);
SELECT 1 IN (),1 NOT IN (),7 IS (1 IN ()),8 IS (1 NOT IN ()) FROM bools;
SELECT count(*) FROM t WHERE abs(c) IN ();
SELECT count(*) FROM t WHERE missing_function(c) NOT IN ();
SELECT X'' IS ((1 IN ()) COLLATE NOCASE),5 IS ((1 NOT IN ()) COLLATE BINARY);
SELECT 1 ORDER BY (1 AND (2 IN ()));
SELECT 1 GROUP BY (1 AND (2 IN ()));
SELECT X'' IS (1 AND (2 IN ())),5 IS (1 AND (2 NOT IN ()));
