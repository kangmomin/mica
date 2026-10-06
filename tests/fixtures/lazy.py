#!/usr/bin/env python3
"""Lazy-open/error phases and file-creation behavior against the pinned O2."""
import importlib.util
from pathlib import Path
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("foreign", Path(__file__).with_name("foreign.py"))
f = importlib.util.module_from_spec(spec)
spec.loader.exec_module(f)


def check(mica):
    directory = Path(tempfile.mkdtemp(prefix="lazy-", dir=f.ROOT / "target/tmp"))
    try:
        base = directory / "base.db"
        f.oracle(base, "CREATE TABLE t(x); INSERT INTO t VALUES(1);")
        data = base.read_bytes()
        cases = {"random": b"garbage!" * 1024, "short": b"nope", "truncated": data[:5000],
                 "header_only": data[:100], "tiny_header": data[:40], "half_page": data[:2048]}
        for name, offset, value in [("page_size", 16, b"\x00\x03"), ("big_page", 16, b"\x20\x00"),
                                     ("read_version", 19, b"\x03"), ("fractions", 21, b"\x00")]:
            changed = bytearray(data)
            changed[offset:offset + len(value)] = value
            cases[name] = changed
        sql = ("SELECT 1;\nSELECT * FROM sqlite_schema;\nSELECT 2;\nPRAGMA foreign_keys;\n"
               "PRAGMA page_size;\nBEGIN;\nROLLBACK;\nSELECT * FROM (SELECT 3);\n"
               "SELECT * FROM t;\nSELECT 4;\nPRAGMA table_info(t);\nSELECT 5;\n")
        sql += "BEGIN IMMEDIATE;\nSELECT 6;\nROLLBACK;\n"
        for name, contents in cases.items():
            db = directory / (name + ".db")
            db.write_bytes(contents)
            expected = f.run(f.O2, db, sql)
            actual = f.run(mica, db, sql)
            assert actual == expected, (name, actual, expected)
            assert db.read_bytes() == contents, (name, "read changed corrupt file")
        for sql in ["", ".mode quote\n", "SELECT 1;", "SELECT * FROM sqlite_schema;"]:
            results = []
            for name, binary in [("o2", f.O2), ("mica", mica)]:
                db = directory / (name + ".db")
                db.unlink(missing_ok=True)
                output = f.run(binary, db, sql)
                results.append((output, db.exists(), db.stat().st_size if db.exists() else None))
            assert results[0] == results[1], (sql, results)
        print(f"lazy: {len(cases)} corrupt/truncated files and 4 creation cases passed")
    finally:
        shutil.rmtree(directory)


if __name__ == "__main__":
    check(Path(sys.argv[1]))
