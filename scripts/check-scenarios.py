#!/usr/bin/env python3
"""Static checks of the T0c scenario files (docs/contracts/scenarios/*.sql).

Running them against O2 (outcomes, labels, plan independence, the dynamic policy checks) is H0's
job; this script only checks what can be decided from SQL tokens. In particular the capability
label is derived only by H0's label run -- including the relation floor that lifts a self-join the
authorizer cannot see to E3 (scenrun.c text_floor is its single source since Iteration 17; this
script does not re-implement it, so it cannot share that walk's blind spots). Lines are what the runner
reads: bytes up to a line feed (no other character breaks a line; a NUL byte is rejected).
Directives are recognized at the start of a line before lexing SQL; comments are ignored, literals
stay opaque, and quoted names are decoded without becoming keywords, with SQLite's character
classes (whitespace is space, tab, LF, FF, CR -- a run of them also takes vertical tabs -- and a
byte-order mark starting a token; a string literal where a name is expected is a name, as in
SQLite). Each SQL line is lexed on its own, as the runner executes it (a comment never continues
on the next line), and split at top-level semicolons outside trigger bodies (unfinished statements
are not joined to the next line):
  * every scenario has a unique name and exactly one `-- requires: E1..E4` line before its body;
  * directives are well formed and name a statement that is prepared and not yet finalized;
    @bind and @bind? take a parameter index and an SQL literal (which may contain spaces);
  * @prepare holds one statement (leading empty ';' statements skipped, as SQLite does; the rules
    below apply to that statement); one holding only comments and empty statements is EMPTY and
    declares its handle until @finalize like any other, but only @finalize may name it;
  * retained statements (@prepare) are queries or DML -- SELECT, VALUES, a frozen PRAGMA read
    (table_info, index_list, index_info, index_xinfo or integrity_check with any argument; page_size,
    page_count, freelist_count, journal_mode, user_version or schema_version without one), INSERT,
    REPLACE, UPDATE, DELETE -- without OR ROLLBACK (DDL, transaction control and header writes run
    as SQL lines, where their effects are tracked); a retained PRAGMA runs for the first time
    before any SQL line and any execution of a retained DML statement (SQLite computes some PRAGMA
    values when it compiles them, so a first execution after a change is unspecified), and no
    schema_version write runs while a statement is prepared (a reused cookie makes a retained
    statement run an obsolete program: documented misuse);
  * a SELECT stepped partially (@step, @step?, @drain?) has an ORDER BY of its own (outside every
    parenthesis) unless it has no FROM of its own; DML runs to completion in one step and VALUES and
    PRAGMA rows come in a defined order (Iteration 21: a subquery's ORDER BY does not order the outer
    query, and a DELETE is no partial result -- the insertion order of INSERT ... SELECT is not
    checked here: H0's V0-V7 identity rejects a plan-dependent one);
  * api*.sql never observes what the helper variants change (schema tables; index lists,
    schema_version, page_count and freelist_count as PRAGMAs or pragma functions) or plans (EXPLAIN,
    INDEXED BY, ANALYZE); a string literal is such a name where
    SQLite reads a name (nm ::= id|STRING): a relation of any FROM clause (parenthesized join groups,
    up to 500 nested -- deeper is rejected --, and a derived table's own FROM included), after
    INTO/UPDATE/TABLE/VIEW/TRIGGER/INDEX (and ON in CREATE INDEX/TRIGGER, not in a join predicate),
    next to a '.', or as a quoted PRAGMA name;
  * directive lines separate their words and flags with spaces and tabs only (the runner's flag
    match knows no other separator, so a form feed or other whitespace would silently drop a flag);
  * masked directives (@step?, @drain?, @bind?) appear only in api-safety.sql and only on a
    statement started by a compared @step; @step?/@drain? take the flags abort-ok, positional and
    const=C (C lists result columns that are whole parenthesized subqueries with FROM at their
    SELECT's own nesting depth, in a result list without * or t.* of a SELECT that is not compound --
    the list ends at the outer FROM, at a clause keyword or at the end of the statement, as the runner's
    const_items reads it (Iteration 28 E3: a SELECT without an outer FROM was refused); indices compare as numbers; that they are uncorrelated is checked on O2 by H0); parameter
    indices compare as numbers (01 is 1); abort-ok only right after (no SQL, no @run and no compared @step of any
    statement in between) a ROLLBACK or OR ROLLBACK of a transaction that ran DDL, a temp
    schema/header change, or a clear_bindings of that statement, for an execution started before
    it -- a static approximation of the rule H0's label run checks on what O2 actually did (it
    reads O2's own expiry state: a statement skipped after an error, an OR ROLLBACK without a
    conflict, a no-op IF [NOT] EXISTS, an explicit CREATE INDEX or a clear of a statement without a
    pattern parameter is no cause there; RAISE(ROLLBACK) of retained DML is a cause there but not
    here); while a statement is masked (from @step? until
    @drain?, @reset, @run or @finalize) it gets no other directive and the scenario runs no DROP;
    one @bind? directly follows the compared @step of that statement (meant to return an error;
    H0 checks that on O2), and is followed by a @reset and an exact @bind of the same parameter
    (or a @clear) -- or by the statement's @finalize -- before any SQL line or directive other
    than @params on that statement (H0's label run checks that the @bind returns OK when the
    index is in 1..parameter_count: Iteration 25 E2-R2, self-review 26 SR26-2);
  * in the exactly compared files (all but api-safety.sql), while a statement is started (since
    a compared @step, until @reset, @run or @finalize), no temp schema/header change and no
    ROLLBACK / OR ROLLBACK of a transaction that ran DDL, and started statements are not cleared
    (plan §6.2 (h)); temp-object tracking survives rolled-back DROPs (a temp trigger is forgotten
    when it, or every table or view it may be on, is dropped) and follows what may run: a BEGIN
    inside a transaction fails and changes nothing, and a statement after the first of its SQL
    line may never run (the runner skips the rest of a line after a prepare error), so a COMMIT,
    END or ROLLBACK there -- or an OR ROLLBACK, which ends it on a conflict only -- may or may not
    end the transaction (so may a COMMIT or END while a started PRAGMA journal_mode -- after an odd
    number of steps: its row, then DONE, and a third step runs it again (self-review 28 SR28-4) --, a
    started query naming the table function pragma_journal_mode or a view over it (SR28-3), or DML under
    RETURNING or PRAGMA count_changes, may still run: O2 counts their programs as writers and fails
    the COMMIT with SQLITE_BUSY -- peer 49 it27pre), and a DROP there keeps its object among the
    temp objects while counting as the temp
    change it may be (pre-review 26); a BEGIN where the transaction may have ended may
    start one, so the state a ROLLBACK restores keeps both what it held before and what the
    scenario held at that BEGIN (delta 16 D16-1, Iteration 26 E3-2), and a restore keeps every
    owner a temp trigger or index may have in either state (Iteration 26 E3-1); trigger bodies are kept
    whole (only an END directly after a semicolon closes one, as in sqlite3_complete()); header
    writes are recognized in both forms, PRAGMA x = v and PRAGMA x(v), including quoted
    schema/PRAGMA names, and names compare with SQLite's ASCII-only case folding ("Ä" and "ä" are
    two names). Retained PRAGMA reads may end with a semicolon or comments.
    RAISE(ROLLBACK), the exact "active" state and binding after a step error are checked on O2 by
    H0's label run;
  * no SAVEPOINT / RELEASE / ROLLBACK TO (SQL savepoints are outside the frozen surface);
  * no writable_schema write (outside the frozen surface: SQL may then write a schema O2 cannot read --
    peer 49 SR26d H01, H13);
  * no read of temp's cache_size -- PRAGMA temp.cache_size without a value, or the table function
    pragma_cache_size, whose schema argument or column may name temp: O2 sets it when it reads the
    temp schema with temp open, so it shows -2000 or 0 by when the schema was first read, which the
    runner's own reads change in V2-V5 and in L after an error -- and no page_size write inside a
    transaction (a read transaction the runner's own reads open there in V2-V5, and in L after an
    error, pins page 1, so the write takes effect in V0 only): nine-run differences of checker-accepted
    files (peer 49 it28pre);
  * files are LF-only: a NUL byte (the runner stops reading there) or a carriage return (the runner
    splits on LF alone, leaving the CR in the line, where in a scenario name it is rejected) is an error.
Usage: check-scenarios.py [--self-test] [files...]   (default: docs/contracts/scenarios/*.sql)
"""
import pathlib
import re
import sys

DIRECTIVE = re.compile(r"-- @(\w+\??)[ \t]+(\S+)(.*)$")
PREPARE = re.compile(r"-- @prepare[ \t]+([a-z0-9-]{1,63}):[ \t]+(\S.*)$")  # the runner's handle rule
MAX_PREPARED = 32  # statements prepared at once (the runner's table; a 33rd stops it)
TEMP_CACHE_MSG = ("read of temp's cache_size (PRAGMA temp.cache_size, or pragma_cache_size, whose schema may be temp): "
                  "it shows -2000 or 0 by when the schema was first read, which the runner's own reads change in V2-V5 "
                  "and in L -- peer 49 it28pre")
EXPLAIN_MSG = ("EXPLAIN in a T0c scenario (plan output is the optimizer's, stage E5, outside the E1-E4 "
               "labels; EQP is accepted by E5's own tests)")
LABEL = re.compile(r"-- requires: (E[1-4])$")
NUMBER = re.compile(r"0[xX][0-9a-fA-F]+|(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?")
DML = {"insert", "replace", "update", "delete"}
PRAGMA_READS = {"table_info", "index_list", "index_info", "index_xinfo", "integrity_check"}
PRAGMA_HEADERS = {"page_size", "page_count", "freelist_count", "journal_mode", "user_version",
                  "schema_version"}
HELPER_NAMES = {"sqlite_schema", "sqlite_temp_schema", "sqlite_master", "sqlite_temp_master"}
HELPER_PRAGMAS = {"page_count", "freelist_count", "index_list", "index_info", "index_xinfo", "schema_version"}
# helper-dependent as a PRAGMA or pragma table function only -- a column or alias of that name observes nothing:
# page counts include the helper indexes' pages (Iteration 21 E3: V0 2, V2 3 for one table), the index lists
# list them and schema_version counts their creation (Iteration 23 E3-3: SELECT 1 AS pragma_index_list was rejected)
FOLD = str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz")  # SQLite's ASCII-only case folding
ARGS = {"run": 0, "step": 0, "reset": 0, "finalize": 0, "clear": 0, "step?": None,
        "drain?": None, "bind": "literal", "bind?": "literal", "params": None}


def token_lines(sql):
    """SQL tokens (kind, value), grouped by start line; comments extend through newlines/EOF
    (callers lex one scenario line at a time, so a comment ends with its line)."""
    # SQLite 3.45.1 sqlite3GetToken: comments at sqlite3.c:177144/177176, quotes at 177251/177323;
    # character classes (aiClass, sqlite3.c:176431): CC_SPACE is 0x09, 0x0a, 0x0c, 0x0d and 0x20 (a
    # run started by one also takes 0x0b, sqlite3Isspace; a token starting with 0x0b is illegal),
    # CC_BOM (a token starting with EF BB BF) is TK_SPACE, every byte from 0x80 is CC_ID.
    lines = [[] for _ in range(sql.count("\n") + 1)]
    i, line = 0, 0
    while i < len(sql):
        c, start = sql[i], i
        if c in " \t\n\f\r":  # CC_SPACE starts a run that continues over sqlite3Isspace (\v too, sqlite3.c:177140)
            while i < len(sql) and sql[i] in " \t\n\v\f\r":
                line += sql[i] == "\n"
                i += 1
            continue
        if c == "\ufeff":
            i += 1
            continue
        if sql.startswith("--", i) or (sql.startswith("/*", i) and i + 2 < len(sql)):  # '/*' ending the text is / and *
            block = sql.startswith("/*", i)
            end = sql.find("*/" if block else "\n", i + 2)
            i = len(sql) if end < 0 else end + (2 if block else 0)
            line += sql.count("\n", start, i)
            continue
        if c in "'\"[`":
            close, closed = ("]" if c == "[" else c), False
            i += 1
            while i < len(sql):
                if sql[i] == close:
                    i += 1
                    if close != "]" and i < len(sql) and sql[i] == close:
                        i += 1
                        continue
                    closed = True
                    break
                i += 1
            value = sql[start + 1:i - 1 if closed else i]
            if close != "]":
                value = value.replace(close * 2, close)
            token = ("string", value) if c == "'" else ("name", value.translate(FOLD))
        elif c in "xX" and sql.startswith("'", i + 1):  # x'..' blob literal: ends at the next quote (no doubling)
            end = sql.find("'", i + 2)
            i = len(sql) if end < 0 else end + 1
            token = ("blob", sql[start:i])
        elif (number := NUMBER.match(sql, i)) is not None:
            i = number.end()
            token = ("number", number.group())
        elif c == "?" or (c in ":@$#" and i + 1 < len(sql) and (sql[i + 1].isalnum() or sql[i + 1] in "_$"
                                                                or ord(sql[i + 1]) >= 128 or sql.startswith("::", i + 1))):
            # a bind parameter, one token and never a keyword (sqlite3.c:177327-177363): ?NNN takes digits
            # only (?from is '?' then FROM); :name @name $name #name take identifier characters and
            # SQLite's TCL forms '::' and a '(..)' suffix that ends at whitespace or ')'
            i += 1
            while i < len(sql) and c == "?" and sql[i] in "0123456789":
                i += 1
            while i < len(sql) and c != "?":
                if sql[i].isalnum() or sql[i] in "_$" or ord(sql[i]) >= 128:
                    i += 1
                elif sql[i] == "(":
                    while i < len(sql) and sql[i] not in " \t\n\v\f\r)":
                        i += 1
                    i += i < len(sql) and sql[i] == ")"
                    break
                elif sql.startswith("::", i):
                    i += 2
                else:
                    break
            token = ("param", sql[start:i])
        elif c.isalpha() or c == "_" or ord(c) >= 128:
            i += 1
            while i < len(sql) and (sql[i].isalnum() or sql[i] in "_$" or ord(sql[i]) >= 128):
                i += 1
            token = ("word", sql[start:i].translate(FOLD))
        else:
            i += 1
            if sql[start:i + 1] in ("||", "<<", ">>", "<=", ">=", "==", "!=", "<>", "->"):
                i += 1
                if sql[start:i + 1] == "->>":
                    i += 1
            token = ("punct", sql[start:i])
        lines[line].append(token)
        line += sql.count("\n", start, i)
    return lines


