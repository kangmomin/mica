-- sqlite3OpenTempDatabase adopts db->nextPagesize on first TEMP use.
PRAGMA page_size=1024;
CREATE TABLE t(a);
PRAGMA temp.page_size;
PRAGMA page_size=8192;
PRAGMA temp.page_size;
PRAGMA temp.page_size=2048;
CREATE TEMP TABLE tt(a);
PRAGMA page_size=512;
PRAGMA page_size;
PRAGMA temp.page_size;
INSERT INTO t VALUES(1);
INSERT INTO tt VALUES(2);
SELECT * FROM t;
SELECT * FROM tt;
