// ./crates/enchi-core/src/install/runtime/source.rs
//! Source-build installation flow for native CPython source providers.

use std::fs;

use crate::context::AppContext;
use crate::error::EnchiError;
use crate::preflight::ensure_source_build_ready;
use crate::removal;

use super::super::archive::{download_package, extract_archive, validate_python};
use super::super::report::io_error;
use super::super::runtime_support::{build_cpython_source_install, ensure_unix_runtime_aliases};
use super::super::types::{InstallOutcome, InstallPlan};
use super::shared::{
    ProgressTracker, bootstrap_pip_with_upgrade, cleanup_paths, create_base_venv_if_requested,
    finalize_install, run_before_install_hooks, seed_progress, set_aside_existing_install,
    staging_dir, versions_dir,
};

pub(super) fn install_runtime_via_cpython_source(
    ctx: &AppContext,
    plan: &InstallPlan,
    force: bool,
    on_progress: Option<&mut dyn FnMut(&str)>,
) -> Result<InstallOutcome, EnchiError> {
    // Before anything is removed or downloaded.
    ensure_source_build_ready()?;
    let replaced = set_aside_existing_install(plan, force)?;
    run_before_install_hooks(ctx, plan)?;

    let versions_dir = versions_dir(plan)?;
    fs::create_dir_all(versions_dir).map_err(io_error)?;
    let mark = plan.install_dir.join(removal::INCOMPLETE_MARK);
    let source_dir = staging_dir(versions_dir, plan, "building-source");
    let build_dir = staging_dir(versions_dir, plan, "building-work");
    let mut progress = ProgressTracker::new(on_progress);
    seed_progress(
        &mut progress,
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
        // Should the build be cut off from here on, this lets `install --force` and `uninstall`
        // take the folder.
        fs::create_dir_all(&plan.install_dir).map_err(io_error)?;
        fs::write(&mark, "").map_err(io_error)?;
        build_cpython_source_install(
            plan,
            &source_dir,
            &build_dir,
            &ctx.root.join("logs"),
            Some(&mut build_progress),
        )?;
        progress.push(
            "install",
            format!(
                "installed compiled runtime into {}",
                plan.install_dir.display()
            ),
        );
        ensure_unix_runtime_aliases(&plan.install_dir, &plan.runtime_version)?;
        progress.push(
            "aliases",
            "ensured python/pip aliases exist in the runtime bin directory",
        );
        validate_python(&plan.python_executable)?;
        progress.push(
            "verify",
            format!(
                "validated interpreter at {}",
                plan.python_executable.display()
            ),
        );

        let pip_bootstrapped = bootstrap_pip_with_upgrade(plan, &mut progress)?;

        let base_venv_created = create_base_venv_if_requested(plan, &mut progress)?;
        finalize_install(ctx, plan, pip_bootstrapped, base_venv_created, progress)
    })();

    cleanup_paths(&[source_dir.as_path(), build_dir.as_path()]);
    if outcome.is_err() {
        cleanup_paths(&[plan.install_dir.as_path()]);
    } else {
        let _ = fs::remove_file(&mark);
        replaced.discard();
    }

    outcome
}