def keyword(tokens, i=0):
    """Only unquoted words can act as SQL keywords."""
    return tokens[i][1] if i < len(tokens) and tokens[i][0] == "word" else ""


def has_words(tokens, *words):
    return any(all(keyword(tokens, i + j) == word for j, word in enumerate(words))
               for i in range(len(tokens)))


def top_level_words(tokens, *words):
    """has_words outside every parenthesis (the statement's own clauses)."""
    depth, found = 0, False
    for i, token in enumerate(tokens):
        if depth == 0 and all(keyword(tokens, i + j) == word for j, word in enumerate(words)):
            found = True
        depth += (token == ("punct", "(")) - (token == ("punct", ")"))
    return found


def from_clause(tokens, i):
    """Whether tokens[i] opens a FROM clause: right after DISTINCT it is the IS [NOT] DISTINCT FROM
    operator (Iteration 22 E3, D12-3: SELECT 1 IS DISTINCT FROM 2 has no FROM clause)."""
    return keyword(tokens, i) == "from" and not (i > 0 and keyword(tokens, i - 1) == "distinct")


def top_level_from(tokens):
    """A FROM clause of the statement's own level (a compound arm's included), not a subquery's."""
    depth = 0
    for i, token in enumerate(tokens):
        if depth == 0 and from_clause(tokens, i):
            return True
        depth += (token == ("punct", "(")) - (token == ("punct", ")"))
    return False


def or_rollback(tokens):
    """The statement's own OR ROLLBACK conflict clause (INSERT/UPDATE OR ROLLBACK), not the words
    of an expression such as `1 OR rollback` (a column named rollback)."""
    return keyword(tokens) in ("insert", "update") and keyword(tokens, 1) == "or" and keyword(tokens, 2) == "rollback"


def qualified_name(tokens, i):
    """Decoded (schema, name, next position), or a missing name on incomplete input; a string
    literal is a name there (SQLite's nm ::= id|STRING)."""
    if i >= len(tokens) or tokens[i][0] not in ("word", "name", "string"):
        return None, None, i
    name = tokens[i][1].translate(FOLD)
    if tokens[i + 1:i + 2] == [("punct", ".")]:
        if i + 2 >= len(tokens) or tokens[i + 2][0] not in ("word", "name", "string"):
            return None, None, i
        return name, tokens[i + 2][1].translate(FOLD), i + 3
    return None, name, i + 1


def pragma(tokens):
    """PRAGMA schema, name and argument tokens, ignoring a final statement terminator."""
    if keyword(tokens) != "pragma":
        return None
    schema, name, i = qualified_name(tokens, 1)
    if name is None:
        return None
    tail = tokens[i:]
    if tail[-1:] == [("punct", ";")]:
        tail = tail[:-1]
    return schema, name, tail


def pragma_write(tokens, names, schema=None):
    p = pragma(tokens)
    return bool(p and p[1] in names and (schema is None or p[0] == schema)
                and p[2] and p[2][0] in (("punct", "="), ("punct", "(")))


def retained(tokens):
    p = pragma(tokens)
    return (keyword(tokens) in {"select", "values"} | DML or
            bool(p and (p[1] in PRAGMA_READS or (p[1] in PRAGMA_HEADERS and not p[2]))))


def writer(tokens, counted, readers=frozenset(), steps=1):
    """A retained statement that may still run as a writer after its steps (O2 counts it in nVdbeWrite, so that a COMMIT or
    END then fails with SQLITE_BUSY and the transaction stays open, sqlite3.c:96491): the journal_mode query, whose
    OP_JournalMode makes its program a writer (sqlite3.c:85227) that runs from an odd step to the next -- its one row, then
    DONE; a third step runs it again through auto-reset (self-review 28 SR28-4) --; a query naming pragma_journal_mode or a
    view over it (readers), which runs that program while the query runs, for as many steps as it has rows (SR28-3: the
    only pragma table function O2 counts as a writer, tests/sr28/tvf); and DML that runs on past a ROW -- under RETURNING,
    or once the scenario has written PRAGMA count_changes (counted) -- peer 49 it27pre."""
    p = pragma(tokens)
    if p and p[1] == "journal_mode":
        return steps % 2 == 1
    return names_any(tokens, readers) or (keyword(tokens) in DML and (counted or top_level_words(tokens, "returning")))


def names_any(tokens, names):
    """Whether a word, quoted name or string of the statement (folded) is one of names -- wherever it stands (fail-closed)."""
    return any(kind in ("word", "name", "string") and value.translate(FOLD) in names for kind, value in tokens)


def created_view(tokens):
    """The name (folded) a CREATE [TEMP|TEMPORARY] VIEW [IF NOT EXISTS] [schema.]name statement creates, else None."""
    i = 1 + (keyword(tokens, 1) in ("temp", "temporary"))
    if keyword(tokens) != "create" or keyword(tokens, i) != "view":
        return None
    i += 3 if keyword(tokens, i + 1) == "if" else 1
    return qualified_name(tokens, i)[1]


def journal_readers(views):
    """pragma_journal_mode and every view a definition of which (any the scenario made, dropped or not) names one of them
    (SR28-3: a view over the table function runs its program too)."""
    readers, grown = {"pragma_journal_mode"}, True
    while grown:
        grown = False
        for name, bodies in views.items():
            if name not in readers and any(names_any(b, readers) for b in bodies):
                readers.add(name)
                grown = True
    return readers


def temp_cache_size_read(tokens):
    """A read of temp's cache_size: PRAGMA temp.cache_size without a value, or the table function pragma_cache_size, whose
    schema argument or column may name temp (peer 49 it28pre: its value depends on when the schema was first read)."""
    p = pragma(tokens)
    return bool(p and p[0] == "temp" and p[1] == "cache_size" and not p[2]) or names_any(tokens, {"pragma_cache_size"})


QUERY_START = ("select", "values", "with")
CLAUSE_END = ("where", "group", "order", "limit", "having", "union", "except", "intersect", "returning")
JOIN_WORDS = ("join", "natural", "left", "right", "full", "inner", "cross", "outer")
MAX_JOIN_DEPTH = 500  # nested join groups relation_starts follows (SQLite 3.45.1 prepares 45); deeper is a finding:
                      # the walk recurses per group; Python's 1000-frame limit ended it in a traceback (peer 49 MIN-2)


def join_op(tokens, i):
    """Whether the word at i starts a join operator -- JOIN, or JOIN_KW [nm [nm]] JOIN (SQLite's joinop); a JOIN_KW word
    anywhere else is a column name (expr ::= JOIN_KW; pre-review 25 P25-3: a bare 'left' in an ON predicate)."""
    j = i
    while j < i + 3 and keyword(tokens, j) in JOIN_WORDS and keyword(tokens, j) != "join":
        j += 1
    return keyword(tokens, j) == "join"


def skip_parens(tokens, i):
    """Index just past the parenthesis matching the '(' at tokens[i]."""
    depth = 0
    for j in range(i, len(tokens)):
        if tokens[j] == ("punct", "("):
            depth += 1
        elif tokens[j] == ("punct", ")"):
            depth -= 1
            if depth == 0:
                return j + 1
    return len(tokens)


MAYBE = "maybe"  # in_txn after a statement that may have ended the transaction, or a BEGIN that may not have run


def union_owners(a, b):
    """Every owner candidate either owners map records, for each temp trigger and temp index (Iteration 26 E3-1)."""
    return {o: a.get(o, ()) + tuple(c for c in b.get(o, ()) if c not in a.get(o, ())) for o in [*a, *(o for o in b if o not in a)]}


class JoinDepth(Exception):
    """A FROM clause nests more than MAX_JOIN_DEPTH join groups: relation_starts does not follow them."""


def relation_starts(tokens):
    """Yield the index of each relation's first token in every FROM clause at any depth: the token
    after FROM, JOIN or a comma of that clause, descending into parenthesized join groups (a derived
    table's own FROM is reached as a clause of its own); table-valued-function arguments and ON/USING
    predicates are skipped, and AS <alias> is consumed whatever the alias spells ('window' included).
    A string literal there names a relation (nm ::= id|STRING). Since Iteration 17 this serves ONLY
    helper_or_plan's helper-observation ban -- a static check with no runner counterpart (its dynamic
    backstop is the V0-V7 transcript identity); the capability floor of a self-join is the runner's
    single source (scenrun.c text_floor), checked by H0's label run, not re-implemented here."""
    n = len(tokens)

    def clause(i, depth=0):
        expect = True
        while i < n:
            tok, word = tokens[i], keyword(tokens, i)
            if expect:
                expect = False
                if tok == ("punct", "("):
                    if keyword(tokens, i + 1) not in QUERY_START:
                        if depth == MAX_JOIN_DEPTH:
                            raise JoinDepth
                        yield from clause(i + 1, depth + 1)  # parenthesized join group
                    i = skip_parens(tokens, i)
                    continue
                yield i
                i += 1
                if tokens[i:i + 1] == [("punct", ".")]:
                    i += 2
                if tokens[i:i + 1] == [("punct", "(")]:
                    i = skip_parens(tokens, i)  # table-valued-function arguments
            elif tok == ("punct", ",") or word == "join":
                expect = True
                i += 1
            elif word == "on":
                i += 1
                expr_depth = 0
                while i < n:  # the ON predicate ends at the clause's next join, comma or clause end
                    t, w = tokens[i], keyword(tokens, i)
                    if t == ("punct", "("):
                        expr_depth += 1
                    elif t == ("punct", ")"):
                        if expr_depth == 0:
                            break
                        expr_depth -= 1
                    elif expr_depth == 0 and (t == ("punct", ",") or (w in CLAUSE_END or w in JOIN_WORDS and join_op(tokens, i))
                                         and tokens[i - 1] != ("punct", ".")):  # a.left (D14-4), left (P25-3): columns
                        break
                    i += 1
            elif word == "using":
                i += 1
                if tokens[i:i + 1] == [("punct", "(")]:
                    i = skip_parens(tokens, i)
            elif word == "as":
                i += 2
            elif word in CLAUSE_END or tok in (("punct", ")"), ("punct", ";")):
                return
            else:
                i += 1  # a join modifier or a bare alias

    for i in range(n):  # x IS [NOT] DISTINCT FROM y is an operator, not a FROM clause
        if from_clause(tokens, i):
            yield from clause(i + 1)


def helper_or_plan(tokens):
    names = [value.translate(FOLD) for kind, value in tokens if kind in ("word", "name")]
    name_at = set(relation_starts(tokens))  # a string there names a FROM/JOIN/comma relation
    # ON names a table only as the first ON of CREATE INDEX/TRIGGER (the indexed or triggering
    # table); after a join -- in a view or trigger body too -- it opens a predicate, where a string
    # is a value (JOIN u ON 'sqlite_schema' <> '' reads no schema table)
    if keyword(tokens) == "create" and {"index", "trigger"} & {keyword(tokens, j) for j in (1, 2, 3)}:
        first_on = next((j for j in range(len(tokens)) if keyword(tokens, j) == "on"), None)
        if first_on is not None:
            name_at.add(first_on + 1)
    intro = ("into", "update", "table", "view", "trigger", "index", "reindex", "exists")  # IF [NOT] EXISTS 'name'
    for i, (kind, value) in enumerate(tokens):  # a string is a name only in a name position (nm ::= id|STRING)
        if kind == "string" and (i in name_at or (i > 0 and keyword(tokens, i - 1) in intro) or
                                  (i > 0 and keyword(tokens, i - 1) == "in") or  # x IN 'table' (not IN (...))
                                  tokens[i - 1:i] == [("punct", ".")] or tokens[i + 1:i + 2] == [("punct", ".")]):
            names.append(value.translate(FOLD))
    p = pragma(tokens)  # the PRAGMA name, quoted or not (PRAGMA 'index_list'(t))
    if p:
        names.append(p[1])
    relations = set()  # the pragma table functions of the page counts are relations: a column or alias of
    in_at = {i + 1 for i in range(len(tokens)) if keyword(tokens, i) == "in"}  # that spelling observes nothing
    for i in name_at | in_at:  # (Iteration 22 D12-4); a name right after IN is a relation too (pre-review 23 F5)
        j = i + 2 if tokens[i + 1:i + 2] == [("punct", ".")] else i
        if j < len(tokens) and tokens[j][0] in ("word", "name", "string"):
            relations.add(tokens[j][1].translate(FOLD))
    return (bool(p and p[1] in HELPER_PRAGMAS) or
            any(name.startswith("pragma_") and name[len("pragma_"):] in HELPER_PRAGMAS for name in relations) or
            any(name in HELPER_NAMES or name.startswith("sqlite_stat") or name.startswith("__h_") for name in names) or
            keyword(tokens) in ("explain", "analyze") or  # statement verbs: elsewhere they are names (SELECT explain FROM t)
            has_words(tokens, "indexed", "by") or has_words(tokens, "not", "indexed"))


