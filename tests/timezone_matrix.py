#!/usr/bin/env python3
"""SQLite 3.45.1 date/time host-zone acceptance matrix (plan v6 §§2.4,3).

No Python/system SQLite is used. All reference results come from the supplied O2
shell. Binary TZif fixtures are generated in a temporary directory and removed.
Run from the worktree: python3 tests/timezone_matrix.py --mica target/release/mica
    --o2 /path/to/sqlite-amalgamation-3450100-built/sqlite3
"""
import argparse
import itertools
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
TIMES = [
    '1900-01-01', '1900-02-28 23:59:59', '1900-07-01',
    '1969-12-31 23:59:59.999', '1970-01-01', '1970-01-01 00:00:00.001',
    '1972-06-30 23:59:59', '1972-07-01', '1972-07-01 00:00:01',
    '2000-01-01', '2000-02-29', '2000-07-01', '2001-01-01',
    '2016-12-31 23:59:59', '2017-01-01', '2017-01-01 00:00:26', '2017-01-01 00:00:27',
    '2024-03-10 01:59:59', '2024-03-10 02:00', '2024-03-10 02:30',
    '2024-03-10 06:59:59', '2024-03-10 07:00',
    '2024-04-07 01:45', '2024-04-07 02:30',
    '2024-09-29 02:45', '2024-10-06 02:15',
    '2024-11-03 01:30', '2024-11-03 05:59:59', '2024-11-03 06:00',
    '2038-01-17 23:59:59.999', '2038-01-18', '2038-01-18 00:00:00.001',
    '2038-01-19 03:14:07', '2100-02-28 23:00', '2100-07-01', '2100-12-31',
]

def literal(s):
    return "'" + s.replace("'", "''") + "'"

def queries(times):
    return '\n'.join(
        f"SELECT datetime({literal(t)},'localtime'),datetime({literal(t)},'utc'),"
        f"strftime('%Y-%m-%d %H:%M:%f|%s|%j|%w|%W',{literal(t)},'localtime'),"
        f"datetime({literal(t)},'localtime','localtime'),"
        f"datetime({literal(t)},'subsec','utc'),datetime({literal(t)},'utc','subsec');"
        for t in times) + '\n'


def tzif(version=0, offset=0, leaps=(), types=None, transitions=(), footer='', flags=False):
    types = types or [(offset, False)]
    def block(wide):
        nflags = len(types) if flags else 0
        data = b'TZif' + bytes([version]) + bytes(15)
        data += struct.pack('>6i', nflags, nflags, len(leaps), len(transitions), len(types), 4)
        tfmt = '>q' if wide else '>i'
        data += b''.join(struct.pack(tfmt, t) for t, _ in transitions)
        data += bytes(i for _, i in transitions)
        data += b''.join(struct.pack('>iBB', off, int(dst), 0) for off, dst in types)
        data += b'ABC\0'
        data += b''.join(struct.pack(tfmt, t) + struct.pack('>i', c) for t, c in leaps)
        if flags:
            data += bytes([1]) * (len(types) * 2)
        return data
    return block(False) + (block(True) + b'\n' + footer.encode() + b'\n' if version else b'')


def unreadable_name_or_offset(s):
    m = re.match(r'(?:[A-Za-z]{3,}|<[A-Za-z0-9+\-]{3,}>)', s, re.ASCII)
    if not m:
        return True
    rest = s[m.end():]
    if rest[:1] in ('+', '-'):
        rest = rest[1:].lstrip(' \t\n\v\f\r')
        if rest[:1] in ('+', '-'):
            rest = rest[1:]
    return not rest or rest[0] not in '0123456789'


