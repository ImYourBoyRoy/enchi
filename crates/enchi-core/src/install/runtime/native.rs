// ./crates/enchi-core/src/install/runtime/native.rs
//! Archive-based runtime installation flow used by prebuilt runtime providers.

use crate::context::AppContext;
use crate::error::EnchiError;
use crate::removal;

use super::super::archive::{download_package, extract_archive, move_directory};
use super::super::pending::{Claim, Stage};
use super::super::report::io_error;
use super::super::types::{InstallOutcome, InstallPlan};
use super::shared::{
    ProgressTracker, cleanup_paths, complete_install, run_before_install_hooks, seed_progress,
    set_aside_existing_install, staging_dir, versions_dir,
};

pub(super) fn install_runtime_via_archive(
    ctx: &AppContext,
    plan: &InstallPlan,
    force: bool,
    claim: &Claim,
    progress: &mut ProgressTracker<'_>,
) -> Result<InstallOutcome, EnchiError> {
    let replaced = set_aside_existing_install(plan, force)?;
    run_before_install_hooks(ctx, plan)?;
    let staging_dir = staging_dir(versions_dir(plan)?, plan, "installing");
    seed_progress(
        progress,
        plan,
        format!("fetching package from {}", plan.download_url),
    );
    download_package(ctx, plan, Some(&mut |step| progress.push("download", step)))?;

    let outcome = (|| {
        extract_archive(plan, &staging_dir)?;
        progress.push(
            "extract",
            format!("unpacked archive into {}", staging_dir.display()),
        );
        // Marked before it moves, so the folder never exists unfinished and unmarked.
        removal::mark_incomplete(&staging_dir).map_err(io_error)?;
        move_directory(&staging_dir, &plan.install_dir)?;
        claim.record(Stage::Placed, plan)?;
        progress.push(
            "install",
            format!("moved runtime files into {}", plan.install_dir.display()),
        );
        complete_install(ctx, plan, progress)
    })();

    if outcome.is_err() {
        cleanup_paths(&[staging_dir.as_path(), plan.install_dir.as_path()]);
    } else {
        replaced.discard();
    }

    outcome
}
