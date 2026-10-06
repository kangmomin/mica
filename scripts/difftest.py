#!/usr/bin/env python3
"""Differential SQL test of the `mica` shell against O2 (SQLite 3.45.1's shell).

Every `*.sql` script under the test directory runs in both shells in quote mode (`.mode quote`), first on
`:memory:` and then on a database file. The run passes when, for every script:

  1. the result rows are equal value by value and type by type (NULL, INTEGER, REAL, TEXT, BLOB; REALs are
     compared as doubles because O2 prints them with `%!.20g`), in the same order;
  2. the error lines are equal (`Parse error near line N: ...`, `Runtime error near line N: ... (code)`; the
     shell's two context lines after a parse error are not compared);
  3. on the file run, O2's `PRAGMA integrity_check` of mica's file is `ok`, the schemas (`sqlite_schema`
     without `rootpage`) and every table's rows (in rowid order) read by O2 from mica's file equal those of
     O2's own file, and mica reading O2's file returns the same rows (file-format compatibility both ways).

Usage: difftest.py [--mica PATH] [--o2 PATH] [--keep] [-k SUBSTRING] [TEST_DIR]
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TIMEOUT = 120


def run(shell, db, script, *, cmd=".mode quote"):
    """Runs `script` (text) through `shell` on `db`; returns (stdout lines, error lines, exit code)."""
    try:
        p = subprocess.run([str(shell), "-batch", "-cmd", cmd, str(db)], input=script.encode(),
                           capture_output=True, timeout=TIMEOUT)
    except subprocess.TimeoutExpired:
        return [], ["TIMEOUT"], -1
    out = p.stdout.decode("utf-8", "replace").splitlines()
    err = [l for l in p.stderr.decode("utf-8", "replace").splitlines()
           if l.startswith(("Parse error", "Runtime error", "Error:", "TIMEOUT"))]
    return out, err, p.returncode


LIT = re.compile(r"""\s*(NULL|X'(?:[0-9a-fA-F]{2})*'|'(?:[^']|'')*'|[-+]?(?:Inf|NaN|[0-9.]+(?:e[-+]?[0-9]+)?))\s*(?:,|$)""")


def parse_row(line):
    """Parses one quote-mode row into typed values; None when the line is not a row of literals."""
    vals, pos = [], 0
    while pos < len(line):
        m = LIT.match(line, pos)
        if not m or m.end() == pos:
            return None
        tok = m.group(1)
        if tok == "NULL":
            vals.append(("null", None))
        elif tok.startswith("X'"):
            vals.append(("blob", bytes.fromhex(tok[2:-1])))
        elif tok.startswith("'"):
            vals.append(("text", tok[1:-1].replace("''", "'")))
        elif re.fullmatch(r"[-+]?[0-9]+", tok):
            vals.append(("int", int(tok)))
        else:
            vals.append(("real", float(tok.replace("Inf", "inf"))))
        pos = m.end()
    return tuple(vals)


def same_rows(a, b):
    """Compares two shells' stdout lines row by row; returns None or a description of the first difference."""
    for i in range(max(len(a), len(b))):
        x = a[i] if i < len(a) else "<missing>"
        y = b[i] if i < len(b) else "<missing>"
        if x == y:
            continue
        px, py = parse_row(x), parse_row(y)
        if px is not None and px == py:
            continue
        return f"row {i + 1}: mica {x!r} / O2 {y!r}"
    return None


def dump_queries(shell, db):
    """The schema (without root pages) and every table's rows in rowid order, as O2 or mica reads `db`."""
    tables, _, _ = run(shell, db, "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' "
                                  "ORDER BY name;\n", cmd=".mode list")
    q = "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name;\n"
    for t in tables:
        q += f"SELECT * FROM \"{t.replace(chr(34), chr(34) * 2)}\" ORDER BY rowid;\n"
    return q


def check_script(path, mica, o2, work):
    script = path.read_text()
    problems = []
    # 1-2: in memory
    mo, me, _ = run(mica, ":memory:", script)
    oo, oe, _ = run(o2, ":memory:", script)
    d = same_rows(mo, oo)
    if d:
        problems.append(f"memory rows differ: {d}")
    if me != oe:
        problems.append(f"memory errors differ: mica {me[:3]} / O2 {oe[:3]}")
    # 3: files
    mdb, odb = work / "mica.db", work / "o2.db"
    for f in (mdb, odb):
        for suffix in ("", "-journal", "-wal"):
            Path(str(f) + suffix).unlink(missing_ok=True)
    mo, me, _ = run(mica, mdb, script)
    oo, oe, _ = run(o2, odb, script)
    d = same_rows(mo, oo)
    if d:
        problems.append(f"file rows differ: {d}")
    if me != oe:
        problems.append(f"file errors differ: mica {me[:3]} / O2 {oe[:3]}")
    if mdb.exists():
        ic, ie, _ = run(o2, mdb, "PRAGMA integrity_check;\n", cmd=".mode list")
        if ic != ["ok"] or ie:
            problems.append(f"O2 integrity_check of mica's file: {(ic + ie)[:4]}")
        q = dump_queries(o2, odb)
        a, ae, _ = run(o2, mdb, q)
        b, be, _ = run(o2, odb, q)
        d = same_rows(a, b)
        if d or ae != be:
            problems.append(f"O2 reading mica's file differs from O2's file: {d or (ae[:2], be[:2])}")
        c, ce, _ = run(mica, odb, q)
        d = same_rows(c, b)
        if d or ce != be:
            problems.append(f"mica reading O2's file differs: {d or (ce[:2], be[:2])}")
    elif odb.exists():
        problems.append("mica wrote no database file")
    return problems


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mica", default=str(ROOT / "target/release/mica"))
    ap.add_argument("--o2", default=str(ROOT / ".oracles/build/sqlite3"))
    ap.add_argument("--keep", action="store_true", help="keep the work directory")
    ap.add_argument("-k", default="", help="only scripts whose name contains this")
    ap.add_argument("dir", nargs="?", default=str(ROOT / "tests/sql"))
    a = ap.parse_args()
    scripts = sorted(p for p in Path(a.dir).rglob("*.sql") if a.k in p.name)
    work = Path(tempfile.mkdtemp(prefix="mica-difftest-"))
    failed = 0
    try:
        for p in scripts:
            problems = check_script(p, a.mica, a.o2, work)
            failed += bool(problems)
            print(f"{'FAIL' if problems else 'ok  '} {p.relative_to(a.dir)}")
            for pr in problems:
                print(f"     {pr}")
        print(f"difftest: {len(scripts)} scripts, {len(scripts) - failed} passed, {failed} failed")
    finally:
        if not a.keep:
            shutil.rmtree(work, ignore_errors=True)
        else:
            print(f"work directory kept: {work}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
