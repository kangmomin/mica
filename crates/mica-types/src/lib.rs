//! Value model and SQLite-compatible value semantics.
//!
//! This crate is the shared vocabulary of every other Mica crate: the dynamically typed
//! [`Value`], storage classes, column affinity, collating sequences, and the error type that
//! carries SQLite primary result codes. It depends on `std` only and never performs I/O.
#![forbid(unsafe_code)]

mod affinity;
pub mod aggregate;
mod bytes;
pub mod cmp;
mod collation;
pub mod convert;
pub mod datetime;
mod decimal;
mod error;
mod format;
pub mod functions;
pub mod ops;
pub mod pattern;
mod utf8;
mod value;

pub use affinity::Affinity;
pub use bytes::Bytes;
pub use collation::Collation;
pub use error::{Error, Result, ResultCode};
pub use value::{StorageClass, Value, ValueRef};
