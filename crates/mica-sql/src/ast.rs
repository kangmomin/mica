//! Owned SQLite syntax tree. Spans are half-open UTF-8 byte offsets in the
//! original input passed to parse_one/parse_all. Binding, name resolution,
//! affinity inference, constraint validation and execution are engine work.

/// Half-open source range. Empty ranges are allowed for omitted syntax.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}
impl Span {
    /// Safely retrieve this range from its original SQL.
    pub fn text(self, sql: &str) -> Option<&str> {
        sql.get(self.start..self.end)
    }
}

/// Delimiters are preserved so the binder can implement double-quoted-string fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteStyle {
    Bare,
    Double,
    Bracket,
    Backtick,
    Single,
}

/// Dequoted identifier, retaining exact case and its source spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub value: String,
    pub quote: QuoteStyle,
    pub span: Span,
}

/// An optionally schema-qualified catalog object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QualifiedName {
    pub schema: Option<Name>,
    pub name: Name,
    pub span: Span,
}

/// Dequoted declared type text, including any size/precision suffix.
/// Absence of a type is `None`, distinct from the explicit empty quoted type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeName {
    pub name: String,
    pub span: Span,
}

/// Statement prefix; neither mode changes the enclosed syntax tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Explain {
    Bytecode,
    QueryPlan,
}

/// One statement. `span` excludes its terminating semicolon and surrounding
/// comments; `schema_span` preserves the object-specific source slice used by SQLite.
#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub explain: Option<Explain>,
    pub span: Span,
    pub schema_span: Option<Span>,
}

/// Features understood while loading schema SQL, but unavailable to execution.
/// An object with `unsupported` set must remain an opaque catalog entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SchemaFeatures {
    /// Reason execution is unavailable, after validating the complete statement.
    pub unsupported: Option<String>,
    /// The table uses an index b-tree for its primary key.
    pub without_rowid: bool,
    /// The table enforces SQLite's restricted declared types.
    pub strict: bool,
    /// The table is defined by an unavailable virtual-table module.
    pub virtual_table: bool,
}

/// The supported top-level commands. Unsupported extensions are rejected by the parser.
#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    Select(Box<Select>),
    CreateTable(CreateTable),
    CreateIndex(CreateIndex),
    CreateView(CreateView),
    CreateTrigger(CreateTrigger),
    Drop {
        object: ObjectKind,
        name: QualifiedName,
        if_exists: bool,
    },
    Reindex(Option<QualifiedName>),
    Insert(Insert),
    Update(Update),
    Delete(Delete),
    Begin(TransactionMode),
    Commit,
    Rollback,
    Pragma(Pragma),
}

/// Catalog object kind for DROP and schema normalization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Table,
    Index,
    View,
    Trigger,
}
/// BEGIN locking mode; an omitted mode is Deferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransactionMode {
    Deferred,
    Immediate,
    Exclusive,
}
/// SQLite's five conflict resolutions; absence means the engine's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    Rollback,
    Abort,
    Fail,
    Ignore,
    Replace,
}
/// Explicit sort direction; omission is represented by None where spelling matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortOrder {
    Asc,
    Desc,
}
/// NULL placement in ORDER BY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NullOrder {
    First,
    Last,
}

