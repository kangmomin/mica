CREATE TABLE acct(id INTEGER PRIMARY KEY, owner TEXT NOT NULL, balance INTEGER NOT NULL DEFAULT 0);
CREATE TABLE audit(seq INTEGER PRIMARY KEY, what TEXT, acct INTEGER, old_bal INTEGER, new_bal INTEGER);
CREATE TRIGGER acct_ins AFTER INSERT ON acct BEGIN
  INSERT INTO audit(what, acct, new_bal) VALUES ('open', NEW.id, NEW.balance);
END;
CREATE TRIGGER acct_upd AFTER UPDATE OF balance ON acct WHEN NEW.balance <> OLD.balance BEGIN
  INSERT INTO audit(what, acct, old_bal, new_bal) VALUES ('move', NEW.id, OLD.balance, NEW.balance);
END;
CREATE TRIGGER acct_del BEFORE DELETE ON acct BEGIN
  SELECT RAISE(ABORT, 'account not empty') WHERE OLD.balance <> 0;
  INSERT INTO audit(what, acct, old_bal) VALUES ('close', OLD.id, OLD.balance);
END;
CREATE TRIGGER acct_neg BEFORE UPDATE ON acct WHEN NEW.balance < 0 BEGIN
  SELECT RAISE(FAIL, 'overdraft');
END;
INSERT INTO acct(owner, balance) VALUES ('ann', 100), ('ben', 0), ('cyd', 25);
UPDATE acct SET balance = balance - 30 WHERE owner = 'ann';
UPDATE acct SET owner = upper(owner);
UPDATE acct SET balance = balance - 50;
SELECT * FROM acct ORDER BY id;
DELETE FROM acct WHERE id = 1;
DELETE FROM acct WHERE id = 2;
SELECT * FROM audit ORDER BY seq;
SELECT type, name, tbl_name FROM sqlite_schema WHERE type = 'trigger' ORDER BY name;
CREATE TRIGGER acct_ins AFTER INSERT ON acct BEGIN SELECT 1; END;
CREATE TRIGGER IF NOT EXISTS acct_ins AFTER INSERT ON acct BEGIN SELECT 1; END;
CREATE TABLE quiet(v);
CREATE TRIGGER quiet_ign BEFORE INSERT ON quiet WHEN NEW.v IS NULL BEGIN SELECT RAISE(IGNORE); END;
INSERT INTO quiet VALUES (1), (NULL), (3);
SELECT changes();
SELECT * FROM quiet ORDER BY rowid;
CREATE VIEW owners AS SELECT id, owner FROM acct;
CREATE TRIGGER owners_ins INSTEAD OF INSERT ON owners BEGIN
  INSERT INTO acct(owner, balance) VALUES (NEW.owner, 1);
END;
INSERT INTO owners(owner) VALUES ('dan');
SELECT * FROM acct ORDER BY id;
BEGIN;
INSERT INTO acct(owner) VALUES ('eve');
CREATE TRIGGER rb BEFORE INSERT ON quiet BEGIN SELECT RAISE(ROLLBACK, 'stop'); END;
INSERT INTO quiet VALUES (9);
SELECT count(*) FROM acct;
DROP TRIGGER IF EXISTS rb;
DROP TRIGGER acct_neg;
DROP TRIGGER acct_neg;
DROP TABLE acct;
SELECT name FROM sqlite_schema WHERE type = 'trigger' ORDER BY name;
