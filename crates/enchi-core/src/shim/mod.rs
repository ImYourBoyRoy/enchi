// ./crates/enchi-core/src/shim/mod.rs
//! Shim generation, executable dispatch, and rehash support.

mod exec;
mod paths;
mod rehash;
mod render;
mod tests;
mod types;

pub use exec::{cmd_exec, exec_command};
pub(crate) use paths::holds_enchi_shim;
pub use rehash::cmd_rehash;
pub(crate) use rehash::owned_shim_files;
pub(crate) use rehash::{rehash_after_change, rehash_shims, rehash_shims_at_startup};
