#!/usr/bin/env python3
"""O2-created stored-schema datetime acceptance cases (plan §3b)."""
import argparse
import importlib.util
from pathlib import Path
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('difftest', ROOT / 'scripts/difftest.py')
diff = importlib.util.module_from_spec(spec)
spec.loader.exec_module(diff)


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--mica', type=Path, required=True)
    p.add_argument('--o2', type=Path, default=ROOT / '.oracles/build/sqlite3')
    args = p.parse_args()
    parent = ROOT / 'target/datetime-tmp'
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='schema-', dir=parent) as tmp:
        work = Path(tmp)
        seed = work / 'seed.db'
        copies = [work / 'mica.db', work / 'o2.db']
        cases = 0

        def create(base, replacement, name='t'):
            seed.unlink(missing_ok=True)
            sql = (base + '\n.dbconfig defensive off\nPRAGMA writable_schema=ON;\n'
                   + "UPDATE sqlite_schema SET sql='" + replacement.replace("'", "''")
                   + "' WHERE name='" + name + "';\nPRAGMA writable_schema=OFF; PRAGMA schema_version=42;\n")
            out, err, code = diff.run(args.o2, seed, sql)
            assert not err and code == 0, (sql, out, err)
            for path in copies:
                path.unlink(missing_ok=True)
                shutil.copyfile(seed, path)

        def check(label, sql, error=None):
            nonlocal cases
            mo, me, mc = diff.run(args.mica, copies[0], sql)
            oo, oe, oc = diff.run(args.o2, copies[1], sql)
            assert diff.same_rows(mo,oo) is None and me == oe and mc == oc, (label,mo,me,mc,oo,oe,oc)
            if error:
                assert any(error in e for e in oe), (label,oe)
            else:
                assert not oe and oc == 0, (label,oe)
            cases += 1
            print('stored schema:', label, 'passed')

        create('CREATE TABLE t(x);', 'CREATE TABLE t(x DEFAULT (date(?)))')
        check('MAIN parameter default becomes NULL', 'INSERT INTO t DEFAULT VALUES; SELECT x FROM t; PRAGMA integrity_check;')
        create("CREATE TABLE t(x); INSERT INTO t VALUES(1);", "CREATE TABLE t(x,y DEFAULT (date('2000-01-01')))")
        check('missing physical field stays NULL; inserted row evaluates default', 'SELECT * FROM t; INSERT INTO t(x) VALUES(2); SELECT * FROM t ORDER BY x; PRAGMA integrity_check;')

        for context, template in [('index expressions', 'CREATE INDEX i ON t({})'), ('partial index WHERE clauses','CREATE INDEX i ON t(x) WHERE {}')]:
            for expr, detail in [
                ('unknown(x)', None),
                ('timediff(x)', 'wrong number of arguments to function timediff()'),
                ('abs(x,x)', 'wrong number of arguments to function abs()'),
                ('unknown(timediff(x))','wrong number of arguments to function timediff()'),
                ('"CURRENT_TIMESTAMP"(x)', 'wrong number of arguments to function CURRENT_TIMESTAMP()'),
                ('CURRENT_TIMESTAMP', 'non-deterministic functions prohibited in '+context),
                ('unknown(CURRENT_TIMESTAMP)', 'non-deterministic functions prohibited in '+context),
                ('0 AND timediff(x)', None),
                ('0 AND CURRENT_TIMESTAMP', None),
            ]:
                create('CREATE TABLE t(x); CREATE INDEX i ON t(x);', template.format(expr), 'i')
                check(context+' '+expr, 'SELECT count(*) FROM t NOT INDEXED; SELECT name FROM sqlite_schema ORDER BY name;', 'malformed database schema (i) - '+detail if detail else None)

        # Generated columns remain read-only/opaque as before, but their schema
        # purity restriction and integrity-time evaluation are date-aware.
        create('CREATE TABLE t(x,y);', 'CREATE TABLE t(x,y AS (CURRENT_TIMESTAMP))')
        check('generated CURRENT is malformed', 'SELECT * FROM t;', 'non-deterministic functions prohibited in generated columns')
        create("CREATE TABLE t(x,y); INSERT INTO t VALUES('now',NULL);", 'CREATE TABLE t(x,y AS (date(x)) NOT NULL)')
        check('generated date runtime impurity in integrity', 'PRAGMA integrity_check;', 'non-deterministic use of date() in a generated column')
        create("CREATE TABLE t(x); INSERT INTO t VALUES('now');", 'CREATE TABLE t(x CHECK(date(x) IS NOT NULL))')
        check('CHECK runtime impurity in integrity', 'PRAGMA integrity_check;', 'non-deterministic use of date() in a CHECK constraint')
        # TEMP schemas do not survive reopening, so pin O2's live-schema error;
        # the matching engine unit test calls schema_table_definition in TEMP.
        sql = ('CREATE TEMP TABLE t(x);\n.dbconfig defensive off\nPRAGMA writable_schema=ON;\n'
               "UPDATE sqlite_temp_schema SET sql='CREATE TABLE t(x DEFAULT (date(?)))' WHERE name='t';\n"
               'PRAGMA writable_schema=OFF; PRAGMA temp.schema_version=42; SELECT * FROM t;\n')
        _, err, code = diff.run(args.o2, ':memory:', sql)
        assert code == 1 and any('malformed database schema (t) - default value of column [x] is not constant' in e for e in err), err
        print(f'PASS: {cases} stored-schema comparisons and O2 TEMP default control')


if __name__ == '__main__':
    main()
