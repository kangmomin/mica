#!/usr/bin/env python3
"""CR1 fractional-second differential regressions, using only pinned O2.

O2 command for every expected row: TZ=<zone> <o2> -batch -cmd '.mode quote'
    :memory: < generated SQL (the failing statement is printed on disagreement).
Run: python3 tests/datetime_fraction_matrix.py --mica target/release/mica --o2 <o2>
"""
import argparse
import importlib.util
import itertools
import os
from pathlib import Path
import subprocess
import sys

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('difftest', ROOT / 'scripts/difftest.py')
diff = importlib.util.module_from_spec(spec)
spec.loader.exec_module(diff)


def literal(text):
    return "'" + text.replace("'", "''") + "'"


def queries():
    tails = [(), *[(m,) for m in [
        'subsec', 'subsecond', 'localtime', 'utc', 'auto', 'unixepoch', 'julianday',
        'start of day', 'start of month', 'start of year', 'weekday 0', 'weekday 6',
        '+00:00', '-00:00', '+0000-00-00', '-0000-00-00',
        *[s + '1 ' + u for s in '+-' for u in
          ['second', 'minute', 'hour', 'day', 'month', 'year']],
    ]], ('subsec', 'localtime'), ('localtime', 'subsec'), ('utc', 'subsec')]
    for n in range(15, 401):
        fractions = ['9' * n]
        if n in (15, 16, 17, 306, 307, 308, 309, 310, 311, 399, 400):
            fractions += ['0' * n, '1' + '0' * (n - 1), '0' * (n - 1) + '1',
                          ('1234567890' * ((n + 9) // 10))[:n]]
        for fraction in fractions:
            hms = '00:00:00.' + fraction
            inputs = [(literal(v), ()) for v in [
                hms, '2000-01-01 ' + hms, '2000-01-01T' + hms,
                '-0001-01-01 ' + hms, '2000-01-01 ' + hms + 'Z',
                hms + '+01:30', '2000-01-01 ' + hms + '-01:30',
                '24:59:59.' + fraction,
            ]]
            inputs += [("X'" + hms.encode().hex() + "'", ()),
                       ('2451544.' + fraction, ()),
                       (literal('2451544.' + fraction), ())]
            inputs += [(literal('2000-01-01'), (s + prefix + hms,))
                       for s in '+-' for prefix in ('', '0000-00-00 ')]
            # Unsigned HH:MM:SS is also a time modifier in date.c.
            inputs.append((literal('2000-01-01'), (hms,)))
            for value, modifiers in inputs:
                for tail in tails:
                    args = 'v' + ''.join(',' + literal(m) for m in modifiers + tail)
                    calls = [f'{f}({args})' for f in
                             ['date', 'time', 'datetime', 'julianday', 'unixepoch']]
                    calls += [f"strftime('%F %T %f %s',{args})"]
                    yield 'SELECT ' + ','.join(calls) + f' FROM (SELECT {value} AS v);'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--mica', type=Path, required=True)
    parser.add_argument('--o2', type=Path, default=ROOT / '.oracles/build/sqlite3')
    args = parser.parse_args()
    total = 0
    for zone in ('UTC', 'America/New_York'):
        env = dict(os.environ, TZ=zone)
        env.pop('TZDIR', None)
        source = iter(queries())
        count = 0
        while batch := list(itertools.islice(source, 512)):
            sql = ('\n'.join(batch) + '\n').encode()
            results = [subprocess.run([str(exe), '-batch', '-cmd', '.mode quote', ':memory:'],
                                     input=sql, capture_output=True, env=env, timeout=120)
                       for exe in (args.mica, args.o2)]
            mica, o2 = results
            assert mica.returncode == o2.returncode == 0, (zone, mica.stderr, o2.stderr)
            assert mica.stderr == o2.stderr == b'', (zone, mica.stderr, o2.stderr)
            mr, ore = mica.stdout.decode().splitlines(), o2.stdout.decode().splitlines()
            assert len(mr) == len(ore) == len(batch), (zone, len(mr), len(ore))
            for statement, m, o in zip(batch, mr, ore):
                assert diff.same_rows([m], [o]) is None, (zone, statement, m, o)
            count += len(batch)
        total += count
        print(f'fraction matrix: {zone}: {count} rows passed', flush=True)
    print(f'fraction matrix: {total} rows, zero differences')


if __name__ == '__main__':
    main()