def statements(tokens):
    """Split one SQL line at top-level semicolons. A CREATE TRIGGER statement (also after EXPLAIN
    and any other words) ends only at the semicolon after an END that directly follows a semicolon, as in
    sqlite3_complete() (sqlite3.c:177834-177835), so CASE ... END or an unquoted name end in its
    body does not end it."""
    out, start, depth = [], 0, 0
    trigger = after_semi = False
    for i, token in enumerate(tokens):
        word, semi = keyword(tokens, i), token == ("punct", ";")
        if i == start:
            j = i
            if word == "explain":  # sqlite3_complete's EXPLAIN state skips every other token
                j += 1
                while j < len(tokens) and tokens[j] != ("punct", ";") and keyword(tokens, j) not in (
                        "create", "explain", "temp", "temporary", "trigger", "end"):
                    j += 1
            k = j + 1 + (keyword(tokens, j + 1) in ("temp", "temporary"))
            trigger, after_semi = keyword(tokens, j) == "create" and keyword(tokens, k) == "trigger", False
        if trigger:
            if after_semi and word == "end":
                trigger = False
            after_semi = semi
            if semi:
                continue
        depth += (token == ("punct", "(")) - (token == ("punct", ")"))
        if semi and depth == 0:
            if i > start:
                out.append(tokens[start:i])
            start = i + 1
    if start < len(tokens):
        out.append(tokens[start:])
    return out


def temp_change(stmt, temp, owners):
    """Whether stmt changes the temp schema or a temp header field; tracks the temp objects as
    (kind, name) pairs and resolves names as SQLite does: CREATE TABLE/VIEW go to main unless TEMP
    or temp-qualified, an index or trigger with an unqualified name goes where its table resolves
    (temp first), and DROP <kind> finds the temp object of that kind first. owners maps each temp
    trigger and temp index to every (schema, name) its table or view resolved to at a CREATE of it since
    the name was last dropped (Iteration 22 E3, D12-2: a temp trigger may be on main.q while temp.q
    exists; a temp index is on a temp table; pre-review 25 P25-1: any of those CREATEs may have been the
    one that succeeded), with the kind of relation it can be on -- a view for an INSTEAD OF trigger, a
    table for any other trigger and every index -- since a DROP of the other kind fails (self-review 25
    SR25-1): a DROP of that kind of one of them drops them, dropping the object forgets it. Tables and
    views share one namespace, searched temp first: an unqualified DROP TABLE/VIEW whose name temp holds
    only as the other kind fails when that relation exists, and else (its CREATE may have failed -- the
    name taken by a temp index, say) drops main's; so it keeps every claim and counts as the temp change
    it may be when a temp trigger may be on main's (Iteration 25 E3-1, delta 15 D15-1). A bare ON
    resolves the same way, and a trigger or index whose kind does not fit the relation it finds fails (no
    AFTER/BEFORE trigger on a view, no INSTEAD OF trigger on a table, no index on a view), so it names
    temp's relation only when temp may hold one of the kind it needs, and main's otherwise (self-review 26
    SR26-1) -- a trigger's: a temp index is on a temp table or fails, so it claims nothing else (pre-review
    26)."""
    def temp_relation(schema, name, kinds=("table", "view")):  # whether temp may hold a relation of these kinds so named
        return schema == "temp" or (schema is None and any((k, name) in temp for k in kinds))
    verb, i, tmp = keyword(stmt), 1, False
    if verb == "create":
        tmp = keyword(stmt, i) in ("temp", "temporary")
        i += tmp
        i += keyword(stmt, i) == "unique"
    kind = keyword(stmt, i)
    if verb in ("create", "drop") and kind in ("table", "view", "index", "trigger"):
        i += 1
        clause = ("if", "not", "exists") if verb == "create" else ("if", "exists")
        if all(keyword(stmt, i + j) == word for j, word in enumerate(clause)):
            i += len(clause)
        schema, name, i = qualified_name(stmt, i)
        if name is None:
            return False
        if verb == "create":
            on, rel = None, "table"
            if kind in ("index", "trigger"):
                on = next((qualified_name(stmt, j + 1) for j in range(i, len(stmt))
                           if keyword(stmt, j) == "on"), None)
                if kind == "trigger" and keyword(stmt, i) == "instead":  # INSTEAD OF, right after the name
                    rel = "view"
            if tmp or schema == "temp" or (schema is None and on and temp_relation(on[0], on[1], (rel,))):
                if kind == "index" and not (on and temp_relation(on[0], on[1], ("table",))):
                    return False  # a temp index is on a temp table or fails (pre-review 26)
                if on and on[1] is not None:  # a CREATE may fail (its name taken, no such table): every table one of
                    owners[(kind, name)] = owners.get((kind, name), ()) + (  # them named since the name was last dropped
                        ("temp" if temp_relation(on[0], on[1], (rel,)) else on[0] or "main", on[1], rel),)  # may own it (P25-1)
                temp.add((kind, name))
                return True
            return False
        if schema is None and kind in ("table", "view") and (kind, name) not in temp and \
                ({"table": "view", "view": "table"}[kind], name) in temp:  # the other kind in temp (E3-1, D15-1)
            return any(("main", name, kind) in owner for owner in owners.values())
        target = (schema or ("temp" if (kind, name) in temp else "main"), name)  # DROP resolves temp first
        dropped = [o for o, owner in owners.items() if kind in ("table", "view") and target + (kind,) in owner]
        for o in dropped:  # dropping a table or view drops its temp triggers and indexes (and only those)
            owners[o] = tuple(c for c in owners[o] if c != target + (kind,))
            if not owners[o]:  # forgotten when no table it may belong to is left
                temp.discard(o)
                del owners[o]
        if schema == "temp" or (schema is None and (kind, name) in temp):
            temp.discard((kind, name))
            owners.pop((kind, name), None)
            return True
        return bool(dropped)  # drops temp triggers
    headers = {"user_version", "schema_version", "page_size", "journal_mode"}
    return pragma_write(stmt, headers, "temp")

def result_items(sql):
    """Top-level items of a SELECT's result list (None if it is no SELECT). The list ends at the outer FROM, at a clause
    keyword or at the end of the statement, as scenrun.c const_items reads it (Iteration 28 E3: SELECT (SELECT sum(v) FROM
    t), whose const item the runner vouches for, had no items here)."""
    if keyword(sql) != "select":
        return None
    items, depth = [], 0
    start = 1 + (keyword(sql, 1) in ("distinct", "all"))
    for i in range(start, len(sql)):
        token = sql[i]
        depth += (token == ("punct", "(")) - (token == ("punct", ")"))
        if depth == 0 and token == ("punct", ","):
            items.append(sql[start:i])
            start = i + 1
        elif depth == 0 and (from_clause(sql, i) or keyword(sql, i) in CLAUSE_END):
            items.append(sql[start:i])
            return items
    items.append(sql[start:])
    return items


def subquery_item(item):
    """A result item that is one whole parenthesized SELECT with its own FROM (not DISTINCT FROM)."""
    if item[:1] != [("punct", "(")] or keyword(item, 1) != "select":
        return False
    depth, own_from = 0, False
    for i, token in enumerate(item):
        depth += (token == ("punct", "(")) - (token == ("punct", ")"))
        if depth == 1 and from_clause(item, i):
            own_from = True
        if depth == 0:
            return own_from and i == len(item) - 1
    return False


def top_level_compound(sql):
    """Whether a UNION/INTERSECT/EXCEPT joins arms at the statement's own level."""
    depth = 0
    for i, token in enumerate(sql):
        depth += (token == ("punct", "(")) - (token == ("punct", ")"))
        if depth == 0 and keyword(sql, i) in ("union", "intersect", "except"):
            return True
    return False


def masked_flags(flags, sql):
    """abort-ok, positional and const=C, each at most once; C lists scalar-subquery result columns of a
    result list without * or t.* (which expand to a number of columns the text does not show), in a
    SELECT that is not compound (Iteration 21 E3: result_items sees only the first arm, and each arm
    has execution constants of its own). Indices are compared as numbers, as the runner reads them
    (leading zeros allowed, Iteration 21 E2: no int() of an unbounded digit string)."""
    keys = [f.split("=")[0] for f in flags]
    if len(set(keys)) != len(keys):
        return False
    for f in flags:
        m = re.fullmatch(r"const=([0-9]+(?:,[0-9]+)*)", f)  # ASCII digits, as the runner
        if f in ("abort-ok", "positional"):
            continue
        items = result_items(sql) if m and not top_level_compound(sql) else None
        cols = [int(d) if len(d) <= 9 else 10 ** 9 for d in (c.lstrip("0") or "0" for c in m.group(1).split(","))] if m else []
        if not items or len(set(cols)) != len(cols) or \
                not all(c < len(items) and subquery_item(items[c]) for c in cols):
            return False
        if any(item[-1:] == [("punct", "*")] and (len(item) == 1 or item[-2] == ("punct", ".")) for item in items):
            return False  # * and t.* expand to many result columns: C would name other columns
    return True


