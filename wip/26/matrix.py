#!/usr/bin/env python3
"""Each case runs in a fresh in-memory database after SETUP; prints the first error (or the rows) of the
case statement for O2, base and the implementation. usage: matrix.py BASE IMPL [CASEFILE]"""
import subprocess, sys
O2 = "/workspace/best-of-opus-5.5-opus/oracle/o2build/sqlite3"
BASE, IMPL = sys.argv[1], sys.argv[2]
SETUP = "CREATE TABLE t(c);\nCREATE TABLE u(c);\nINSERT INTO t VALUES (1);\nINSERT INTO u VALUES (1);\nCREATE VIEW vexists AS SELECT 1;\n"
cases = [l.rstrip("\n") for l in open(sys.argv[3] if len(sys.argv) > 3 else "cases.txt") if l.strip() and not l.startswith("#")]
def run(binary, sql):
    r = subprocess.run([binary], input=sql, capture_output=True, text=True)
    errs = [l.split(": ", 1)[-1] for l in r.stderr.splitlines() if "error near line" in l]
    out = r.stdout.strip().replace("\n", " / ")
    return (errs[0] if errs else "(ok)") + (f" rows={out}" if out else "")
diff_new = 0
for case in cases:
    eof = case.endswith("<EOF>")
    stmt = case[:-5] if eof else case
    sql = SETUP + stmt + ("" if eof else "\n")
    o2, base, impl = run(O2, sql), run(BASE, sql), run(IMPL, sql)
    tag = "  "
    if base == o2 and impl != o2: tag = "N!"; diff_new += 1      # new divergence
    elif impl == o2 and base != o2: tag = "F+"                     # fixed
    elif impl != o2: tag = "--"                                    # pre-existing difference
    print(f"{tag} {case}\n     o2:   {o2}\n     base: {base}\n     impl: {impl}")
print("new divergences:", diff_new)