/// CREATE TABLE, either with declared columns/constraints or AS SELECT.
#[derive(Clone, Debug, PartialEq)]
pub struct CreateTable {
    pub temporary: bool,
    pub if_not_exists: bool,
    pub name: QualifiedName,
    pub body: TableBody,
}
/// A table's explicit declaration or query-derived definition.
#[derive(Clone, Debug, PartialEq)]
pub enum TableBody {
    Columns {
        columns: Vec<ColumnDef>,
        constraints: Vec<TableConstraint>,
    },
    AsSelect(Box<Select>),
}
/// One column; constraint order and optional names are retained.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnDef {
    pub name: Name,
    pub type_name: Option<TypeName>,
    pub constraints: Vec<ColumnConstraint>,
    pub span: Span,
}
/// Named or anonymous column constraint.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnConstraint {
    pub name: Option<Name>,
    pub kind: ColumnConstraintKind,
    pub span: Span,
}
/// Column constraint syntax. NULL is retained although it does not constrain values.
#[derive(Clone, Debug, PartialEq)]
pub enum ColumnConstraintKind {
    /// Parsed only for schema loading; generated values remain opaque to execution.
    Generated {
        expr: Expr,
        stored: bool,
    },
    /// A CONSTRAINT name without a following constraint; SQLite accepts it as a no-op.
    NameOnly,
    PrimaryKey {
        order: Option<SortOrder>,
        conflict: Option<Conflict>,
        /// Retained for the binder to enforce the exact INTEGER rowid-alias rule.
        autoincrement: bool,
    },
    NotNull(Option<Conflict>),
    Null(Option<Conflict>),
    Unique(Option<Conflict>),
    Default(Expr),
    Check(Expr),
    Collate(Name),
    References(ForeignKey),
    Defer {
        deferrable: bool,
        initially_deferred: Option<bool>,
    },
}
/// Named or anonymous table constraint.
#[derive(Clone, Debug, PartialEq)]
pub struct TableConstraint {
    pub name: Option<Name>,
    pub kind: TableConstraintKind,
    pub span: Span,
}
/// Table-level keys, checks and foreign keys; key expressions retain COLLATE and order.
#[derive(Clone, Debug, PartialEq)]
pub enum TableConstraintKind {
    /// Standalone CONSTRAINT name, accepted by SQLite's grammar as a no-op.
    NameOnly,
    PrimaryKey {
        columns: Vec<OrderingTerm>,
        conflict: Option<Conflict>,
        /// SQLite also permits AUTOINCREMENT inside the table-level key list.
        autoincrement: bool,
    },
    Unique {
        columns: Vec<OrderingTerm>,
        conflict: Option<Conflict>,
    },
    Check {
        expr: Expr,
        conflict: Option<Conflict>,
    },
    ForeignKey {
        columns: Vec<Name>,
        reference: ForeignKey,
    },
}
/// Referenced table/columns, actions and deferred-check flags, without binding them.
#[derive(Clone, Debug, PartialEq)]
pub struct ForeignKey {
    pub table: Name,
    pub columns: Vec<Name>,
    pub on_delete: Option<ReferenceAction>,
    pub on_update: Option<ReferenceAction>,
    pub on_insert: Option<ReferenceAction>,
    pub match_name: Option<Name>,
    pub deferrable: Option<bool>,
    pub initially_deferred: Option<bool>,
}
/// ON DELETE/UPDATE/INSERT actions. SQLite parses ON INSERT but ignores its action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceAction {
    SetNull,
    SetDefault,
    Cascade,
    Restrict,
    NoAction,
}
/// CREATE INDEX, including expression keys and a partial-index predicate.
#[derive(Clone, Debug, PartialEq)]
pub struct CreateIndex {
    pub unique: bool,
    pub if_not_exists: bool,
    pub name: QualifiedName,
    pub table: Name,
    pub columns: Vec<OrderingTerm>,
    pub where_clause: Option<Expr>,
}
/// CREATE VIEW with optional explicit output-column names.
#[derive(Clone, Debug, PartialEq)]
pub struct CreateView {
    pub temporary: bool,
    pub if_not_exists: bool,
    pub name: QualifiedName,
    pub columns: Vec<Name>,
    pub select: Box<Select>,
}
/// Trigger timing; omitted timing is Before, as in SQLite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerTime {
    Before,
    After,
    InsteadOf,
}
/// Trigger event with UPDATE OF names retained even before catalog resolution.
#[derive(Clone, Debug, PartialEq)]
pub enum TriggerEvent {
    Insert,
    Delete,
    Update(Vec<Name>),
}
/// CREATE TRIGGER and its ordered body statements. Only DML and SELECT are allowed inside.
#[derive(Clone, Debug, PartialEq)]
pub struct CreateTrigger {
    pub temporary: bool,
    pub if_not_exists: bool,
    pub name: QualifiedName,
    pub time: TriggerTime,
    pub event: TriggerEvent,
    pub table: QualifiedName,
    pub for_each_row: bool,
    pub when: Option<Expr>,
    pub body: Vec<Stmt>,
}

