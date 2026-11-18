# SQL front end and value API

Both crates use only `std` and the existing `mica-types` workspace dependency.
Production code performs no I/O and forbids unsafe Rust. Compatibility is checked
against the local SQLite **3.45.1** binary; source citations refer to the pinned
`.oracles/sqlite-amalgamation-3450100/sqlite3.c`.

## Parsing

```rust
use mica_sql::{parse_one, parse_all, schema_sql};

let sql = "CREATE TEMP TABLE IF NOT EXISTS main.t(a INTEGER); SELECT 1";
let (statement, consumed) = parse_one(sql)?.unwrap();
assert_eq!(&sql[consumed..], " SELECT 1");
assert_eq!(schema_sql(sql, &statement)?, "CREATE TABLE t(a INTEGER)");
let statements = parse_all(sql)?;
# Ok::<(), mica_types::Error>(())
```

`parse_one(&str) -> Result<Option<(Stmt, usize)>>` skips leading comments,
whitespace and empty statements. Its offset includes a terminating semicolon;
tokens after that semicolon are not read. `None` means nothing remains to prepare.
NUL terminates input, as it does for SQLite's preparation API. `parse_all` returns
`Vec<Stmt>` with spans relative to the entire original buffer.

`ast` owns every identifier, literal, expression and statement. Its principal
types are `Stmt`/`StmtKind`, `Expr`/`ExprKind`, `Select`/`SelectCore`/`SelectQuery`,
`Name`, `QualifiedName`, `TypeName`, the CREATE and DML structures, and constraint,
join, ordering and conflict enums. `Span` is a half-open byte range. A statement
span excludes the terminating semicolon; expression parentheses retain their own
node and span. `schema_span` preserves the object-specific source endpoint.

Engine integration responsibilities:

- Bind names, collations, functions and parameters; validate catalog-dependent
  restrictions, column counts and constraints. Parsing does not query a catalog.
- `Name.quote == QuoteStyle::Double` enables double-quoted-string fallback.
  `BooleanName` resolves an actual column first, then TRUE/FALSE if unresolved.
- `Literal::Number` preserves spelling. Use
  `mica_types::convert::numeric_literal(token, directly_negated)` for literals,
  including decimal `-9223372036854775808` and two's-complement hex. Ordinary
  unary-minus evaluation has different overflow behavior from negated hex literals.
- Bare DEFAULT names are represented as string literals. Declared types retain
  their original byte span and SQLite's dequoted/canonicalized type text.
- Column foreign-key deferral can appear as a separate `Defer` constraint; process
  column constraints in source order. SQLite accepts and ignores COLLATE/order in
  referenced-column/view-column lists; these modifiers remain in the source span.
- Preserve the binder's collation and expression-affinity rules when calling the
  comparison and function helpers. Unary plus removes expression affinity in the
  binder even though its value helper leaves the value unchanged.
- The parser also retains aggregate ORDER BY/FILTER, update-from, index directives,
  and JSON extraction operators. Function availability is an engine decision.

## Schema SQL

`schema_sql(original_sql, &stmt) -> Result<String>` normalizes the CREATE head,
removes TEMP/IF NOT EXISTS/schema qualification, and preserves the appropriate
original name/body slice. It handles TABLE, INDEX, VIEW and TRIGGER, checks source
bounds and name consistency, and requires the original input buffer.

CTAS requires resolved, unique output names and inferred affinities, which cannot
be obtained without binding. Call
`schema_sql_ctas(table_name, &[(String, Affinity)])` after binding. It reproduces
SQLite's identifier quoting, abbreviated affinity names and line-wrap threshold.
Calling ordinary `schema_sql` on CTAS returns an explanatory error.

## Value semantics

The public `mica_types` modules are:

| Module | Engine API |
| --- | --- |
| `convert` | `parse_real`, `parse_integer`, `numeric_literal`, `to_real`, `to_integer`, `arithmetic_numeric`, `numeric_type`, `apply_affinity`, `cast`, `text_bytes`, `real_to_text`, `quote_real` |
| `ops` | `binary(BinaryOp, &Value, &Value)`, `unary(UnaryOp, &Value)`, `truth`, `comparison_affinity`, `comparison_values`, `compare` |
| `functions` | `lookup(name, arity)`, `call`, `call_with_context`, `quote`, `type_name` |
| `aggregate` | `Aggregate::new(name, arity, collation)`, `step(&[Value])`, `finalize()`, `set_max_length` |
| `pattern` | `like(pattern_bytes, text_bytes, escape_bytes) -> Result<bool>`, `glob(pattern_bytes, text_bytes) -> bool` |