class Matrix:
    def __init__(self, mica, o2, work):
        self.mica, self.o2, self.work = mica, o2, work
        self.count = 0
        self.cells = 0

    def run(self, shell, db, sql, tz, tzdir):
        env = os.environ.copy()
        for key, value in [('TZ', tz), ('TZDIR', tzdir)]:
            if value is None:
                env.pop(key, None)
            else:
                env[key] = value
        p = subprocess.run([str(shell), '-batch', '-cmd', '.mode quote', str(db)],
                           input=sql.encode(), capture_output=True, env=env, timeout=30)
        return p.stdout, p.stderr, p.returncode

    def check(self, label, tz, tzdir=None, sql=None, unavailable=False):
        sql = queries(TIMES) if sql is None else sql
        for db in (':memory:', self.work / 'matrix.db'):
            mo, me, mr = self.run(self.mica, db, sql, tz, tzdir)
            oo, oe, orc = self.run(self.o2, db, sql, tz, tzdir)
            if unavailable:
                errors = me.decode().splitlines()
                assert mr != 0 and errors and all('local time unavailable' in e for e in errors), (label, mo, me)
                if db == ':memory:':
                    print(f'unsupported {label!r}: Mica local time unavailable; O2 stdout={oo.decode().strip()!r} stderr={oe.decode().strip()!r}', flush=True)
            else:
                if (mo, me, mr) != (oo, oe, orc):
                    mismatch = next(((i, a, b) for i, (a,b) in enumerate(itertools.zip_longest(mo.splitlines(),oo.splitlines())) if a != b), None)
                    raise AssertionError(f'{label}, {db}: row {mismatch!r}; errors Mica {me!r}, O2 {oe!r}; status {mr}/{orc}')
                assert mr == 0 and not me, (label, me)
                self.cells += mo.count(b'\n')
        self.count += 1
        if self.count % 200 == 0:
            print(f'matrix: {self.count} configurations, {self.cells} compared rows', flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--mica', default=str(ROOT / 'target/release/mica'))
    p.add_argument('--o2', default=str(ROOT / '.oracles/build/sqlite3'))
    p.add_argument('--quick', action='store_true', help='development subset; omit for acceptance')
    args = p.parse_args()
    temp_parent = ROOT / 'target' / 'datetime-tmp'
    temp_parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='matrix-', dir=temp_parent) as path:
        work = Path(path)
        matrix = Matrix(Path(args.mica).resolve(), Path(args.o2).resolve(), work)
        # Compare the running clocks without putting now in deterministic SQL suites.
        now_sql = "SELECT julianday('now');"
        before = matrix.run(matrix.o2, ':memory:', now_sql, None, None)[0]
        actual = matrix.run(matrix.mica, ':memory:', now_sql, None, None)[0]
        after = matrix.run(matrix.o2, ':memory:', now_sql, None, None)[0]
        assert float(before) - 1/86400 <= float(actual) <= float(after) + 1/86400
        zones = []
        for root, dirs, files in os.walk('/usr/share/zoneinfo', followlinks=True):
            dirs.sort()
            for name in sorted(files):
                zone = Path(root) / name
                if zone.is_file() and zone.read_bytes().startswith(b'TZif'):
                    zones.append(str(zone.relative_to('/usr/share/zoneinfo')))
        assert zones
        # Some distributions split posix/right into an optional package. Generate
        # the missing trees from this host's installed tzdata, without installing
        # packages or writing outside the worktree.
        for subtree, extra in [('posix', []), ('right', ['-L', '/usr/share/zoneinfo/leapseconds'])]:
            if not any(z.startswith(subtree + '/') for z in zones):
                generated_root = work / subtree
                subprocess.run(['zic', *extra, '-d', str(generated_root), '/usr/share/zoneinfo/tzdata.zi'], check=True)
                added = [str(p) for p in sorted(generated_root.rglob('*')) if p.is_file() and p.read_bytes().startswith(b'TZif')]
                assert added
                zones.extend(added)
                print(f'generated absent {subtree}/ tree: {len(added)} TZif paths', flush=True)
        selected = ['Asia/Seoul', 'America/New_York', 'Australia/Lord_Howe', 'Pacific/Chatham', str(work / 'right/UTC') if (work / 'right/UTC').exists() else 'right/UTC', str(work / 'posix/Asia/Tokyo') if (work / 'posix/Asia/Tokyo').exists() else 'posix/Asia/Tokyo'] if args.quick else zones
        for zone in selected:
            matrix.check(zone, zone)
        print(f'zoneinfo: {len(selected)} TZif paths passed (including symlinks)', flush=True)
        for tz in [None, '', ':', ':Asia/Tokyo', '/usr/share/zoneinfo/Asia/Seoul', '../zoneinfo/Asia/Seoul']:
            matrix.check(f'TZ={tz!r}', tz)
        for tzdir in ['', '/usr/share/zoneinfo', str(work / 'missing')]:
            for tz in ['Asia/Seoul', 'UTC', '']:
                matrix.check(f'TZDIR={tzdir!r},TZ={tz!r}', tz, tzdir)
        (work / 'Universal').write_bytes(tzif(offset=3600))
        matrix.check('custom Universal', '', str(work))
        posix = [
            'UTC0', 'EST5EDT,M3.2.0,M11.1.0', 'ABC0DEF,J60,J300', 'ABC0DEF,60,300',
            'ABC0DEF,M3.5.0,M10.5.0', 'ABC0DEF,M3.2.0/-3:30,M11.1.0/25:30',
            'ABC0DEF,J60/-167,J300/+167:59:59', 'ABC5DEF,0/0,J365/25',
            '<+0330>-3:30', '<A+B>5', 'AEST-10AEDT-11,M10.1.0,M4.1.0/3',
            'ABC5DEF,M3.2.0/2,M3.2.0/3', 'ABC5DEF,M3.2.0,M3.2.0',
            'ABC24:59:59', 'ABC-24', 'ABC0:59:59',
        ]
        for tz in posix:
            matrix.check(tz, tz)
        utc_values = ['UTC','GMT','Z','abc','Nowhere/City','Asia','/etc/passwd','/nonexistent','AB5','<A1>5','<ABC>','ABC+','ABC:5','ABC +5',' ABC5','ÄBC5','5','ABC+x5','ABC+ x','ABC+ - 5','ABC+-+5','ABC+\u00a05','AB5DEF,M3.2.0,M11.1.0']
        for tz in utc_values:
            matrix.check(tz, tz, str(work / 'missing'))
        names = ['ABC','abc','UTC','GMT','Z','AB','<ABC>','<A+B>','<A1>','<AB>','<123>',' ABC','ÄBC','5','Nowhere/City','']
        offsets = ['', '+', '-', '5', '+5', '-5', '++5', '--5', '+-5', '-+5', ':5', ' 5', ' +5', '+ 5', '- 5', '+\t5', '+\n5', '+\v5', '+\f5', '+\r5', '+\u00a05', 'x5', '+x5', '+ x', '+ - 5', '+-+5', '++-5', '+\t-5', '-\t+5', '005', '25', '1:90:90', '5:3:3', '0', '+0', '-0', '000', '24:59:59', ':', '/', ' \t5', '\t5', '+ \t5', '-\n5']
        tails = ['', 'x', 'DEF', 'DEF,M3.2.0,M11.1.0', ',garbage']
        generated = sorted({n+o+t for n,o,t in itertools.product(names, offsets, tails) if unreadable_name_or_offset(n+o+t)})
        assert len(names)*len(offsets)*len(tails) >= 3488
        year_sql = queries([f'2024-{month:02}-15 12:34:56' for month in range(1,13)])
        for tz in generated[:30] if args.quick else generated:
            matrix.check('UTC fallback ' + repr(tz), tz, str(work / 'missing'), year_sql)
        print(f'UTC fallback generator: {len(generated)} selected from {len(names)*len(offsets)*len(tails)} strings', flush=True)
        unsupported = ['ABC25','ABC1:90:90','ABC005','ABC5:3:3','ABC++5','ABC+ 5','ABC+\t5','ABC--5','ABC+-5','ABC-+5','<ABC>++5','ABC5x','abc5x','ABC-5x','ABC5 ','ABC5DE','ABC5:','ABC5:30x','ABC5DEF','ABC5DEF,garbage','ABC5,M3.2.0','EST5EDT,M3.2.0','ABC5DEF,J0,J365','ABC5DEF,M3.2.0,M11.1.0x','ABC5D','ABC5DEF,M13.1.0,M11.1.0','ABC5DEF,M3.0.0,M11.1.0','ABC5DEF,366,0','ABC5DEF,M3.2.0/168,M11.1.0','ABC5DEF,M3.2.0/2:60,M11.1.0']
        sample = "SELECT datetime('2024-01-01 00:30','localtime'),datetime('2024-01-01 05:01','localtime'),datetime('2024-07-01 12:00','localtime');\n"
        for tz in unsupported:
            matrix.check(tz, tz, sql=sample, unavailable=True)
        binary = work / 'generated'
        def check_binary(label, data, times=TIMES, unsupported=False, sql=None):
            binary.write_bytes(data)
            matrix.check(label, str(binary), sql=queries(times) if sql is None else sql, unavailable=unsupported)
        for version in [0, ord('2'), ord('3'), ord('4')]:
            check_binary(f'v{version} first DST', tzif(version, types=[(3600,True),(7200,False)], transitions=[(946684800,0),(978307200,1)], footer='' if version == 0 else 'UTC0', flags=True))
        for version, gap, correction, offset in itertools.product([0,ord('2'),ord('4')], [1,100,2419198,2419199], [1,-1], [0,30,-30]):
            start = 78796800
            end = start + gap
            sql = '\n'.join(f"SELECT datetime({t},'unixepoch','localtime'),strftime('%f',{t},'unixepoch','localtime');" for t in sorted({start-1,start,start+1,end-1,end,end+1}))+'\n'
            check_binary(f'expiration v{version} gap{gap} corr{correction} off{offset}', tzif(version, offset, [(start,correction),(end,correction)]), sql=sql)
        for version in [0,ord('2'),ord('4')]:
            for offset in [0,30,-30]:
                for leaps in [[(1483228800,1)], [(1483228826,27)], [(78796800,-1)], [(78796800,1),(94694401,1)], [(78796800,-1),(94694400,-2)]]:
                    times = sorted({t+d for t,_ in leaps for d in [-1,0,1,60]})
                    sql = '\n'.join(f"SELECT datetime({t},'unixepoch','localtime'),strftime('%f',{t},'unixepoch','localtime');" for t in times)+'\n'
                    check_binary(f'leaps v{version} offset{offset} {leaps}', tzif(version,offset,leaps), sql=sql)
            for leaps in [[(100,1),(101,2)],[(100,1),(101,1),(3000000,2)]]:
                check_binary(f'rejected leap table v{version} {leaps}', tzif(version,leaps=leaps), unsupported=True, sql=sample)
        check_binary('truncated TZif', b'TZif' + bytes(12), unsupported=True, sql=sample)
        print(f'PASS: {matrix.count} configurations, {matrix.cells} compared rows; memory and file paths; now within 1 second', flush=True)

if __name__ == '__main__':
    main()
