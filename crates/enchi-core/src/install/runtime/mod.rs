// ./crates/enchi-core/src/install/runtime/mod.rs
//! Runtime installation execution, validation, shim refresh, and base-venv creation.

mod native;
mod shared;
mod source;

use crate::context::AppContext;
use crate::error::EnchiError;

use super::types::{InstallOutcome, InstallPlan};

pub(super) fn install_runtime(
    ctx: &AppContext,
    plan: &InstallPlan,
    force: bool,
    on_progress: Option<&mut dyn FnMut(&str)>,
) -> Result<InstallOutcome, EnchiError> {
    if plan.provider.ends_with("-cpython-source") {
        return source::install_runtime_via_cpython_source(ctx, plan, force, on_progress);
    }

    native::install_runtime_via_archive(ctx, plan, force, on_progress)
}
