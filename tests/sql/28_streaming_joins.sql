CREATE TABLE chain(id INTEGER PRIMARY KEY, next INTEGER);
INSERT INTO chain VALUES(1,2),(2,3),(3,4),(4,5),(5,6),(6,7),(7,8),(8,9),(9,10),(10,1);
SELECT a.id,b.id,c.id,d.id,e.id,f.id,g.id,h.id
FROM chain h,chain f,chain d,chain b,chain g,chain e,chain c,chain a
WHERE a.id=1 AND b.id=a.next AND c.id=b.next AND d.id=c.next
AND e.id=d.next AND f.id=e.next AND g.id=f.next AND h.id=g.next;
SELECT a.id FROM chain a,chain b,chain c,chain d,chain e,chain f,chain g,chain h LIMIT 1;
SELECT a.id,(SELECT b.next FROM chain b WHERE b.id=a.id) FROM chain a WHERE a.id<3 ORDER BY a.id;
CREATE TABLE lhs(k INTEGER, v TEXT);
CREATE TABLE rhs(k INTEGER, v TEXT);
INSERT INTO lhs VALUES(1,'a'),(2,'b'),(3,'c');
INSERT INTO rhs VALUES(1,'x'),(1,'y'),(2,'z');
SELECT l.k,r.v FROM lhs l LEFT JOIN rhs r ON l.k=r.k WHERE r.v='z' ORDER BY l.k,r.v;
SELECT l.k,r.v FROM lhs l LEFT JOIN rhs r ON l.k=r.k AND r.v='z' ORDER BY l.k,r.v;
SELECT l.k,r.v FROM lhs l LEFT JOIN rhs r ON l.k=r.k WHERE r.v IS NULL ORDER BY l.k;
SELECT l.k,r.v FROM lhs l LEFT JOIN rhs r ON l.k=r.k AND l.k=2 ORDER BY l.k,r.v;
SELECT l.k,r.v FROM lhs l LEFT JOIN rhs r ON l.k=r.k
WHERE EXISTS(SELECT 1 FROM chain c WHERE c.id=l.k AND r.v='z') ORDER BY l.k;
SELECT * FROM lhs JOIN rhs USING(k) ORDER BY k,lhs.v,rhs.v;
SELECT lhs.*,rhs.* FROM lhs NATURAL LEFT JOIN rhs ORDER BY lhs.k,rhs.k;
SELECT a.id AS chosen FROM chain a,chain b WHERE chosen=2 AND b.id=a.next;
CREATE INDEX rhs_k ON rhs(k);
SELECT l.k,r.v FROM lhs l, rhs r WHERE r.k=l.k ORDER BY l.k,r.v;
SELECT l.k,r.v FROM lhs l LEFT JOIN rhs r ON r.k=l.k WHERE r.v IS NULL ORDER BY l.k;
SELECT a.id FROM chain a,chain b WHERE a.id=1 OR b.id=1 ORDER BY a.id,b.id;
SELECT a.id FROM (chain a,chain b,chain c,chain d,chain e,chain f,chain g,chain h) LIMIT 1;
SELECT count(*) FROM chain a,chain b,chain c,chain d,chain e,chain f;
SELECT l.k,r.v FROM lhs l LEFT JOIN rhs r ON l.k=r.k AND EXISTS(SELECT 1 FROM chain WHERE id=l.k),chain c WHERE c.id=1 ORDER BY l.k,r.v;
SELECT l.k FROM lhs l JOIN rhs r ON c.id=r.k JOIN chain c ON l.k=c.id ORDER BY l.k,r.v;
CREATE TABLE text_key(k TEXT);
CREATE TABLE number_key(k NUMERIC);
INSERT INTO text_key VALUES('01'),('1'),('1.0'),('x');
INSERT INTO number_key VALUES(1),(2);
CREATE INDEX text_probe ON text_key(k);
SELECT t.k,n.k FROM number_key n CROSS JOIN text_key t WHERE t.k=n.k ORDER BY t.k;
SELECT count(*) FROM lhs,rhs WHERE 0 AND missing_column;
SELECT l.k,r.v FROM lhs l CROSS JOIN rhs r WHERE r.k=1;
SELECT a.id,b.id FROM chain a,chain b WHERE a.id IN(1,2) AND b.id IN(1,2) AND b.next>0;
SELECT a.id,h.id FROM (chain h,chain f,chain d,chain b,chain g,chain e,chain c,chain a)
WHERE a.id=1 AND b.id=a.next AND c.id=b.next AND d.id=c.next
AND e.id=d.next AND f.id=e.next AND g.id=f.next AND h.id=g.next;
