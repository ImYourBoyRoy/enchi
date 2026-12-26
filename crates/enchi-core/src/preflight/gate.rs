// ./crates/enchi-core/src/preflight/gate.rs
//! Hard preflight gate used before source compiles so installs fail early with actionable errors.

use crate::error::PyenvError;

use super::packages::ensure_build_packages;

pub(crate) fn ensure_source_build_ready() -> Result<(), PyenvError> {
    ensure_build_packages().map_err(PyenvError::Io)
}
