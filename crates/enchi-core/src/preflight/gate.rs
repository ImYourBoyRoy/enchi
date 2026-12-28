// ./crates/enchi-core/src/preflight/gate.rs
//! Hard preflight gate used before source compiles so installs fail early with actionable errors.

use crate::error::EnchiError;

use super::packages::ensure_build_packages;

pub(crate) fn ensure_source_build_ready() -> Result<(), EnchiError> {
    ensure_build_packages().map_err(EnchiError::Io)
}