def check_file(path, text):
    errors = []
    api = path.name.startswith("api")
    safety = path.name == "api-safety.sql"
    scenario, names, label, body = None, set(), None, False
    prepared, started, masked, abortable, rebind, unrun = {}, set(), set(), set(), {}, set()
    temp, owners, saved, last = set(), {}, None, None
    in_txn = txn_ddl = counted = False
    steps, views = {}, {}  # steps since each started statement's start (SR28-4); view definitions by name (SR28-3)

    def err(n, msg):
        errors.append(f"{path.name}:{n}: {msg}")

    def helper_ban(n, stmt):  # api*.sql
        try:
            if helper_or_plan(stmt):
                err(n, "api scenario observes helper-dependent state or plans")
        except JoinDepth:
            err(n, f"a FROM clause nests more than {MAX_JOIN_DEPTH} join groups (SQLite 3.45.1 prepares 45; the "
                   "helper-observation check does not follow them)")

    def finish(n):
        if scenario is not None and label is None:
            err(n, f"scenario '{scenario}' has no requires: label")

    lines = text.split("\n")
    if lines[-1] == "":
        lines.pop()
    sql_lines = [[] if line.startswith("--") else token_lines(line)[0] for line in lines]
    for n, raw in enumerate(lines, 1):
        if "\0" in raw:
            err(n, "NUL byte (the runner stops reading the file at it)")
        if "\r" in raw:
            err(n, "carriage return (the runner splits on LF only; a CR stays in the line and, in a "
                   "scenario name, is rejected, so files must be LF)")
        line = raw.rstrip(" \t\r\f\v")  # the runner trims exactly these before reading a line
        if line.startswith("-- @"):  # the directive's own words and flags, not its SQL or literal
            region = (re.match(r"-- @prepare\s+[^:]*:\s*", line) or re.match(r"-- @bind\??\s+\S+\s+[0-9]+\s*", line)
                      or re.match(r".*", line)).group(0)
            if re.search(r"[^\S \t]", region):
                err(n, "directive with whitespace other than space or tab (the runner separates directive "
                       "words and flags at spaces and tabs only, so a form feed would hide a flag)")
        if line.startswith("-- scenario: "):
            finish(n)
            scenario = line[len("-- scenario: "):]  # unstripped: the runner validates these bytes
            if not re.fullmatch(r"[a-z0-9-]{1,128}", scenario) or scenario in names:
                err(n, f"bad, too long (>128) or duplicate scenario name '{scenario}'")
            names.add(scenario)
            label, body, prepared, started, masked, abortable, rebind, unrun = (
                None, False, {}, set(), set(), set(), {}, set())
            temp, owners, saved, last = set(), {}, None, None
            in_txn = txn_ddl = counted = False
            steps, views = {}, {}
            continue
        if scenario is None:
            if sql_lines[n - 1]:
                err(n, "SQL before the first scenario")
            continue
        if line.startswith("-- requires:"):
            if not LABEL.match(line) or label is not None or body:
                err(n, "requires: must be a single E1..E4 label before the scenario body")
            label = line
            continue
        if re.match(r"-- @prepare[ \t]", line):
            body, last = True, None
            m = PREPARE.match(line)
            if not m:
                err(n, "malformed @prepare (handle: 1-63 of [a-z0-9-], then ':' and the SQL)")
                continue
            name, sql = m.groups()
            stmts = statements(token_lines(sql)[0])
            if len(stmts) > 1:
                err(n, f"@prepare '{name}' holds more than one statement (the runner stops)")
            sql = stmts[0] if stmts else []
            if name in prepared:
                err(n, f"statement '{name}' prepared twice")
            elif len(prepared) == MAX_PREPARED:
                err(n, f"more than {MAX_PREPARED} statements prepared at once")
            started.discard(name)
            if not sql:  # EMPTY: no statement, but the handle stays declared until its @finalize
                prepared[name] = sql
                continue
            if api:
                helper_ban(n, sql)
            if keyword(sql) == "explain":
                err(n, EXPLAIN_MSG)
            if temp_cache_size_read(sql):
                err(n, TEMP_CACHE_MSG)
            if not retained(sql) or or_rollback(sql):
                err(n, f"retained statement '{name}' must be a query, a frozen PRAGMA read or DML "
                       "without OR ROLLBACK (run DDL, transaction control and header writes as SQL lines)")
            if keyword(sql) == "pragma":
                unrun.add(name)
            prepared[name] = sql
            continue
        if line.startswith("-- @"):
            body, prev, last = True, last, None
            m = DIRECTIVE.match(line)
            if not m or m.group(1) not in ARGS:
                err(n, f"unknown or malformed directive: {line}")
                continue
            verb, name, rest = m.group(1), m.group(2), m.group(3).split()
            last = (verb, name)
            if name not in prepared:
                err(n, f"directive on unknown or finalized statement '{name}'")
                continue
            sql = prepared[name]
            if not sql and verb != "finalize":
                err(n, f"@{verb} on '{name}', whose @prepare holds no statement (only @finalize releases it)")
                continue
            want = ARGS[verb]
            if want == "literal":
                rest = m.group(3).strip().split(None, 1)
                if len(rest) != 2 or not re.fullmatch(r"[0-9]{1,9}", rest[0]):
                    err(n, f"@{verb} takes a parameter index and an SQL literal")
            elif want is not None and len(rest) != want:
                err(n, f"@{verb} takes {want} argument(s)")
            if name in rebind and verb not in ("finalize", "params", "bind?"):
                state, index = rebind[name]
                if verb == "reset":
                    rebind[name] = ("bind", index)
                elif state == "bind" and (verb == "clear" or (verb == "bind" and rest[:1] and
                                                              re.fullmatch(r"[0-9]{1,9}", rest[0]) and int(rest[0]) == index)):
                    del rebind[name]
                else:
                    err(n, f"after @bind? '{name}' is reset and parameter {index} bound again before @{verb}")
            if verb == "bind?":
                if not safety:
                    err(n, "masked directives are allowed only in api-safety.sql")
                if name not in started or prev != ("step", name):
                    err(n, f"@bind? on '{name}' not directly after its compared @step")
                rebind[name] = ("reset", int(rest[0]) if rest and re.fullmatch(r"[0-9]{1,9}", rest[0]) else -1)  # by value: 01 is 1
            if verb in ("step", "run") and unrun and keyword(sql) in DML:
                err(n, f"retained DML '{name}' runs before the first execution of PRAGMA "
                       f"{', '.join(sorted(unrun))} (that execution would be unspecified)")
            if verb in ("step", "run", "step?", "drain?", "finalize"):
                unrun.discard(name)
            if verb in ("step", "step?", "drain?") and keyword(sql) in ("select", "values") \
                    and top_level_from(sql) and not top_level_words(sql, "order", "by"):
                err(n, f"partially stepped statement '{name}' has no ORDER BY")  # (Iteration 21 E3) its own
                # ORDER BY, not a subquery's; DML ends in one step, PRAGMA rows and a VALUES list alone are
                # ordered -- a compound led by VALUES with an arm that reads a table is not (Iteration 22 E3)
            if verb == "clear" and not safety and name in started:
                err(n, f"@clear on started '{name}' (the rest of its execution is unspecified)")
            if verb in ("step?", "drain?"):
                if not safety:
                    err(n, "masked directives are allowed only in api-safety.sql")
                if not masked_flags(rest, sql):
                    err(n, f"@{verb} takes only the flags abort-ok, positional and const=C "
                           "(C lists result columns that are whole parenthesized subqueries with their own FROM)")
                if "abort-ok" in rest and name not in abortable:
                    err(n, "abort-ok only right after a ROLLBACK of DDL, a temp schema/header change "
                           "or a clear of this statement, for an execution started before it")
                if name not in started:
                    err(n, f"masked directive on '{name}' without a compared @step starting the execution")
                if verb == "step?":
                    masked.add(name)
                    steps[name] = steps.get(name, 0) + 1
                else:
                    masked.discard(name)
                    started.discard(name)
            elif name in masked and verb not in ("reset", "run", "finalize"):
                err(n, f"@{verb} on '{name}' while it is masked (drain it first)")
            elif verb == "step":
                steps[name] = steps.get(name, 0) + 1 if name in started else 1
                started.add(name)
            elif verb == "clear" and name in started:
                abortable.add(name)
            if verb in ("step", "run"):
                abortable.clear()  # a compared execution, of this statement or another, ends every eligibility
            if verb in ("reset", "run", "finalize", "drain?"):
                abortable.discard(name)
            if verb in ("reset", "run", "finalize"):
                masked.discard(name)
                started.discard(name)
            if verb in ("reset", "run", "finalize", "drain?"):
                steps.pop(name, None)
            if verb == "finalize":
                del prepared[name]
                rebind.pop(name, None)  # no statement is left to rebind (Iteration 25 E2-R2)
            continue
        if not sql_lines[n - 1]:
            continue
        body, last = True, None
        for name in rebind:
            err(n, f"SQL before '{name}' is reset and rebound after @bind?")
        for name in sorted(unrun):
            err(n, f"SQL before the first execution of retained PRAGMA '{name}' (its first execution "
                   "may report the state at preparation: unspecified)")
        for pos, stmt in enumerate(statements(sql_lines[n - 1])):
            first = keyword(stmt)
            tail = pos > 0  # the runner skips the rest of a line after a prepare error: this one may never run
            if api:
                helper_ban(n, stmt)
            if not api and first == "explain":
                err(n, EXPLAIN_MSG)
            if first in ("savepoint", "release") or (first == "rollback" and has_words(stmt, "to")):
                err(n, "SQL savepoints are outside the frozen surface")
            if temp_cache_size_read(stmt):
                err(n, TEMP_CACHE_MSG)
            if in_txn and pragma_write(stmt, {"page_size"}):
                err(n, "page_size write inside a transaction (the runner's own reads open a read transaction there in "
                       "V2-V5, and in L after an error, which pins page 1: the write takes effect in V0 only -- peer 49 it28pre)")
            if (view := created_view(stmt)) is not None:
                views.setdefault(view, []).append(stmt)  # where it may not run too (fail-closed)
            if pragma_write(stmt, {"writable_schema"}):  # peer 49 SR26d H01, H13
                err(n, "writable_schema write: SQL may then write a schema O2 cannot read, or a name holding a line "
                       "feed (outside the frozen surface)")
            cookie_write = pragma_write(stmt, {"schema_version"})
            if prepared and cookie_write:
                err(n, "schema_version write while statements are prepared (a reused cookie makes "
                       "them run an obsolete program: documented misuse)")
            if masked and first == "drop":
                err(n, "DROP while a statement is masked (its activity is unspecified)")
            ddl_rollback = in_txn and txn_ddl and (first == "rollback" or or_rollback(stmt))
            temp_changed = temp_change(stmt, *((set(temp), dict(owners)) if tail and first == "drop" else (temp, owners)))
            if (ddl_rollback or temp_changed) and started and not safety:
                err(n, "ROLLBACK of DDL or temp schema/header change while a statement is started "
                       "(the rest of its execution is unspecified: api-safety.sql)")
            abortable = set(started) if ddl_rollback or temp_changed else set()
            if ddl_rollback and saved:  # a rolled-back DROP restores temp objects (kept as a union, and each one's
                temp |= saved[0]        # owners: the ROLLBACK may not have run -- Iteration 26 E3-1)
                owners.update(union_owners(owners, saved[1]))
            if first == "begin":  # a BEGIN inside a transaction fails: it neither ends it nor forgets its DDL
                if in_txn is not True:  # where the transaction may have ended, it may start one: the snapshot keeps
                    now = (set(temp), dict(owners))  # both states (delta 16 D16-1, Iteration 26 E3-2)
                    if in_txn == MAYBE and saved:
                        now = (now[0] | saved[0], union_owners(now[1], saved[1]))
                    else:
                        txn_ddl = False
                    in_txn, saved = MAYBE if tail else True, now
            elif first in ("commit", "end", "rollback") and not tail and (
                    first == "rollback" or not any(writer(prepared[s], counted, journal_readers(views), steps.get(s, 1))
                                                   for s in started)):
                in_txn, saved = False, None
            elif first in ("commit", "end", "rollback") or or_rollback(stmt):
                in_txn = in_txn and MAYBE  # it may not run, or not end the transaction (no conflict; a COMMIT
                # while a started writer may still run fails with SQLITE_BUSY: peer 49 it27pre)
            elif first in ("create", "drop", "alter") or cookie_write:
                txn_ddl = txn_ddl or bool(in_txn)
            counted = counted or pragma_write(stmt, {"count_changes"})  # any schema, any value, even where it may not run
    finish("eof")
    return errors