Conversion modes are intentionally distinct. Affinity converts complete numeric
text; CAST and arithmetic accept prefixes but classify integer/real results
differently. `numeric_type` implements the complete-text classification required
by aggregates. `apply_affinity(Real)` returns the logical REAL visible on reads,
not SQLite's optimized integer representation on disk. `truth` returns
`Option<bool>` for three-valued logic. `compare` returns `Option<Ordering>`;
IS/IS NOT and TRUE/FALSE-specific comparison behavior belongs to the executor.

REAL conversion and formatting emulate the pinned oracle's 64-significand-bit
long-double arithmetic in portable safe Rust, using `u128` multiplication. This
also preserves SQLite 3.45.1's decimal parsing/rounding peculiarities on Wasm.
TEXT and BLOB stay byte strings; string functions preserve invalid UTF-8 and use
SQLite's character stepping and NUL behavior, rather than Rust Unicode folding.

The registry provides arity validation, determinism and `Evaluation` metadata.
The executor must evaluate `Coalesce`/`Iif` lazily: `call` receives values that have
already been evaluated. `min`/`max` resolve to aggregates at arity one and scalars
at larger arities. `FunctionContext` supplies changes, total_changes,
last_insert_rowid, the resolved collation, and the connection length limit.

All requested scalar and aggregate names are registered. `printf`/`format`
supports `d i u x X o p r f e E g G s z q Q w c n %`, flags `- + space # ! 0 ,`,
width/precision (including `*`), and `l`/`ll`. `%n` writes no memory and consumes
no argument. Unknown/internal conversions stop formatting as SQLite's SQL
formatter does; SQLite-internal pointer-based conversions are not exposed.

Aggregate state is per group. DISTINCT, FILTER and input ordering are executor
responsibilities. `count(*)` uses arity zero. `step` returns whether min/max chose
the current row, for SQLite's associated bare-column behavior. SUM keeps exact
integers until a real input or overflow, then uses SQLite's compensated sum;
integer overflow is deferred until finalization and can be cleared by a later
non-integer input. `finalize` does not consume the state.

## Boundaries and verification

The following features are rejected rather than represented as executable nodes:
WITH/CTEs, window declarations/OVER, SAVEPOINT/RELEASE/ROLLBACK TO, ALTER TABLE,
ATTACH/DETACH, UPSERT, RETURNING, generated columns, STRICT, WITHOUT ROWID,
AUTOINCREMENT, VACUUM, ANALYZE, virtual/table-valued tables, and RIGHT/FULL JOIN.
Keyword spellings still work as identifiers wherever the supported grammar's
SQLite fallback permits them. The parser is not a replacement for SQLite's
catalog-dependent preparation errors.

Resource checks bound recursive parsing to 100 nested parser entries and
expression trees to 1,000 nodes along a path. Parser-entry accounting differs
from SQLite's Lemon stack accounting. The tests cover 80 nested parentheses,
1,000-node left-associative chains and hostile inputs far beyond those limits.
String functions use the connection length limit; the executor must enforce
its limit around the standalone concatenation helper as well.

Tests call the pinned O2 binary from integration tests only. They cover generated
value/function/operator combinations and IEEE bits, column affinities and
comparison rules, valid/invalid grammar, keyword contexts, source normalization,
and statements sampled from the pinned sqllogictest corpus. A separate check asks
O2 to evaluate original expressions and fully parenthesized renderings of Mica's
AST, testing precedence without introducing an executor.

```sh
export CARGO_TARGET_DIR="/workspace/best of opus 5.5-wt/job-q/target"
cargo fmt --all
cargo clippy -p mica-sql -p mica-types --all-targets -- -D warnings
cargo test -p mica-sql -p mica-types
cargo build -p mica-sql -p mica-types --target wasm32-unknown-unknown
```

No unresolved semantic differences are known in the checked O2 corpus. These
checks are differential coverage, not a claim of exhaustive dialect equivalence.
