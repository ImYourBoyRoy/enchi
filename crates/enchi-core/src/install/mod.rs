// ./crates/enchi-core/src/install/mod.rs
//! Install planning, provider discovery, download/extraction, and runtime provisioning.

mod archive;
mod build_log;
pub(crate) mod checksum;
mod compiler_compat;
mod fetch;
mod openssl;
mod pending;
mod plans;
mod platform;
mod providers;
mod report;
mod runtime;
mod runtime_support;
mod source_patches;
mod types;

pub(crate) use openssl::{VERSION_FILE as LIBRARY_VERSION_FILE, refresh as refresh_libraries};
pub(crate) use pending::{
    Leftover, discard_interrupted, interrupted, interrupted_notes, is_incomplete,
};
pub use plans::{cmd_available, cmd_install, resolve_install_plan};
pub use types::{InstallCommandOptions, InstallOutcome, InstallPlan, install_receipt};

use crate::context::AppContext;
use crate::error::EnchiError;

use self::runtime::install_runtime;

pub fn install_runtime_plan(
    ctx: &AppContext,
    plan: &InstallPlan,
    force: bool,
) -> Result<InstallOutcome, EnchiError> {
    install_runtime_plan_with_progress(ctx, plan, force, None)
}

pub fn install_runtime_plan_with_progress(
    ctx: &AppContext,
    plan: &InstallPlan,
    force: bool,
    on_progress: Option<&mut dyn FnMut(&str)>,
) -> Result<InstallOutcome, EnchiError> {
    install_runtime(ctx, plan, force, on_progress)
}

#[cfg(test)]
mod tests;
