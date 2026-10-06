-- page_size assignment before allocation, independent main/temp geometry.
PRAGMA page_size(1024);
PRAGMA page_size;
PRAGMA temp.page_size=8192;
PRAGMA temp.page_size;
PRAGMA page_size=3000;
PRAGMA page_size;
PRAGMA page_size='0x200';
PRAGMA page_size;
CREATE TABLE t(a);
CREATE TEMP TABLE tt(a);
PRAGMA page_size=65536;
PRAGMA temp.page_size(512);
PRAGMA page_size;
PRAGMA temp.page_size;
INSERT INTO t VALUES(1);
SELECT * FROM t;
