// ./crates/enchi-core/src/install/runtime/source.rs
//! Source-build installation flow for native CPython source providers.

use std::fs;

use crate::context::AppContext;
use crate::error::EnchiError;
use crate::preflight::ensure_source_build_ready;
use crate::removal;

use super::super::archive::{download_package, extract_archive};
use super::super::pending::{Claim, Stage};
use super::super::report::io_error;
use super::super::runtime_support::{Libraries, build_cpython_source_install};
use super::super::types::{InstallOutcome, InstallPlan};
use super::shared::{
    ProgressTracker, cleanup_paths, complete_install, run_before_install_hooks, seed_progress,
    set_aside_existing_install, staging_dir, versions_dir,
};

pub(super) fn install_runtime_via_cpython_source(
    ctx: &AppContext,
    plan: &InstallPlan,
    force: bool,
    claim: &Claim,
    progress: &mut ProgressTracker<'_>,
) -> Result<InstallOutcome, EnchiError> {
    // Before anything is removed or downloaded.
    ensure_source_build_ready()?;
    let replaced = set_aside_existing_install(plan, force)?;
    run_before_install_hooks(ctx, plan)?;

    let versions_dir = versions_dir(plan)?;
    let source_dir = staging_dir(versions_dir, plan, "building-source");
    let build_dir = staging_dir(versions_dir, plan, "building-work");
    seed_progress(
        progress,
        plan,
        format!("fetching source archive from {}", plan.download_url),
    );

    let outcome = (|| {
        download_package(ctx, plan, Some(&mut |step| progress.push("download", step)))?;
        extract_archive(plan, &source_dir)?;
        progress.push(
            "extract",
            format!("unpacked source archive into {}", source_dir.display()),
        );
        fs::create_dir_all(&build_dir).map_err(io_error)?;
        progress.push(
            "workspace",
            format!("created build workspace at {}", build_dir.display()),
        );
        let mut build_progress = |step: &str| {
            // Steps from the builder already include a phase prefix.
            if let Some((phase, detail)) = step.split_once(':') {
                progress.push(phase.trim(), detail.trim());
            } else {
                progress.push("build", step);
            }
        };
        // Should the build be cut off from here on, the mark says the folder is this install's.
        removal::mark_incomplete(&plan.install_dir).map_err(io_error)?;
        build_cpython_source_install(
            plan,
            &source_dir,
            &build_dir,
            &ctx.root.join("logs"),
            &Libraries {
                root: ctx.root.clone(),
                cache_dir: ctx.cache_dir(),
            },
            Some(&mut build_progress),
        )?;
        claim.record(Stage::Placed, plan)?;
        progress.push(
            "install",
            format!(
                "installed compiled runtime into {}",
                plan.install_dir.display()
            ),
        );
        complete_install(ctx, plan, progress)
    })();

    cleanup_paths(&[source_dir.as_path(), build_dir.as_path()]);
    if outcome.is_err() {
        cleanup_paths(&[plan.install_dir.as_path()]);
    } else {
        replaced.discard();
    }

    outcome
}
