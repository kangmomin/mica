-- Foreign-key clauses are stored and, with PRAGMA foreign_keys off (the default), not enforced.
PRAGMA foreign_keys;
CREATE TABLE parent(id INTEGER PRIMARY KEY, name TEXT UNIQUE);
CREATE TABLE child(
  id INTEGER PRIMARY KEY,
  pid INTEGER REFERENCES parent(id) ON DELETE CASCADE ON UPDATE SET NULL,
  pname TEXT,
  FOREIGN KEY (pname) REFERENCES parent(name) DEFERRABLE INITIALLY DEFERRED
);
CREATE TABLE grandchild(cid INTEGER CONSTRAINT fk_child REFERENCES child MATCH SIMPLE ON DELETE RESTRICT NOT DEFERRABLE);
SELECT name, sql FROM sqlite_schema ORDER BY name;
INSERT INTO parent VALUES(1, 'p1'), (2, 'p2');
INSERT INTO child VALUES(10, 1, 'p1'), (11, 99, 'nobody');
INSERT INTO grandchild VALUES(10), (12345);
DELETE FROM parent WHERE id = 1;
UPDATE parent SET id = 20 WHERE id = 2;
SELECT * FROM parent ORDER BY id;
SELECT * FROM child ORDER BY id;
SELECT * FROM grandchild ORDER BY cid;
DROP TABLE parent;
SELECT name FROM sqlite_schema ORDER BY name;
PRAGMA foreign_keys;
