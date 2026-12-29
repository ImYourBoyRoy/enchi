// ./crates/enchi-core/src/install/runtime/mod.rs
//! Runtime installation execution, validation, shim refresh, and base-venv creation.

mod native;
mod shared;
mod source;

use std::fs;

use crate::context::AppContext;
use crate::error::EnchiError;
use crate::removal;

use super::pending::{Claim, Leftover, Stage, discard_interrupted};
use super::report::io_error;
use super::types::{InstallOutcome, InstallPlan, install_receipt};

/// Install, first removing what earlier interrupted installs left, or finishing this version's
/// if its files are already in place.
pub(super) fn install_runtime(
    ctx: &AppContext,
    plan: &InstallPlan,
    force: bool,
    on_progress: Option<&mut dyn FnMut(&str)>,
) -> Result<InstallOutcome, EnchiError> {
    let mut progress = shared::ProgressTracker::new(on_progress);
    let versions_dir = shared::versions_dir(plan)?;
    fs::create_dir_all(versions_dir).map_err(io_error)?;
    for version in discard_interrupted(versions_dir) {
        progress.push(
            "cleanup",
            format!("removed what an interrupted install of {version} left behind"),
        );
    }

    let claim = Claim::for_install(&plan.install_dir)?;
    if let Leftover::Finishable(previous) = claim.leftover() {
        if !force {
            progress.push(
                "resume",
                format!(
                    "finishing the interrupted install of {}",
                    previous.resolved_version
                ),
            );
            match shared::complete_install(ctx, &previous, &mut progress) {
                Ok(outcome) => {
                    claim.forget();
                    return Ok(outcome);
                }
                // Past the receipt the runtime is complete; what failed is a shim or a hook.
                Err(error) if install_receipt(&previous.install_dir).is_some() => {
                    claim.forget();
                    return Err(error);
                }
                Err(error) => progress.push(
                    "resume",
                    format!("it cannot be finished, so installing it again: {error}"),
                ),
            }
        }
        claim.discard()?;
    }
    // An empty folder holds nothing, and is what a cut between creating and marking it leaves.
    if plan.install_dir.exists() && !force && !removal::remove_if_empty(&plan.install_dir) {
        return Err(EnchiError::VersionAlreadyInstalled(
            plan.resolved_version.clone(),
        ));
    }

    claim.record(Stage::Building, plan)?;
    let outcome = if plan.provider.ends_with("-cpython-source") {
        source::install_runtime_via_cpython_source(ctx, plan, force, &claim, &mut progress)
    } else {
        native::install_runtime_via_archive(ctx, plan, force, &claim, &mut progress)
    };
    // A failed install has removed its own files, so only an interrupted one keeps its record.
    claim.forget();
    outcome
}