/// INSERT/REPLACE. REPLACE is normalized to conflict=Some(Replace).
#[derive(Clone, Debug, PartialEq)]
pub struct Insert {
    pub conflict: Option<Conflict>,
    pub table: QualifiedName,
    pub alias: Option<Name>,
    pub columns: Vec<Name>,
    pub source: InsertSource,
    /// Ordered conflict handlers; an empty list is an ordinary INSERT.
    pub upsert: Vec<Upsert>,
}
/// One ON CONFLICT clause (sqlite3.c:175166–175192).
#[derive(Clone, Debug, PartialEq)]
pub struct Upsert {
    pub target: Option<UpsertTarget>,
    pub action: UpsertAction,
    /// Syntax observed before constant folding, restricted to target WHERE.
    pub target_where_has_parameter: bool,
    pub target_where_has_subquery: bool,
    /// Syntax observed before folding across SET RHS and DO UPDATE WHERE.
    pub do_update_has_subquery: bool,
    pub do_update_has_row_value: bool,
}
/// Conflict key expressions and an optional partial-index predicate.
#[derive(Clone, Debug, PartialEq)]
pub struct UpsertTarget {
    pub terms: Vec<OrderingTerm>,
    pub where_clause: Option<Expr>,
}
/// The action taken for the candidate that hits a covered constraint.
#[derive(Clone, Debug, PartialEq)]
pub enum UpsertAction {
    DoNothing,
    DoUpdate {
        assignments: Vec<Assignment>,
        where_clause: Option<Expr>,
    },
}
/// VALUES and SELECT share the Select representation; DEFAULT VALUES has no query.
#[derive(Clone, Debug, PartialEq)]
pub enum InsertSource {
    DefaultValues,
    Select(Box<Select>),
}
/// One SET target, including row-value assignment.
#[derive(Clone, Debug, PartialEq)]
pub struct Assignment {
    pub columns: Vec<Name>,
    pub value: Expr,
    pub span: Span,
}
/// Optional table-index directive, retained for planner enforcement.
#[derive(Clone, Debug, PartialEq)]
pub enum Indexed {
    By(Name),
    NotIndexed,
}
/// UPDATE. FROM is retained for SQLite's update-from syntax.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub conflict: Option<Conflict>,
    pub table: QualifiedName,
    pub alias: Option<Name>,
    pub indexed: Option<Indexed>,
    pub assignments: Vec<Assignment>,
    pub from: Vec<FromItem>,
    pub where_clause: Option<Expr>,
}
/// DELETE statement.
#[derive(Clone, Debug, PartialEq)]
pub struct Delete {
    pub table: QualifiedName,
    pub alias: Option<Name>,
    pub indexed: Option<Indexed>,
    pub where_clause: Option<Expr>,
}
/// PRAGMA; the optional argument is a signed numeric token, string or name.
#[derive(Clone, Debug, PartialEq)]
pub struct Pragma {
    pub name: QualifiedName,
    pub value: Option<Expr>,
    pub parenthesized: bool,
}

/// A SELECT/VALUES compound, in source order. Compound operators associate left.
/// ORDER BY and LIMIT belong to the whole compound.
#[derive(Clone, Debug, PartialEq)]
pub struct Select {
    pub first: SelectCore,
    pub compounds: Vec<(CompoundOp, SelectCore)>,
    pub order_by: Vec<OrderingTerm>,
    pub limit: Option<Limit>,
    pub span: Span,
}
/// One SELECT core or one multi-row VALUES clause.
#[derive(Clone, Debug, PartialEq)]
pub enum SelectCore {
    Select(Box<SelectQuery>),
    Values(Vec<Vec<Expr>>),
}
/// Non-compound SELECT clauses.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectQuery {
    pub distinct: bool,
    pub explicit_all: bool,
    pub columns: Vec<ResultColumn>,
    pub from: Vec<FromItem>,
    pub where_clause: Option<Expr>,
    pub group_by: Vec<Expr>,
    pub having: Option<Expr>,
}
/// SELECT result expression, optionally aliased, or wildcard.
#[derive(Clone, Debug, PartialEq)]
pub enum ResultColumn {
    Star(Span),
    TableStar(Name, Span),
    Expr { expr: Expr, alias: Option<Name> },
}
/// Compound SELECT operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompoundOp {
    Union,
    UnionAll,
    Intersect,
    Except,
}
/// Sort expression and its explicit modifiers. COLLATE remains an expression node.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderingTerm {
    pub expr: Expr,
    pub order: Option<SortOrder>,
    pub nulls: Option<NullOrder>,
}
/// LIMIT with comma syntax normalized to count/offset.
#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub count: Expr,
    pub offset: Option<Expr>,
}
/// Left-to-right FROM term. The first item has no join; subsequent items specify it.
#[derive(Clone, Debug, PartialEq)]
pub struct FromItem {
    pub source: TableSource,
    pub alias: Option<Name>,
    pub indexed: Option<Indexed>,
    pub join: Option<Join>,
    pub constraint: Option<JoinConstraint>,
    pub span: Span,
}
/// Table, query or parenthesized join group. Table-valued functions are rejected.
#[derive(Clone, Debug, PartialEq)]
pub enum TableSource {
    Table(QualifiedName),
    Subquery(Box<Select>),
    Group(Vec<FromItem>),
}
/// Join kind and NATURAL modifier; comma joins remain distinguishable for planning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Join {
    pub kind: JoinKind,
    pub natural: bool,
}
/// Frozen join surface (RIGHT/FULL are explicitly unsupported).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinKind {
    Comma,
    Inner,
    Cross,
    Left,
}
/// Join predicate or shared-column list.
#[derive(Clone, Debug, PartialEq)]
pub enum JoinConstraint {
    On(Expr),
    Using(Vec<Name>),
}

