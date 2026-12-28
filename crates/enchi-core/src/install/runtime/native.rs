// ./crates/enchi-core/src/install/runtime/native.rs
//! Archive-based runtime installation flow used by prebuilt runtime providers.

use crate::context::AppContext;
use crate::error::EnchiError;

use super::super::archive::{download_package, extract_archive, move_directory};
use super::super::pending::{Claim, Stage};
use super::super::types::{InstallOutcome, InstallPlan};
use super::shared::{
    ProgressTracker, cleanup_paths, complete_install, remove_existing_install_dir,
    run_before_install_hooks, seed_progress, staging_dir, versions_dir,
};

pub(super) fn install_runtime_via_archive(
    ctx: &AppContext,
    plan: &InstallPlan,
    force: bool,
    claim: &Claim,
    progress: &mut ProgressTracker<'_>,
) -> Result<InstallOutcome, EnchiError> {
    remove_existing_install_dir(plan, force)?;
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
    }

    outcome
}
