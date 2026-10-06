//! Obviously-correct in-memory reference implementations of the storage contracts.
//!
//! The models favour clarity over speed (whole-state snapshots per savepoint, linear index
//! search) and are the executable specification the contract suites compare real
//! implementations against.

mod btree;
mod pager;

pub use btree::{ModelBtree, ModelCursor};
pub use pager::ModelPager;

use mica_types::{Error, ResultCode};

pub(crate) fn misuse(message: &str) -> Error {
    Error::new(ResultCode::Misuse, message)
}
