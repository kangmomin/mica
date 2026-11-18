-- sqlite3CreateForeignKey checks declarations even when enforcement is off.
CREATE TABLE p(x,y);
CREATE TABLE c1(a REFERENCES p(x,y));
CREATE TABLE c2(a REFERENCES "p p"(x,y));
CREATE TABLE c3(a REFERENCES [p](x,y));
CREATE TABLE c4(a,b,FOREIGN KEY(a,b) REFERENCES p(x));
CREATE TABLE c5(a,FOREIGN KEY(a) REFERENCES p(x,y));
CREATE TABLE c6(a,FOREIGN KEY(missing) REFERENCES p(x));
CREATE TABLE c7(a,FOREIGN KEY(a,missing) REFERENCES p);
CREATE TABLE good1(a REFERENCES missing);
CREATE TABLE good2(a,b,FOREIGN KEY(A,b) REFERENCES missing);
CREATE TABLE good3(a,FOREIGN KEY(a,a) REFERENCES p(x,y));
CREATE TEMP TABLE good4(a REFERENCES p(x));
SELECT name FROM sqlite_schema ORDER BY name;
PRAGMA integrity_check;