SELF_TESTS = {
    "const on a compound SELECT (Iteration 21 E3)": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
        "-- @prepare s: SELECT x, v, (SELECT sum(v) FROM t) FROM t UNION ALL SELECT x, v, v FROM t ORDER BY 1\n"
        "-- @step s\nUPDATE t SET v = v + 1;\n-- @drain? s const=2\n"),
    "a subquery's ORDER BY for an unordered outer query (Iteration 21 E3)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x, v);\n"
        "-- @prepare s: SELECT x, (SELECT v FROM t ORDER BY v LIMIT 1) FROM t\n-- @step s\n"),
    "PRAGMA page_count in api.sql (Iteration 21 E3)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n-- @prepare s: PRAGMA page_count\n-- @run s\n"),
    "pragma_freelist_count in api.sql (Iteration 21 E3)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nSELECT * FROM pragma_freelist_count();\n"),
    "drop of a table with a remaining temp trigger beside a started statement (Iteration 21 E3)": (
        "api.sql", "-- scenario: a\n-- requires: E4\nCREATE TABLE q(x);\nCREATE TABLE r(x);\n"
        "CREATE TEMP TRIGGER g1 AFTER INSERT ON q BEGIN SELECT 1; END;\n"
        "CREATE TEMP TRIGGER g2 AFTER INSERT ON q BEGIN SELECT 1; END;\nDROP TRIGGER g1;\n"
        "-- @prepare s: SELECT 1\n-- @step s\nDROP TABLE q;\n"),
    "rebind of another parameter after a masked bind (Iteration 21 E2, by value)": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x, ?1, ?2 FROM t ORDER BY x\nDROP TABLE t;\n-- @step s\n-- @bind? s 01 7\n"
        "-- @reset s\n-- @bind s 2 7\n-- @run s\n"),
    "const index out of range in many digits (Iteration 21 E2)": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
        "-- @prepare s: SELECT x, (SELECT sum(v) FROM t) FROM t ORDER BY x\n-- @step s\n"
        "-- @drain? s const=" + "9" * 5000 + "\n"),
    "missing label": ("api.sql", "-- scenario: a\nCREATE TABLE t(x);\n"),
    "unknown directive": ("api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n-- @jump s\n"),
    "unknown statement": ("api.sql", "-- scenario: a\n-- requires: E2\n-- @step s\n"),
    "finalized statement": ("api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n"
                            "-- @finalize s\n-- @step s\n"),
    "no order by": ("api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n"
                    "-- @prepare s: SELECT x FROM t\n-- @step s\n"),
    "schema observed": ("api.sql", "-- scenario: a\n-- requires: E2\nSELECT name FROM sqlite_schema;\n"),
    "plan observed": ("api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: EXPLAIN SELECT 1\n"),
    "masked in api.sql": ("api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n-- @step? s\n"),
    "const on a table column": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
        "-- @prepare s: SELECT x, v, (SELECT sum(v) FROM t) FROM t ORDER BY x\n-- @step s\n"
        "-- @drain? s const=1\n"),
    "groups flag of v12": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
        "-- @prepare s: SELECT x, v, (SELECT sum(v) FROM t) FROM t ORDER BY x\n-- @step s\n"
        "-- @drain? s groups=0+1,2\n"),
    "masked bind in api.sql": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x, ?1 FROM t ORDER BY x\n-- @step s\n-- @bind? s 1 2\n"),
    "masked bind without a started execution": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x, ?1 FROM t ORDER BY x\n-- @bind? s 1 2\n"),
    "masked bind after a row": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x, ?1 FROM t ORDER BY x\n-- @step s\nINSERT INTO t VALUES(1);\n"
        "-- @bind? s 1 2\n"),
    "consecutive masked binds": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x, ?1, ?2 FROM t ORDER BY x\nDROP TABLE t;\n-- @step s\n-- @bind? s 1 11\n"
        "-- @bind? s 2 21\n-- @reset s\n-- @bind s 2 21\n"),
    "retained header write in call form": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare w: PRAGMA temp.user_version(7)\n"),
    "temp header write in call form beside a started statement": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nPRAGMA temp.user_version(3);\n"),
    "const on an expression around a subquery": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
        "-- @prepare s: SELECT x, (SELECT 60) + v FROM t ORDER BY x\n-- @step s\n-- @drain? s const=1\n"),
    "const on a subquery without FROM": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
        "-- @prepare s: SELECT x, (SELECT t.v) FROM t ORDER BY x\n-- @step s\n-- @drain? s const=1\n"),
    "quoted end in a trigger body": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nBEGIN;\nCREATE TABLE u(y);\n"
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT CASE WHEN 1 THEN 1 ELSE 2 END AS \"end\"; "
        "SELECT 2; END;\nROLLBACK;\n"),
    "SQL before the first execution of a retained PRAGMA": (
        "catalog.sql", "-- scenario: a\n-- requires: E2\n-- @prepare p: PRAGMA index_list(t)\n"
        "CREATE TABLE t(x UNIQUE);\n-- @run p\n"),
    "retained DML before the first execution of a retained PRAGMA": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n-- @prepare q: PRAGMA user_version\n"
        "-- @prepare i: INSERT INTO t VALUES(1)\n-- @run i\n-- @run q\n"),
    "schema_version write while a statement is prepared": (
        "catalog.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x FROM t\nPRAGMA schema_version = 1;\n"),
    "SQL between a masked bind and its rebinding": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x, ?1 FROM t ORDER BY x\n-- @step s\n-- @bind? s 1 2\n"
        "CREATE TABLE u(y);\n-- @reset s\n-- @bind s 1 2\n"),
    "run after a masked bind without rebinding": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x, ?1 FROM t ORDER BY x\n-- @step s\n-- @bind? s 1 2\n-- @reset s\n"
        "-- @run s\n"),
    "retained temp DDL": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare d: CREATE TEMP TABLE z(a)\n-- @prepare s: SELECT x FROM t ORDER BY x\n"
        "-- @step s\n-- @run d\n"),
    "retained rollback": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare r: ROLLBACK\n"),
    "retained OR ROLLBACK": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE k(a PRIMARY KEY);\n"
        "-- @prepare i: INSERT OR ROLLBACK INTO k VALUES(1)\n"),
    "retained savepoint": ("api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SAVEPOINT x\n"),
    "abort-ok after a compared step restarted the execution": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1);\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n"
        "CREATE TEMP TABLE z(a);\n-- @step s\n-- @step s\n-- @drain? s abort-ok\n"),
    "rollback of DDL after a trigger body with CASE": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nBEGIN;\nCREATE TABLE u(y);\n"
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT CASE WHEN 1 THEN 1 END; SELECT 2; END;\n"
        "ROLLBACK;\n"),
    "temp trigger on a table restored by rollback": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "CREATE TEMP TABLE z(a);\nBEGIN;\nDROP TABLE z;\nROLLBACK;\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n"
        "CREATE TRIGGER zz AFTER INSERT ON z BEGIN SELECT 1; END;\n"),
    "abort-ok on an execution started after the rollback": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\nBEGIN;\nCREATE TABLE u(y);\nROLLBACK;\n"
        "-- @step s\n-- @drain? s abort-ok\n"),
    "abort-ok after other SQL": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nCREATE TEMP TABLE z(a);\n"
        "SELECT 1;\n-- @drain? s abort-ok\n"),
    "temp change beside a started statement": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "CREATE TEMP TABLE z(a);\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n"
        "CREATE INDEX za ON z(a);\n"),
    "temp header write beside a started statement": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nPRAGMA temp.user_version = 1;\n"),
    "drop of a table with temp triggers beside a started statement": (
        "catalog.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "CREATE TABLE q(y);\nCREATE TEMP TRIGGER tq AFTER INSERT ON q BEGIN SELECT 1; END;\n"
        "-- @prepare s: SELECT 1 AS k ORDER BY k\n-- @step s\nDROP TABLE q;\n"),
    "rollback of DDL beside a started statement": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "CREATE TABLE k(a PRIMARY KEY);\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n"
        "BEGIN;\nCREATE TABLE u(y);\nINSERT OR ROLLBACK INTO k VALUES(1);\n"),
    "clear of a started statement": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x, ?1 FROM t ORDER BY x\n-- @step s\n-- @clear s\n"),
    "abort-ok without schema rollback": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\nBEGIN;\nINSERT INTO t VALUES(1);\nROLLBACK;\n"
        "-- @drain? s abort-ok\n"),
    # pre-review 26: the transaction the checker tracks follows what may run
    "a ROLLBACK of DDL beside a started statement after a nested BEGIN, which fails (pre-review 26)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nBEGIN;\nCREATE TABLE u(y);\nBEGIN;\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nROLLBACK;\n"),
    "a ROLLBACK of DDL beside a started statement after one that followed a failing statement on its line (pre-review 26)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nBEGIN;\nCREATE TABLE u(y);\n"
        "INSERT INTO nosuch VALUES(1); ROLLBACK;\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nROLLBACK;\n"),
    "an index on a temp table whose DROP followed a failing statement on its line (pre-review 26)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE q(x);\nCREATE TEMP TABLE q(x);\nCREATE TABLE t(x);\n"
        "INSERT INTO nosuch VALUES(1); DROP TABLE temp.q;\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n"
        "CREATE INDEX i ON q(x);\n"),
    "sql savepoint": ("api.sql", "-- scenario: a\n-- requires: E1\nBEGIN;\nSAVEPOINT a;\nROLLBACK TO a;\n"),
    "masked without a started execution": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\nINSERT INTO t VALUES(1);\n-- @drain? s\n"),
    "compared step while masked": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nINSERT INTO t VALUES(1);\n"
        "-- @step? s\n-- @step s\n"),
    "drop while masked": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "CREATE TABLE u(y);\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n"
        "INSERT INTO t VALUES(1);\n-- @step? s\nDROP TABLE u;\n"),
    "duplicate scenario": ("catalog.sql", "-- scenario: a\n-- requires: E1\n-- scenario: a\n-- requires: E1\n"),
    "quoted schema_version write while prepared": (
        "catalog.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n"
        'PRAGMA "schema_version"(7);\n'),
    "commented schema_version write while prepared": (
        "catalog.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n"
        "PRAGMA /* c */ schema_version=7;\n"),
    "quoted temp header write beside a started statement": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n-- @step s\n"
        'PRAGMA "temp"."user_version"(7);\n'),
    "quoted semicolon in a trigger before DDL rollback": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nBEGIN;\n"
        'CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1 AS "end;x"; SELECT 2; END;\n'
        "ROLLBACK;\n"),
    "commented end in a trigger before DDL rollback": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nBEGIN;\n"
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1 /* end */; SELECT 2; END;\n"
        "ROLLBACK;\n"),
    "const with only a quoted FROM": (
        "api-safety.sql", '-- scenario: a\n-- requires: E3\nCREATE TABLE t(x, "from");\n'
        '-- @prepare s: SELECT x, (SELECT t."from") FROM t ORDER BY x\n-- @step s\n'
        "-- @drain? s const=1\n"),
    "string end cannot hide DDL rollback": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n-- @step s\n"
        "BEGIN; CREATE TABLE t(x); SELECT 'end;'; ROLLBACK;\n"),
    "const with only a nested FROM": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x, (SELECT (SELECT max(x) FROM t)) FROM t ORDER BY x\n"
        "-- @step s\n-- @drain? s const=1\n"),
    "const with only a commented FROM": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x, (SELECT t.x /* FROM t */) FROM t ORDER BY x\n"
        "-- @step s\n-- @drain? s const=1\n"),
    "const on an aliased subquery": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x, (SELECT max(x) FROM t) AS total FROM t ORDER BY x\n"
        "-- @step s\n-- @drain? s const=1\n"),
    "comment cannot supply ORDER BY": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x FROM t /* ORDER BY x */\n-- @step s\n"),
    "quoted identifier cannot supply ORDER BY": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n"
        '-- @prepare s: SELECT x AS "order by" FROM t\n-- @step s\n'),
    "retained commented OR ROLLBACK": (
        "api.sql", "-- scenario: a\n-- requires: E2\n"
        "-- @prepare s: INSERT OR /* c */ ROLLBACK INTO t VALUES(1)\n"),
    "comment before a savepoint": (
        "api.sql", "-- scenario: a\n-- requires: E1\n/* c */ SAVEPOINT a;\n"),
    "comment before DDL in a rolled-back transaction": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n-- @step s\n"
        "BEGIN; /* c */ CREATE TABLE t(x); ROLLBACK;\n"),
    "escaped temp name used by an index": (
        "api.sql", '-- scenario: a\n-- requires: E2\nCREATE TEMP TABLE "a""b"(x);\n'
        "-- @prepare s: SELECT 1\n-- @step s\n"
        'CREATE INDEX z ON [a"b](x);\n'),
    "quoted temp schema tracked through rollback": (
        "api.sql", '-- scenario: a\n-- requires: E2\nCREATE TABLE "TeMp".`z`(x);\n'
        'BEGIN; DROP TABLE [temp]."z"; ROLLBACK;\n'
        "-- @prepare s: SELECT 1\n-- @step s\nDROP TABLE z;\n"),
    "comment before DROP while masked": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n"
        "-- @step s\n-- @step? s\n/* c */ DROP TABLE t;\n"),
    "commented plan observation": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT x FROM t INDEXED /* c */ BY tx;\n"),
    "unquoted end as a name in a trigger body before DDL rollback": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nCREATE TABLE u(y, \"end\");\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nBEGIN;\n"
        "CREATE TRIGGER tr AFTER INSERT ON u BEGIN UPDATE u SET end = 1; END;\nROLLBACK;\n"),
    "block comment continued on the next line hides a cookie write": (
        "catalog.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n"
        "/* the runner executes every line\nPRAGMA schema_version=7;\n*/\n"),
    "block comment continued on the next line hides a savepoint": (
        "api.sql", "-- scenario: a\n-- requires: E1\n/* c\nSAVEPOINT a;\n"),
    "quoted helper name observed": (
        "api.sql", '-- scenario: a\n-- requires: E2\nSELECT name FROM "sqlite_schema";\n'),
    "form feed is no line break": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT 'a\f'; SAVEPOINT s;\n"),
    "carriage return is no line break": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT 'a\r'; SAVEPOINT s;\n"),
    "byte-order mark starting a token is whitespace": (
        "api.sql", "-- scenario: a\n-- requires: E2\n\ufeffSAVEPOINT s;\n"),
    "NUL byte": ("api.sql", "-- scenario: a\n-- requires: E2\nSELECT 1;\0\n"),
    "carriage return (CRLF line endings)": ("api.sql", "-- scenario: a\r\n-- requires: E2\r\nSELECT 1;\r\n"),
    "trigger body end after EXPLAIN hides a DDL rollback": (
        "catalog.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n-- @prepare s: SELECT x FROM t ORDER BY x\n"
        "-- @step s\nBEGIN;\nCREATE TABLE u(y);\n"
        "EXPLAIN CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END; ROLLBACK;\n"),
    "string literal naming a schema table": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT name FROM 'sqlite_schema';\n"),
    "string literals naming a temp header write": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1\n-- @step s\n"
        "PRAGMA 'temp'.'user_version' = 5;\n"),
    "scenario name longer than 128 bytes": (
        "api.sql", "-- scenario: " + "a" * 129 + "\n-- requires: E2\nSELECT 1;\n"),
    "helper named by a string in the second FROM item": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x FROM t, 'sqlite_schema'\n-- @step s\n"),
    "helper written through a string table name after INTO": (
        "api.sql", "-- scenario: a\n-- requires: E2\nINSERT INTO 'sqlite_stat1' VALUES(1, 2, 3);\n"),
    "helper index list read through a quoted PRAGMA name": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nPRAGMA 'index_list'(t);\n"),
    "helper named by a string inside a parenthesized FROM group": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT name FROM ('sqlite_schema');\n"),
    "helper named by a string in a derived table's FROM": (
        "api.sql", "-- scenario: a\n-- requires: E3\nSELECT name FROM (SELECT name FROM 'sqlite_schema') z;\n"),
    "scenario name after two spaces (the runner validates the raw name)": (
        "api.sql", "-- scenario:  a\n-- requires: E1\nCREATE TABLE t(x);\n"),
    "form feed separating directive flags": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n-- @drain? s\x0cpositional\n"),
    "helper named after a '?' parameter glued to FROM (?NNN takes digits only)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT ?FROM 'sqlite_schema';\n"),
    "helper read after a parameter suffix holding a comment opener": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT $p(/*), name FROM 'sqlite_schema';\n"),
    "helper table named by a string after IN": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\n"
        "SELECT ('table','t','t',2,'CREATE TABLE t(x)') IN 'sqlite_schema';\n"),
    "helper index named directly": (
        "api.sql", "-- scenario: a\n-- requires: E1\nCREATE TABLE t(x);\nDROP INDEX IF EXISTS __h_t_0;\n"),
    "helper index named by a string after REINDEX": (
        "api.sql", "-- scenario: a\n-- requires: E1\nCREATE TABLE t(x);\nREINDEX '__h_t_0';\n"),
    "statement handle longer than 63 bytes (the runner compares handles whole up to 63)": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare " + "s" * 64 + ": SELECT 1\n"),
    "statement handle outside [a-z0-9-]": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare S: SELECT 1\n-- @step S\n"),
    "33 statements prepared at once": (
        "api.sql", "-- scenario: a\n-- requires: E2\n" + "".join(f"-- @prepare s{k}: SELECT {k}\n" for k in range(33))),
    "EXPLAIN QUERY PLAN in catalog.sql (stage E5, no T0c label)": (
        "catalog.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nEXPLAIN QUERY PLAN SELECT x FROM t;\n"),
    "form feed between the bind index and its literal": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT ?1\n-- @bind s 1\x0c'x'\n"),
    "helper index named by a string after IF NOT EXISTS": (
        "api.sql", "-- scenario: a\n-- requires: E1\nCREATE TABLE t(x);\n"
        "CREATE UNIQUE INDEX IF NOT EXISTS '__h_t_0' ON t(x);\n"),
    "helper named by a string after a vertical tab inside a whitespace run": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\nSELECT x FROM t, \x0b'sqlite_schema';\n"),
    "non-ASCII digit in const= (the runner reads ASCII digits only)": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\nINSERT INTO t VALUES(1),(2);\n"
        "-- @prepare s: SELECT x, (SELECT sum(x) FROM t) FROM t ORDER BY x\n-- @step s\n-- @drain? s const=\u0661\n"),
    "abort-ok after a main CREATE TABLE whose name a temp table shadows": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TEMP TABLE t(x);\nCREATE TABLE u(x INTEGER PRIMARY KEY);\n"
        "INSERT INTO u VALUES(1),(2),(3);\n-- @prepare s: SELECT x FROM u ORDER BY x\n-- @step s\nCREATE TABLE t(x);\n"
        "-- @drain? s abort-ok positional\n"),
    "abort-ok after an expression naming a rollback column (not an OR ROLLBACK clause)": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(rollback);\nINSERT INTO t VALUES(0);\n"
        "CREATE TABLE u(x INTEGER PRIMARY KEY);\nINSERT INTO u VALUES(1),(2),(3);\n-- @prepare s: SELECT x FROM u ORDER BY x\n"
        "-- @step s\nBEGIN;\nCREATE TABLE n(y);\nSELECT 1 OR rollback FROM t;\n-- @drain? s abort-ok positional\n"),
    "temp change after a failed DROP VIEW of a temp table": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TEMP TABLE z(x);\nDROP VIEW z;\n-- @prepare s: SELECT 1\n"
        "-- @step s\nCREATE INDEX zx ON z(x);\n"),
    # Iteration 20
    "two statements in one @prepare": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: SELECT 1; SELECT 2\n-- @step s\n"),
    "ORDER BY of a second @prepare statement taken for the first's": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\n"
        "-- @prepare s: SELECT x FROM t; SELECT 1 ORDER BY 1\n-- @step s\n"),
    "directive on a handle whose @prepare holds no statement": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: /* nothing */\n-- @step s\n"),
    "EMPTY handle prepared again before its @finalize": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare s: -- nothing\n-- @prepare s: SELECT 1\n"),
    "33rd handle counting an EMPTY one": (
        "api.sql", "-- scenario: a\n-- requires: E2\n-- @prepare e: ;\n"
        + "".join(f"-- @prepare s{k}: SELECT {k}\n" for k in range(32))),
    "const= beside a * result column": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
        "-- @prepare s: SELECT *, (SELECT sum(v) FROM t) FROM t ORDER BY x\n-- @step s\n-- @drain? s const=1\n"),
    "const= beside a t.* result column": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
        "-- @prepare s: SELECT (SELECT sum(v) FROM t), main.t.* FROM t ORDER BY x\n-- @step s\n-- @drain? s const=0\n"),
    "abort-ok after a compared step of another statement": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @prepare u: SELECT 1\n"
        "-- @step s\nCREATE TEMP TABLE z(a);\n-- @step u\n-- @drain? s abort-ok\n"),
    "abort-ok after a run of another statement": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @prepare u: INSERT INTO t VALUES(9)\n"
        "-- @step s\nCREATE TEMP TABLE z(a);\n-- @run u\n-- @drain? s abort-ok\n"),
    "VALUES-leading compound with a table arm, partially stepped without ORDER BY (Iteration 22 E3)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nINSERT INTO t VALUES(1),(2);\n"
        "-- @prepare s: VALUES(0) UNION ALL SELECT x FROM t\n-- @step s\n-- @step s\n"),
    "const= on a subquery whose only FROM is IS DISTINCT FROM (Iteration 22 E3)": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\n-- @prepare s: SELECT x, (SELECT 1 IS DISTINCT FROM 2) FROM t ORDER BY x\n"
        "-- @step s\n-- @drain? s const=1 positional\n"),
    "drop of main.q that drops a temp trigger kept across DROP TABLE temp.q (Iteration 22 D12-2)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE q(x);\nCREATE TEMP TABLE q(x);\n"
        "CREATE TEMP TRIGGER g AFTER INSERT ON main.q BEGIN SELECT 1; END;\nDROP TABLE temp.q;\n"
        "-- @prepare s: SELECT 1\n-- @step s\nDROP TABLE main.q;\n"),
    "drop of a temp table's index beside a started statement (Iteration 22 E3 control)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TEMP TABLE q(x);\nCREATE INDEX i ON q(x);\n"
        "-- @prepare s: SELECT 1\n-- @step s\nDROP INDEX i;\n"),
    "pragma_page_count named as a relation (Iteration 22 D12-4 control)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT * FROM main.pragma_page_count;\n"),
    "pragma_index_list as a relation (Iteration 23 E3-3 control)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nCREATE INDEX i ON t(x);\n"
        "SELECT name FROM pragma_index_list('t') ORDER BY name;\n"),
    "PRAGMA index_xinfo (Iteration 23 E3-3 control)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(x);\nCREATE INDEX i ON t(x);\nPRAGMA index_xinfo(i);\n"),
    "pragma_page_count named after IN (pre-review 23 F5)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\nSELECT x FROM t WHERE x IN pragma_page_count ORDER BY x;\n"),
    "a schema-qualified pragma_freelist_count() after NOT IN (pre-review 23 F5)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\n"
        "SELECT x FROM t WHERE x NOT IN main.pragma_freelist_count() ORDER BY x;\n"),
    "abort-ok after dropping a main table a temp one matches only in non-ASCII case": (
        "api-safety.sql", "-- scenario: a\n-- requires: E2\nCREATE TEMP TABLE \"\u00c4\"(x);\nCREATE TABLE \"\u00e4\"(x);\n"
        "CREATE TABLE t(x INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2);\n"
        "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\nDROP TABLE \"\u00e4\";\n-- @drain? s abort-ok\n"),
    "a pragma relation joined after an ON predicate with a qualified join-keyword column (delta 14 D14-4)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(left);\nINSERT INTO t VALUES(0);\n"
        "SELECT p.name FROM t a JOIN t b ON a.left IN (0,1) JOIN pragma_index_list('t') p ON 1 ORDER BY p.name;\n"),
    "a pragma relation joined after an ON predicate with a bare join-keyword column (pre-review 25 P25-3)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(left);\nCREATE TABLE u(x);\n"
        "SELECT p.name FROM t a JOIN u b ON left IN (0,1) JOIN pragma_index_list('t') p ON 1 ORDER BY p.name;\n"),
    "dropping the table of a temp trigger whose first CREATE failed, beside a started statement (pre-review 25 P25-1)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE r(x);\nCREATE TABLE t(a INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\nCREATE TEMP TRIGGER g AFTER INSERT ON q BEGIN SELECT 1; END;\n"
        "CREATE TEMP TRIGGER g AFTER INSERT ON r BEGIN SELECT 1; END;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE r;\n-- @step s\n"),
    "dropping a table beside a started statement after a failed DROP VIEW of it (self-review 25 SR25-1)": (
        "api.sql", "-- scenario: a\n-- requires: E4\nCREATE TABLE t(a INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2);\n"
        "CREATE TABLE q(x);\nCREATE TEMP TRIGGER g AFTER INSERT ON q BEGIN SELECT 1; END;\nDROP VIEW q;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE q;\n-- @step s\n"),
    "dropping a view beside a started statement after a failed DROP TABLE of it (SR25-1)": (
        "api.sql", "-- scenario: a\n-- requires: E4\nCREATE TABLE t(a INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2);\n"
        "CREATE VIEW v AS SELECT 1 AS x;\nCREATE TEMP TRIGGER gv INSTEAD OF INSERT ON v BEGIN SELECT 1; END;\nDROP TABLE v;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP VIEW v;\n-- @step s\n"),
    "dropping a temp index beside a started statement after a failed DROP VIEW of its table (SR25-1)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE t(a INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2);\n"
        "CREATE TEMP TABLE q(x);\nCREATE INDEX i ON q(x);\nDROP VIEW temp.q;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP INDEX i;\n-- @step s\n"),
    # Iteration 25
    "dropping a main table beside a started statement after a DROP TABLE a temp view failed (E3-1, D15-1)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE q(x);\nCREATE TABLE t(a INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\nCREATE TEMP VIEW q AS SELECT 1 AS x;\n"
        "CREATE TEMP TRIGGER g AFTER INSERT ON main.q BEGIN SELECT 1; END;\nDROP TABLE q;\nDROP VIEW temp.q;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE main.q;\n-- @step s\n"),
    "dropping a main view beside a started statement after a DROP VIEW a temp table failed (E3-1)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE VIEW v AS SELECT 1 AS x;\nCREATE TABLE t(a INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\nCREATE TEMP TABLE v(x);\n"
        "CREATE TEMP TRIGGER gv INSTEAD OF INSERT ON main.v BEGIN SELECT 1; END;\nDROP VIEW v;\nDROP TABLE temp.v;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP VIEW main.v;\n-- @step s\n"),
    "a DROP TABLE beside a started statement past a temp view whose CREATE failed (the name a temp index's)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE q(x);\nCREATE TABLE t(a INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\nCREATE TEMP TABLE w(y);\nCREATE INDEX temp.q ON w(y);\n"
        "CREATE TEMP VIEW q AS SELECT 1 AS x;\nCREATE TEMP TRIGGER g AFTER INSERT ON main.q BEGIN SELECT 1; END;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE q;\n-- @step s\n"),
    # self-review 26
    "a DROP TABLE beside a started statement of the table a bare-ON temp trigger is on, past a temp view whose CREATE failed (SR26-1)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE q(x);\nCREATE TABLE t(a INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\nCREATE TEMP TABLE w(y);\nCREATE INDEX temp.q ON w(y);\n"
        "CREATE TEMP VIEW q AS SELECT 1 AS x;\nCREATE TEMP TRIGGER g AFTER INSERT ON q BEGIN SELECT 1; END;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE q;\n-- @step s\n"),
    "a DROP VIEW beside a started statement of the view a bare-ON INSTEAD OF trigger is on, past a temp table whose CREATE failed (SR26-1)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE VIEW q AS SELECT 1 AS x;\nCREATE TABLE t(a INTEGER PRIMARY KEY);\n"
        "INSERT INTO t VALUES(1),(2);\nCREATE TEMP TABLE w(y);\nCREATE INDEX temp.q ON w(y);\nCREATE TEMP TABLE q(z);\n"
        "CREATE TEMP TRIGGER g INSTEAD OF INSERT ON q BEGIN SELECT 1; END;\n"
        "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP VIEW q;\n-- @step s\n"),
    "a skipped ROLLBACK's restore keeps the trigger's current owner (Iteration 26 E3-1)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE a(x);\nCREATE TABLE b(x);\nCREATE TABLE r(x,v);\n"
        "CREATE TEMP TRIGGER g AFTER INSERT ON a BEGIN SELECT 1; END;\nBEGIN;\nDROP TRIGGER g;\n"
        "CREATE TEMP TRIGGER g AFTER INSERT ON b BEGIN SELECT 1; END;\nSELECT missing; ROLLBACK;\nCOMMIT;\n"
        "-- @prepare s: SELECT x FROM r ORDER BY v\n-- @step s\nDROP TABLE b;\n"),
    "an OR ROLLBACK's restore keeps the trigger's current owner (Iteration 26 E3-1)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE a(x);\nCREATE TABLE b(x);\nCREATE TABLE r(x,v);\n"
        "CREATE TEMP TRIGGER g AFTER INSERT ON a BEGIN SELECT 1; END;\nBEGIN;\nDROP TRIGGER g;\n"
        "CREATE TEMP TRIGGER g AFTER INSERT ON b BEGIN SELECT 1; END;\nINSERT OR ROLLBACK INTO a VALUES(1);\nCOMMIT;\n"
        "-- @prepare s: SELECT x FROM r ORDER BY v\n-- @step s\nDROP TABLE b;\n"),
    "a COMMIT beside a stepped journal_mode query leaves the transaction open (peer 49 it27pre)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE m(v);\nINSERT INTO m VALUES(10),(20);\nBEGIN;\n"
        "CREATE TABLE d(a);\n-- @prepare j: PRAGMA journal_mode\n-- @step j\nCOMMIT;\n-- @finalize j\n"
        "-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nROLLBACK;\n"),
    "a COMMIT while a DML ... RETURNING runs leaves the transaction open (peer 49 it27pre)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE m(v);\nBEGIN;\nCREATE TABLE d(a);\n"
        "-- @prepare w: INSERT INTO m VALUES(1),(2) RETURNING v\n-- @step w\nCOMMIT;\n-- @finalize w\n"
        "-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nROLLBACK;\n"),
    "a COMMIT while a counted DML runs leaves the transaction open (peer 49 it27pre)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE m(v);\nINSERT INTO m VALUES(10),(20);\n"
        "PRAGMA count_changes = 1;\nBEGIN;\nCREATE TABLE d(a);\n-- @prepare w: INSERT INTO m VALUES(1)\n-- @step w\n"
        "COMMIT;\n-- @finalize w\n-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nROLLBACK;\n"),
    "an END beside a stepped journal_mode query, then ROLLBACK, restores the dropped temp table (peer 49 it27pre)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nCREATE TABLE m(v);\nINSERT INTO m VALUES(10),(20);\nCREATE TEMP TABLE x(b);\n"
        "BEGIN;\nDROP TABLE x;\n-- @prepare j: PRAGMA journal_mode\n-- @step j\nEND;\n-- @finalize j\nROLLBACK;\n"
        "-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nDROP TABLE x;\n"),
    "a BEGIN after a tail COMMIT snapshots the trigger made since (Iteration 26 E3-2)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE b(x);\nCREATE TABLE r(x,v);\nBEGIN;\nSELECT 1; COMMIT;\n"
        "CREATE TEMP TRIGGER g AFTER INSERT ON b BEGIN SELECT 1; END;\nBEGIN;\nDROP TRIGGER g;\nROLLBACK;\n"
        "-- @prepare s: SELECT x FROM r ORDER BY v\n-- @step s\nDROP TABLE b;\n"),
    "a BEGIN after a tail COMMIT snapshots the temp view made before it (delta 16 D16-1)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nBEGIN;\nCREATE TEMP VIEW q AS SELECT 1;\nSELECT 1; COMMIT;\nBEGIN;\n"
        "DROP VIEW q;\nROLLBACK;\n-- @prepare s: SELECT 1\n-- @step s\nDROP VIEW q;\n"),
    "a BEGIN after a skipped tail BEGIN snapshots the temp view made between (delta 16 D16-1)": (
        "api.sql", "-- scenario: a\n-- requires: E2\nSELECT missing; BEGIN;\nCREATE TEMP VIEW q AS SELECT 1;\nBEGIN;\n"
        "DROP VIEW q;\nROLLBACK;\n-- @prepare s: SELECT 1\n-- @step s\nDROP VIEW q;\n"),
    "join groups nested past the walk's bound in an SQL line (peer 49 MIN-2)": (
        "api.sql", "-- scenario: a\n-- requires: E1\nCREATE TABLE t(x);\nSELECT 1 FROM " + "(" * (MAX_JOIN_DEPTH + 1) +
        "t" + ")" * (MAX_JOIN_DEPTH + 1) + ";\n"),
    "writable_schema write (peer 49 SR26d H01)": (
        "catalog.sql", "-- scenario: a\n-- requires: E1\nCREATE TABLE t(x);\nPRAGMA writable_schema=ON;\n"),
    "quoted writable_schema write (peer 49 SR26d H01)": (
        "catalog.sql", "-- scenario: a\n-- requires: E1\nPRAGMA main.\"WRITABLE_SCHEMA\"(1);\n"),
    "join groups nested past the walk's bound in @prepare (peer 49 MIN-2)": (
        "api.sql", "-- scenario: a\n-- requires: E1\nCREATE TABLE t(x);\n-- @prepare s: SELECT 1 FROM " +
        "(" * (MAX_JOIN_DEPTH + 1) + "t" + ")" * (MAX_JOIN_DEPTH + 1) + "\n"),
    "join groups nested past the walk's bound after an ON predicate (Iteration 27 E3-2)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(x);\nSELECT 1 FROM (t JOIN t ON 1 JOIN " +
        "(" * MAX_JOIN_DEPTH + "t" + ")" * (MAX_JOIN_DEPTH + 1) + ";\n"),
    "an END beside a query over pragma_journal_mode, then ROLLBACK, restores the temp table (self-review 28 SR28-3)": (
        "api.sql", "-- scenario: a\n-- requires: E3\n"
        "CREATE TABLE m(v INTEGER PRIMARY KEY);\nINSERT INTO m VALUES(10),(20);\nCREATE TEMP TABLE x(b);\nBEGIN;\nDROP TABLE x;\n"
        "-- @prepare j: SELECT v, (SELECT journal_mode FROM pragma_journal_mode) FROM m ORDER BY v\n-- @step j\nEND;\n"
        "-- @finalize j\nROLLBACK;\n-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nDROP TABLE x;\n"),
    "an END beside a query over a view over pragma_journal_mode (self-review 28 SR28-3)": (
        "api.sql", "-- scenario: a\n-- requires: E3\nCREATE VIEW jw AS SELECT * FROM jv;\n"
        "CREATE VIEW jv AS SELECT journal_mode FROM main.\"PRAGMA_JOURNAL_MODE\";\n"
        "CREATE TABLE m(v INTEGER PRIMARY KEY);\nINSERT INTO m VALUES(10),(20);\nCREATE TEMP TABLE x(b);\nBEGIN;\nDROP TABLE x;\n"
        "-- @prepare j: SELECT v, (SELECT journal_mode FROM jw) FROM m ORDER BY v\n-- @step j\nEND;\n"
        "-- @finalize j\nROLLBACK;\n-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nDROP TABLE x;\n"),
    "an END after the third step of a journal_mode query (auto-reset runs it again: self-review 28 SR28-4)": (
        "api.sql", "-- scenario: a\n-- requires: E2\n"
        "CREATE TABLE m(v INTEGER PRIMARY KEY);\nINSERT INTO m VALUES(10),(20);\nCREATE TEMP TABLE x(b);\nBEGIN;\nDROP TABLE x;\n"
        "-- @prepare j: PRAGMA journal_mode\n-- @step j\n-- @step j\n-- @step j\nEND;\n-- @finalize j\nROLLBACK;\n"
        "-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nDROP TABLE x;\n"),
    "PRAGMA temp.cache_size read (peer 49 it28pre)": (
        "catalog.sql", "-- scenario: a\n-- requires: E1\nPRAGMA \"temp\".cache_size;\n"),
    "temp cache_size read through pragma_cache_size (peer 49 it28pre)": (
        "api.sql", "-- scenario: a\n-- requires: E3\n-- @prepare s: SELECT * FROM pragma_cache_size('temp')\n"),
    "page_size write inside a transaction (peer 49 it28pre)": (
        "api.sql", "-- scenario: a\n-- requires: E1\nBEGIN;\nPRAGMA main.page_size(1024);\nPRAGMA page_size;\nCOMMIT;\n"),
    "a const item with an alias and no outer FROM (Iteration 28 E3 control: const_items reads no whole item)": (
        "api-safety.sql", "-- scenario: a\n-- requires: E3\nCREATE TABLE t(v);\n"
        "-- @prepare q: SELECT (SELECT sum(v) FROM t) AS s\n-- @step q\n-- @drain? q const=0\n"),
}
GOOD = [
    ("api-safety.sql", "-- scenario: bind-index-by-value\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
     "-- @prepare s: SELECT x, ?1 FROM t ORDER BY x\nDROP TABLE t;\n-- @step s\n-- @bind? s 01 7\n"
     "-- @reset s\n-- @bind s 1 7\n-- @run s\n-- @finalize s\n"),
    ("api-safety.sql", "-- scenario: const-zero-padded\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
     "INSERT INTO t VALUES(1, 10), (2, 20);\n-- @prepare s: SELECT (SELECT sum(v) FROM t), x FROM t ORDER BY x\n"
     "-- @step s\nUPDATE t SET v = v + 1;\n-- @drain? s const=" + "0" * 4301 + " positional\n"),
    ("api.sql", "-- scenario: delete-stepped\n-- requires: E2\nCREATE TABLE t(x);\nINSERT INTO t VALUES(1);\n"
     "-- @prepare d: DELETE FROM t WHERE x = 1\n-- @step d\n-- @finalize d\n"),
    ("api.sql", "-- scenario: commit-after-a-dml-step\n-- requires: E2\n"  # peer 49 it27pre: DML ends in its step
     "CREATE TABLE m(v);\nBEGIN;\nCREATE TABLE d(a);\n-- @prepare w: INSERT INTO m VALUES(1)\n-- @step w\nCOMMIT;\n"
     "-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nBEGIN;\nROLLBACK;\n"),
    ("api.sql", "-- scenario: commit-after-the-writer-is-reset\n-- requires: E2\n"  # peer 49 it27pre: no running writer
     "CREATE TABLE m(v);\nBEGIN;\nCREATE TABLE d(a);\n-- @prepare j: PRAGMA journal_mode\n-- @step j\n-- @reset j\n"
     "COMMIT;\n-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nROLLBACK;\n"),
    ("api.sql", "-- scenario: dropped-temp-trigger\n-- requires: E2\nCREATE TABLE q(x);\n"
     "CREATE TEMP TRIGGER g AFTER INSERT ON q BEGIN SELECT 1; END;\nDROP TRIGGER g;\n"
     "-- @prepare s: SELECT 1\n-- @step s\nDROP TABLE q;\n-- @finalize s\n"),
    ("api.sql", "-- scenario: page-count-column\n-- requires: E2\nCREATE TABLE t(page_count);\n"
     "SELECT page_count FROM t;\n"),
    ("api-safety.sql", "-- scenario: ok\n-- requires: E2\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
     "-- @prepare s: SELECT x FROM t ORDER BY x\nBEGIN;\n-- @step s\nCREATE TABLE u(y);\nROLLBACK;\n"
     "-- @step? s abort-ok\n-- @drain? s abort-ok\n-- @step s\nPRAGMA integrity_check;\n"),
    ("api-safety.sql", "-- scenario: trigger-body-end-is-not-commit\n-- requires: E2\n"
     "CREATE TABLE t(x INTEGER PRIMARY KEY);\n-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n"
     "BEGIN;\nCREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;\nROLLBACK;\n"
     "-- @drain? s abort-ok\n"),
    ("api-safety.sql", "-- scenario: temp-change-and-clear\n-- requires: E2\n"
     "CREATE TABLE t(x INTEGER PRIMARY KEY, v);\n-- @prepare s: SELECT x, v, ?1 FROM t ORDER BY x\n"
     "-- @bind s 1 5\n-- @step s\nCREATE TEMP TABLE z(a);\n-- @step? s abort-ok positional\n"
     "-- @drain? s abort-ok\n-- @step s\n-- @clear s\n-- @drain? s abort-ok\n"),
    ("api-safety.sql", "-- scenario: const-and-masked-bind\n-- requires: E3\n"
     "CREATE TABLE t(x INTEGER PRIMARY KEY, v);\n"
     "-- @prepare s: SELECT x, (SELECT max(v) FROM t), v, ?1 FROM t ORDER BY x\n"
     "-- @step s\nUPDATE t SET v = 1;\n-- @step? s const=1 positional\n-- @drain? s const=1\n"
     "DROP TABLE t;\n-- @step s\n-- @bind? s 1 'a b'\n-- @reset s\n-- @bind s 1 'a b'\n-- @step s\n"),
    ("catalog.sql", "-- scenario: pragma-reads\n-- requires: E2\nCREATE TABLE t(x UNIQUE);\n"
     "-- @prepare g: PRAGMA table_info=t\n-- @prepare u: PRAGMA main.user_version\n"
     "-- @prepare k: PRAGMA index_list(t)\n-- @run g\n-- @run u\n-- @run k\nPRAGMA user_version = 2;\n"
     "-- @run u\n"),
    ("api.sql", "-- scenario: literal-with-spaces\n-- requires: E2\n-- @prepare p: SELECT ?1\n"
     "-- @bind p 1 'hello world'\n-- @step p\n"),
    ("api.sql", "-- scenario: helper-invariant-pragmas\n-- requires: E2\nCREATE TABLE p(a, b);\n"
     "-- @prepare g: PRAGMA table_info(p)\n-- @step g\nPRAGMA integrity_check;\n"
     "-- @prepare k: SELECT 1 AS k ORDER BY k\n-- @prepare v: VALUES(1), (2)\n-- @step k\n-- @step v\n"),
    ("api.sql", "-- scenario: pragma-read-semicolon\n-- requires: E2\n"
     "-- @prepare p: PRAGMA user_version;\n-- @run p\n"),
    ("api.sql", "-- scenario: pragma-read-comment\n-- requires: E2\n"
     "-- @prepare p: PRAGMA user_version /* read */\n-- @run p\n"),
    ("api.sql", "-- scenario: pragma-read-quoted-names\n-- requires: E2\nCREATE TABLE t(x);\n"
     '-- @prepare p: PRAGMA "main"."table_info"("t")\n-- @run p\n'),
    ("api.sql", "-- scenario: pragma-read-assignment\n-- requires: E2\nCREATE TABLE t(x);\n"
     "-- @prepare p: PRAGMA table_info=t\n-- @run p\n"),
    ("api.sql", "-- scenario: comments-and-keyword-names\n-- requires: E2\n"
     'CREATE TABLE "end"("select" INTEGER, [from]); -- END; SAVEPOINT s;\n'
     'INSERT INTO "end" VALUES(1, \'it\'\'s /* end; */ --\');\n'
     '-- @prepare s: SELECT "select", [from] FROM "end" ORDER /* c */ BY "select"\n'
     "-- @step s\n/* END; PRAGMA schema_version=7; */\n-- @run s\n"),
    ("api.sql", "-- scenario: literal-rule-words\n-- requires: E2\n"
     "-- @prepare s: SELECT 'OR ROLLBACK; sqlite_schema; FROM; END;'\n-- @step s\n"),
    ("api.sql", "-- scenario: quoted-from-is-table-free\n-- requires: E2\n"
     '-- @prepare s: SELECT 1 AS "from"\n-- @step s\n'),
    ("api.sql", "-- scenario: comments-before-first-pragma-run\n-- requires: E2\n"
     "-- @prepare p: PRAGMA user_version\n/* ignored */\n  -- SELECT 1;\n-- @run p\n"),
    ("api-safety.sql", "-- scenario: comments-preserve-masked-bind-adjacency\n-- requires: E2\n"
     "-- @prepare s: SELECT abs(-9223372036854775808), ?1\n-- @step s\n/* ignored */\n  -- ignored\n"
     "-- @bind? s 1 2\n-- @reset s\n-- @bind s 1 2\n"),
    ("api-safety.sql", "-- scenario: comments-preserve-abort-window\n-- requires: E2\n"
     "-- @prepare s: SELECT 1\n-- @step s\nCREATE TEMP TABLE z(x);\n"
     "/* SELECT 1; */\n-- @drain? s abort-ok\n"),
    ("api.sql", "-- scenario: main-name-does-not-drop-temp-object\n-- requires: E2\n"
     'CREATE TABLE main.z(x); CREATE TEMP TABLE "z"(x);\n'
     '-- @prepare s: SELECT 1\n-- @step s\nDROP TABLE "main"."z";\n'),
    ("api-safety.sql", "-- scenario: const-with-quoted-punctuation\n-- requires: E3\n"
     'CREATE TABLE "t),(from"(x);\n'
     '-- @prepare s: SELECT x, (SELECT max(x) FROM `t),(from`) '
     'FROM "t),(from" ORDER BY x\n-- @step s\n-- @drain? s const=1\n'),
    ("api.sql", "-- scenario: unterminated-comment-ends-with-its-line\n-- requires: E2\n"
     "-- @prepare s: SELECT 1\n-- @step s\nSELECT 2; /* ignored to the end of this line\n"),
    ("api.sql", "-- scenario: form-feed-inside-a-line-comment\n-- requires: E2\n"
     "SELECT 1; -- ignored\fSAVEPOINT s;\n"),
    ("api.sql", "-- scenario: quoted-pragma-name-read\n-- requires: E2\n"
     "-- @prepare p: PRAGMA 'user_version'\n-- @run p\n"),
    ("api.sql", "-- scenario: string-literal-is-a-result-column\n-- requires: E2\n"
     "-- @prepare s: SELECT 'sqlite_schema' AS x\n-- @step s\n"),
    ("api.sql", "-- scenario: self-join-declared-at-its-floor\n-- requires: E3\nCREATE TABLE t(x);\n"
     "-- @prepare s: SELECT a.x FROM t a, t b ORDER BY a.x\n-- @step s\n"),
    # Since Iteration 17 a self-join's capability floor is derived only by the runner (scenrun.c
    # text_floor; L reports UNDER for this label): the static checker no longer re-implements it
    # (Rejected Decisions: "checker relation floor"), so it accepts the under-label -- this case
    # documents that boundary.
    ("api.sql", "-- scenario: self-join-under-label-is-the-runners-to-catch\n-- requires: E2\n"
     "CREATE TABLE t(x);\n-- @prepare s: SELECT a.x FROM t a, t b ORDER BY a.x\n-- @step s\n"),
    ("api.sql", "-- scenario: on-predicate-string-is-a-value\n-- requires: E3\n"
     "CREATE TABLE t(x);\nCREATE TABLE u(y);\n"
     "SELECT t.x FROM t JOIN u ON 'sqlite_schema' <> '' ORDER BY t.x;\n"),
    ("api.sql", "-- scenario: is-distinct-from-string-is-a-value\n-- requires: E2\n"
     "CREATE TABLE t(x);\nSELECT x IS DISTINCT FROM 'sqlite_schema', x FROM t ORDER BY x;\n"),
    ("api.sql", "-- scenario: keyword-spelled-parameter-is-not-from\n-- requires: E2\n"
     "CREATE TABLE t(x);\n-- @prepare s: SELECT :from, x FROM t ORDER BY x\n-- @step s\n"),
    ("api-safety.sql", "-- scenario: space-separated-flag\n-- requires: E2\n"
     "CREATE TABLE t(x INTEGER PRIMARY KEY);\n"
     "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @step s\n-- @drain? s positional\n"),
    ("api.sql", "-- scenario: tcl-parameter-suffix-is-one-token\n-- requires: E2\n"
     "CREATE TABLE t(x, v);\nINSERT INTO t VALUES(1, 'sqlite_schema');\n"
     "SELECT $p(from), #q, $a::b, x, v FROM t ORDER BY x;\n"),
    ("api.sql", "-- scenario: tab-separated-directive-words\n-- requires: E2\n"
     "-- @prepare\ts:\tSELECT ?1\n-- @bind\ts\t1\t'a'\n-- @step\ts\n"),
    ("api.sql", "-- scenario: view-join-predicate-string-is-a-value\n-- requires: E1\n"
     "CREATE TABLE t(x);\nCREATE VIEW v AS SELECT a.x FROM t a JOIN t b ON 'sqlite_schema' <> '';\n"),
    ("api.sql", "-- scenario: other-whitespace-inside-literals\n-- requires: E2\n"
     "-- @prepare s: SELECT ?1, 'a\x0cb'\n-- @bind s 1 'a\u00a0b'\n-- @step s\n"),
    ("api.sql", "-- scenario: thirty-two-statements-prepared\n-- requires: E2\n"
     + "".join(f"-- @prepare s{k}: SELECT {k}\n" for k in range(32)) + "-- @step s31\n"),
    ("api.sql", "-- scenario: explain-and-analyze-are-names-after-the-verb-position\n-- requires: E2\n"
     "CREATE TABLE t(explain, analyze);\n-- @prepare s: SELECT explain, analyze FROM t ORDER BY explain\n"
     "-- @run s\nSELECT analyze FROM t;\n"),
    ("api.sql", "-- scenario: main-objects-beside-a-started-statement-despite-temp-names\n-- requires: E2\n"
     "CREATE TEMP TABLE t(x);\nCREATE TEMP TABLE z(x);\nCREATE INDEX w ON z(x);\n-- @prepare s: SELECT 1\n-- @step s\n"
     "CREATE TABLE t(x);\nCREATE INDEX main.tx ON t(x);\nCREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT 1; END;\n"
     "CREATE TABLE w(y);\nCREATE INDEX wy ON w(y);\n-- @step s\n"),
    ("api.sql", "-- scenario: rollback-as-a-column-name-in-a-retained-select\n-- requires: E2\n"
     "CREATE TABLE t(rollback);\nINSERT INTO t VALUES(0);\n-- @prepare s: SELECT 1 OR rollback FROM t ORDER BY rowid\n-- @run s\n"),
    # Iteration 20
    ("api.sql", "-- scenario: empty-prepare-declares-the-handle-until-finalize\n-- requires: E2\n"
     "-- @prepare s: /* nothing */ ; -- here\n-- @finalize s\n-- @prepare s: SELECT 1\n-- @step s\n"),
    ("api.sql", "-- scenario: leading-empty-statement-in-prepare\n-- requires: E2\n"
     "CREATE TABLE t(x);\n-- @prepare s: ; SELECT x FROM t ORDER BY x;\n-- @step s\n"),
    ("api.sql", "-- scenario: names-differing-in-non-ascii-case-are-two-names\n-- requires: E2\n"
     "CREATE TEMP TABLE \"\u00c4\"(x);\nCREATE TABLE \"\u00e4\"(x);\n-- @prepare s: SELECT 1\n-- @step s\n"
     "DROP TABLE \"\u00e4\";\n"),
    # Iteration 22
    ("api.sql", "-- scenario: temp-trigger-on-the-temp-table-survives-a-main-drop\n-- requires: E2\nCREATE TABLE t(x);\n"
     "CREATE TEMP TABLE t(x);\nCREATE TEMP TRIGGER g AFTER INSERT ON temp.t BEGIN SELECT 1; END;\n"
     "-- @prepare s: SELECT 1\n-- @step s\nDROP TABLE main.t;\n-- @step s\n-- @finalize s\n"),
    ("api-safety.sql", "-- scenario: temp-trigger-on-main-survives-the-temp-drop\n-- requires: E2\nCREATE TABLE q(x);\n"
     "CREATE TEMP TABLE q(x);\nCREATE TEMP TRIGGER g AFTER INSERT ON main.q BEGIN SELECT 1; END;\nDROP TABLE temp.q;\n"
     "-- @prepare s: SELECT 1 UNION ALL SELECT 2\n-- @step s\nDROP TABLE main.q;\n-- @drain? s abort-ok\n-- @finalize s\n"),
    ("api.sql", "-- scenario: temp-index-goes-with-its-table\n-- requires: E2\nCREATE TEMP TABLE q(x);\n"
     "CREATE INDEX i ON q(x);\nDROP TABLE q;\nCREATE TABLE q(x);\nCREATE INDEX i ON q(x);\n"
     "-- @prepare s: SELECT 1\n-- @step s\nDROP INDEX i;\n-- @step s\n-- @finalize s\n"),
    ("api.sql", "-- scenario: is-distinct-from-is-no-from-clause\n-- requires: E3\nCREATE TABLE t(x INTEGER PRIMARY KEY);\n"
     "INSERT INTO t VALUES(1), (2);\n-- @prepare s: SELECT 1 IS DISTINCT FROM 2\n-- @step s\n"
     "-- @prepare u: SELECT 1 IS NOT DISTINCT FROM (SELECT x FROM t ORDER BY x LIMIT 1)\n-- @step u\n"),
    ("api.sql", "-- scenario: values-list-alone-is-ordered\n-- requires: E2\n"
     "-- @prepare s: VALUES(1),(2) UNION ALL VALUES(3)\n-- @step s\n"),
    ("api.sql", "-- scenario: page-count-spellings-that-observe-nothing\n-- requires: E2\n"
     "CREATE TABLE t(pragma_page_count);\nINSERT INTO t VALUES(7);\nSELECT pragma_page_count FROM t;\n"
     "SELECT 1 AS pragma_freelist_count;\n"),
    ("api.sql", "-- scenario: index-list-spellings-that-observe-nothing\n-- requires: E2\n"
     "CREATE TABLE t(index_list, schema_version);\nINSERT INTO t VALUES(1, 2);\nSELECT index_list, schema_version FROM t;\n"
     "SELECT 1 AS pragma_index_list, 2 AS pragma_schema_version;\n"),
    ("api-safety.sql", "-- scenario: masked-step-of-another-statement-keeps-the-window\n-- requires: E2\n"
     "CREATE TABLE t(x INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2);\n"
     "-- @prepare s: SELECT x FROM t ORDER BY x\n-- @prepare u: SELECT x FROM t ORDER BY x\n-- @step s\n-- @step u\n"
     "CREATE TEMP TABLE z(a);\n-- @step? u abort-ok\n-- @drain? s abort-ok\n-- @drain? u abort-ok\n"),
    ("api-safety.sql", "-- scenario: abort-ok-after-dropping-the-table-of-a-retried-temp-trigger\n-- requires: E2\n"  # P25-1
     "CREATE TABLE r(x);\nCREATE TABLE t(a INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2),(3);\n"
     "CREATE TEMP TRIGGER g AFTER INSERT ON q BEGIN SELECT 1; END;\nCREATE TEMP TRIGGER g AFTER INSERT ON r BEGIN SELECT 1; END;\n"
     "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE r;\n-- @drain? s abort-ok\n"),
    ("api-safety.sql", "-- scenario: abort-ok-after-dropping-a-table-a-failed-drop-view-left\n-- requires: E2\n"  # SR25-1
     "CREATE TABLE t(a INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2),(3);\nCREATE TABLE q(x);\n"
     "CREATE TEMP TRIGGER g AFTER INSERT ON q BEGIN SELECT 1; END;\nDROP VIEW q;\n"
     "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE q;\n-- @drain? s abort-ok\n"),
    ("api-safety.sql", "-- scenario: abort-ok-after-dropping-a-main-table-a-shadowed-drop-left\n-- requires: E2\n"  # E3-1
     "CREATE TABLE q(x);\nCREATE TABLE t(a INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2),(3);\n"
     "CREATE TEMP VIEW q AS SELECT 1 AS x;\nCREATE TEMP TRIGGER g AFTER INSERT ON main.q BEGIN SELECT 1; END;\nDROP TABLE q;\n"
     "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE main.q;\n-- @drain? s abort-ok\n"),
    ("api-safety.sql", "-- scenario: finalize-after-a-masked-bind\n-- requires: E2\n"  # E2-R2 (E2's rebind-finalize)
     "-- @prepare s: SELECT abs(-9223372036854775808), ?1\n-- @step s\n-- @bind? s 1 7\n-- @finalize s\nSELECT 1;\n"),
    ("api.sql", "-- scenario: a-qualified-join-keyword-column-in-an-on-predicate\n-- requires: E3\n"  # delta 14 D14-4
     "CREATE TABLE t(left, pragma_index_list);\nINSERT INTO t VALUES(0,7);\n"
     "SELECT a.pragma_index_list FROM t a JOIN t b ON a.left IN (0,a.pragma_index_list) ORDER BY a.rowid,b.rowid;\n"),
    ("api.sql", "-- scenario: a-failed-temp-index-on-a-temp-view-claims-nothing\n-- requires: E2\n"  # pre-review 26 (fr1)
     "CREATE TABLE t(a INTEGER PRIMARY KEY);\nINSERT INTO t VALUES(1),(2);\nCREATE TABLE q(x);\n"
     "CREATE TEMP VIEW q AS SELECT 1 AS x;\nCREATE INDEX temp.i ON q(x);\n"
     "-- @prepare s: SELECT a FROM t ORDER BY a\n-- @step s\nDROP TABLE main.q;\n-- @step s\n"),
    ("api-safety.sql", "-- scenario: const-without-an-outer-from\n-- requires: E3\n"  # Iteration 28 E3
     "CREATE TABLE t(v);\nINSERT INTO t VALUES(1),(2);\n-- @prepare q: SELECT (SELECT sum(v) FROM t);\n-- @step q\n"
     "-- @drain? q const=0\n-- @prepare r: SELECT 1, (SELECT max(v) FROM t) WHERE 1 LIMIT 2\n-- @step r\n"
     "-- @drain? r const=1\n-- @finalize q\n-- @finalize r\n"),
    ("api.sql", "-- scenario: commit-after-a-journal-mode-query-ran-to-done\n-- requires: E2\n"  # self-review 28 SR28-4
     "CREATE TABLE m(v);\nINSERT INTO m VALUES(10),(20);\nCREATE TEMP TABLE x(b);\nBEGIN;\nDROP TABLE x;\n"
     "-- @prepare j: PRAGMA journal_mode\n-- @step j\n-- @step j\nEND;\n-- @step j\n-- @step j\n-- @finalize j\n"
     "ROLLBACK;\n-- @prepare s: SELECT v FROM m ORDER BY v\n-- @step s\nDROP TABLE x;\n-- @step s\n-- @finalize s\n"),
    ("api.sql", "-- scenario: page-size-and-cache-size-where-every-variant-agrees\n-- requires: E2\n"  # peer 49 it28pre (its SELECT: E2)
     "PRAGMA page_size=1024;\nPRAGMA page_size;\nSELECT no_such_column;\nPRAGMA cache_size;\nPRAGMA temp.cache_size=100;\n"
     "PRAGMA main.cache_size;\nPRAGMA temp.default_cache_size;\n"),
    ("api.sql", "-- scenario: join-groups-nested-as-deep-as-the-walk-follows\n-- requires: E2\n"  # peer 49 MIN-2 (any SELECT: E2)
     "CREATE TABLE t(x);\nSELECT 1 FROM " + "(" * MAX_JOIN_DEPTH + "t" + ")" * MAX_JOIN_DEPTH + ";\n"
     "-- @prepare s: SELECT 1 FROM " + "(" * MAX_JOIN_DEPTH + "t" + ")" * MAX_JOIN_DEPTH + "\n"),
]


def self_test():
    failures = [k for k, (name, text) in SELF_TESTS.items()
                if not check_file(pathlib.Path(name), text)]
    good = [e for name, text in GOOD for e in check_file(pathlib.Path(name), text)]
    for k in failures:
        print(f"self-test: '{k}' was not rejected")
    for e in good:
        print(f"self-test: valid file rejected: {e}")
    return not failures and not good


def main(argv):
    ok = True
    if "--self-test" in argv:
        argv = [a for a in argv if a != "--self-test"]
        ok = self_test()
    root = pathlib.Path(__file__).resolve().parent.parent
    files = [pathlib.Path(a) for a in argv] or sorted((root / "docs/contracts/scenarios").glob("*.sql"))
    for path in files:
        text = path.read_bytes().decode("utf-8", "surrogateescape")  # no newline translation
        errors = check_file(path, text)
        for e in errors:
            print(e)
        ok = ok and not errors
        count = sum(1 for line in text.split("\n") if line.startswith("-- scenario: "))
        print(f"{path.name}: {count} scenarios, {'ok' if not errors else f'{len(errors)} error(s)'}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
