"""O2-only stored-index observers shared by the P2 fixture and fuzz runner.

No SQLite library is loaded: the pinned shell owns all database interpretation.
"""
import re
import subprocess


def run(binary, database, sql):
    """Return bytes, including errors and status; never normalize stored-value output."""
    return subprocess.run([str(binary), "-batch", str(database)],
                          input=(".mode list\n" + sql + "\n").encode(),
                          capture_output=True, timeout=60)


def ok(binary, database, sql):
    result = run(binary, database, sql)
    assert result.returncode == 0 and not result.stderr, (sql, result.stderr)
    return result.stdout


def value_columns(expressions):
    return ",".join(value for expr in expressions
                    for value in (expr, f"typeof({expr})", f"quote({expr})", f"hex({expr})"))


def observer_sql(index, expressions, predicate="", order=None):
    where = f" WHERE {predicate}" if predicate else ""
    ordering = ",".join([*(order or expressions), "rowid"])
    return (f"SELECT {value_columns(expressions)},rowid FROM t INDEXED BY {index}"
            f"{where} ORDER BY {ordering};")


class ObserverError(AssertionError):
    """The query cannot be proved to read all result values from this index."""


def assert_index_observer(o2, database, index, query):
    """Prove the generated SELECT's value provenance from O2's EXPLAIN bytecode.

    OpenRead P2/P3 identify the actual index/table, rather than EQP's labels.
    DeferredSeek may open the table without reading it (sqlite3.c:99093-99102).
    Functions, copies and sorter records retain their input origins. This is a
    deliberately small validator for these SELECT shapes: unknown opcodes or
    unresolved registers reject an observer, never silently accept it.
    """
    roots = dict(line.split("|") for line in ok(
        o2, database, "SELECT name,rootpage FROM sqlite_schema WHERE type IN ('table','index');"
    ).decode().splitlines())
    raw = ok(o2, database, ".explain off\nEXPLAIN " + query).decode()
    assert_index_bytecode(roots, raw, index, query)
    return raw


def assert_index_bytecode(roots, raw, index, query):
    """Validate an EXPLAIN listing; kept pure so rejection controls need no database."""
    def require(condition, reason):
        if not condition:
            raise ObserverError((index, query, reason))

    require(index in roots and "t" in roots, "missing table/index root")
    ops = [line.split("|") for line in raw.splitlines()]
    require(bool(ops) and all(len(op) >= 7 for op in ops), "unstructured EXPLAIN")
    opened = {int(op[2]): (int(op[3]), int(op[4])) for op in ops if op[1] == "OpenRead"}
    indexes = {c for c, root in opened.items() if root == (int(roots[index]), 0)}
    tables = {c for c, root in opened.items() if root == (int(roots["t"]), 0)}
    require(bool(indexes), "index not opened")
    for op in ops:
        if op[1] in {"Column", "Rowid", "IdxRowid", "RowData"} and int(op[2]) in opened:
            require(int(op[2]) not in tables, "table payload read")
            require(int(op[2]) in indexes, "another persistent cursor supplies values")

    # Each register carries its sources; packed records retain field-level origins.
    regs, records, sorters, pseudo = {}, {}, {}, {}
    source = frozenset({"index"})
    literal = frozenset({"literal"})
    constants = {"Integer", "Int64", "Real", "String8", "String", "Blob"}
    # Init jumps to the literal prologue at the end before entering the scan.
    for op in ops:
        if op[1] in constants:
            regs[int(op[3])] = literal
        elif op[1] == "Null":
            for reg in range(int(op[3]), max(int(op[3]), int(op[4])) + 1):
                regs[reg] = literal

    def origin(reg):
        require(reg in regs, f"unresolved register {reg}")
        return regs[reg]

    controls = {"Init", "Noop", "OpenRead", "Rewind", "Next", "Prev", "Last", "Halt",
                "Transaction", "Goto", "DeferredSeek", "SorterSort", "SorterNext",
                "ResetSorter", "Close", "Gosub", "Return", "Compare", "Jump",
                "SequenceTest", "Once", "If", "IfNot", "IfPos", "IsNull", "NotNull",
                "SeekGE", "SeekGT", "SeekLE", "SeekLT", "IdxGE", "IdxGT", "IdxLE", "IdxLT"}
    columns = rowids = results = 0
    for op in ops:
        name, p1, p2, p3, p4 = op[1], int(op[2]), int(op[3]), int(op[4]), op[5]
        if name == "Column":
            if p1 in indexes:
                regs[p3] = source
                columns += 1
            else:
                require(p1 in pseudo and pseudo[p1] in records, "unknown record cursor")
                record = records[pseudo[p1]]
                require(0 <= p2 < len(record), "unknown record field")
                regs[p3] = record[p2]
        elif name == "IdxRowid":
            require(p1 in indexes, "rowid not supplied by index")
            regs[p2] = source
            rowids += 1
        elif name in {"Function", "PureFunc"}:
            arity = re.search(r"\((\d+)\)$", p4)
            require(arity is not None, "unknown function arity")
            regs[p3] = frozenset().union(*(origin(r) for r in range(p2, p2 + int(arity[1]))))
        elif name in {"Copy", "SCopy", "Move"}:
            count = p3 + 1 if name == "Copy" else (p3 if name == "Move" else 1)
            values = [origin(p1 + i) for i in range(count)]
            if name == "Move":
                for reg in range(p1, p1 + count):
                    regs.pop(reg, None)
            for i, value in enumerate(values):
                regs[p2 + i] = value
        elif name in constants:
            regs[p2] = literal
        elif name == "Null":
            for reg in range(p2, max(p2, p3) + 1):
                regs[reg] = literal
        elif name == "MakeRecord":
            records[p3] = [origin(r) for r in range(p1, p1 + p2)]
        elif name == "SorterOpen":
            sorters[p1] = None
        elif name == "SorterInsert":
            require(p1 in sorters and p2 in records, "unknown sorter input")
            sorters[p1] = records[p2]
        elif name == "SorterData":
            require(sorters.get(p1) is not None, "unresolved sorter record")
            records[p2] = sorters[p1]
        elif name == "OpenPseudo":
            pseudo[p1] = p2
        elif name in {"RealAffinity", "Cast", "Affinity"}:
            origin(p1)  # Representation may change, provenance must not.
        elif name == "ResultRow":
            for reg in range(p1, p1 + p2):
                require("index" in origin(reg), f"result register {reg} is not index-derived")
            results += 1
        else:
            require(name in controls, f"unsupported opcode {name}")
    require(columns and rowids and results, "missing index Column, IdxRowid or ResultRow")
