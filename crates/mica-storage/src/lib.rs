//! Storage layer of Mica: the [`vfs`] abstraction, the transactional [`pager`] and the
//! [`btree`] layer, all in the SQLite 3 file format.
//!
//! The traits in [`pager`] and [`btree`] are the frozen contracts between storage tasks. The
//! [`model`] module holds obviously-correct in-memory reference implementations, and the
//! [`contract`] module holds executable suites that any implementation must pass.
#![forbid(unsafe_code)]

pub mod btree;
#[cfg(any(test, feature = "contract"))]
pub mod contract;
pub mod model;
pub mod paged_btree;
pub mod pager;
#[cfg(test)]
mod real_tests;
pub mod record;
pub mod txn_pager;
pub mod vfs;
