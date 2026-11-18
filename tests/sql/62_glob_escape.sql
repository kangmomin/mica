-- glob-escape-accepted: differential regression against SQLite 3.45.1.
SELECT 'a' GLOB 'a' ESCAPE 'x';
SELECT 'abc' NOT GLOB 'b*' ESCAPE 'x';

SELECT 'abc' GLOB 'a*','abc' NOT GLOB 'b*';
SELECT 'abc' GLOB 'a*' ESCAPE NULL WHERE 0;
SELECT CASE WHEN 0 THEN 'abc' GLOB 'a*' ESCAPE '!' ELSE 1 END;
SELECT 'a_b' LIKE 'a!_b' ESCAPE '!';
SELECT 'abc' NOT LIKE 'a!_c' ESCAPE '!';