/// An expression and its exact source range. Numeric spelling is not prematurely
/// converted, preserving -9223372036854775808 and hexadecimal literal rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}
/// Literal source values. Numeric text is validated by the lexer, then interpreted
/// by the engine with the surrounding unary sign. CURRENT_* values require context.
#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Null,
    /// A folded truth literal, distinct from a TRUE/FALSE identifier.
    Boolean(bool),
    Number(String),
    String(String),
    Blob(Vec<u8>),
    CurrentTime(String),
}
/// Unary operators in SQLite precedence order semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Plus,
    Minus,
    BitNot,
    Not,
}
/// Binary operators. IS/IS NOT are null-safe and include DISTINCT FROM spellings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    Eq,
    Ne,
    Is,
    IsNot,
    Lt,
    Le,
    Gt,
    Ge,
    BitAnd,
    BitOr,
    ShiftLeft,
    ShiftRight,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Concat,
    JsonExtract,
    JsonExtractText,
}
/// Pattern operators; MATCH/REGEXP are parsed for engine-side function resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternOp {
    Like,
    Glob,
    Match,
    Regexp,
}
/// IN right-hand side. Table syntax is shorthand for selecting all its columns.
#[derive(Clone, Debug, PartialEq)]
pub enum InSet {
    List(Vec<Expr>),
    Select(Box<Select>),
    Table(QualifiedName),
}
/// Function invocation, including aggregate DISTINCT, ordered inputs and FILTER.
/// Window OVER clauses are explicitly rejected.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionCall {
    pub name: Name,
    pub distinct: bool,
    pub explicit_all: bool,
    pub star: bool,
    pub args: Vec<Expr>,
    pub order_by: Vec<OrderingTerm>,
    pub filter: Option<Box<Expr>>,
}
/// Complete expression variants without any catalog or executor references.
#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Literal(Literal),
    Identifier(Vec<Name>),
    /// TRUE/FALSE are identifiers first; the binder uses this value only if unresolved.
    BooleanName {
        name: Name,
        value: bool,
    },
    Parameter(String),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Collate {
        expr: Box<Expr>,
        collation: Name,
    },
    IsNull {
        expr: Box<Expr>,
        negated: bool,
    },
    Between {
        expr: Box<Expr>,
        low: Box<Expr>,
        high: Box<Expr>,
        negated: bool,
    },
    In {
        expr: Box<Expr>,
        set: InSet,
        negated: bool,
    },
    Pattern {
        op: PatternOp,
        expr: Box<Expr>,
        pattern: Box<Expr>,
        escape: Option<Box<Expr>>,
        negated: bool,
    },
    Case {
        operand: Option<Box<Expr>>,
        branches: Vec<(Expr, Expr)>,
        else_expr: Option<Box<Expr>>,
    },
    Cast {
        expr: Box<Expr>,
        type_name: Option<TypeName>,
    },
    Exists(Box<Select>),
    Subquery(Box<Select>),
    Function(FunctionCall),
    Row(Vec<Expr>),
    Parenthesized(Box<Expr>),
    Raise {
        action: Conflict,
        message: Option<Name>,
    },
}
