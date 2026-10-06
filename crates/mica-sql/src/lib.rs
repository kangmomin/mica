//! SQL front end of Mica: lexer, parser and AST for the SQLite dialect (task S1).
#![forbid(unsafe_code)]

pub mod ast;
pub mod lexer;
mod parser;
mod schema;

pub use parser::{parse_all, parse_one};
pub use schema::{schema_sql, schema_sql_ctas};
