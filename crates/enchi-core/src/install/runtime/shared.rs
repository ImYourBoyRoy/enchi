// ./crates/enchi-core/src/install/runtime/shared.rs
//! Shared install-flow helpers for hooks, staging paths, progress, and cleanup.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use crate::catalog::compare_version_names;
use crate::context::AppContext;
use crate::error::EnchiError;
use crate::plugin::run_hook_scripts;
use crate::removal::{self, SetAside};
use crate::shim::rehash_shims;

use super::super::archive::{
    ensure_pip_wrappers, run_python, validate_python, write_install_receipt,
};
use super::super::report::{io_error, progress_step, sanitize_for_fs, unique_suffix};
#[cfg(windows)]
use super::super::runtime_support::ensure_windows_runtime_aliases;
use super::super::runtime_support::{
    ensure_pip_available, ensure_unix_runtime_aliases, upgrade_pip_latest,
};
use super::super::types::{InstallOutcome, InstallPlan};

pub(super) struct ProgressTracker<'a> {
    steps: Vec<String>,
    on_step: Option<&'a mut dyn FnMut(&str)>,
}

impl<'a> ProgressTracker<'a> {
    pub(super) fn new(on_step: Option<&'a mut dyn FnMut(&str)>) -> Self {
        Self {
            steps: Vec::new(),
            on_step,
        }
    }

    pub(super) fn push<S: Into<String>, T: Into<String>>(&mut self, phase: S, detail: T) {
        let step = progress_step(phase, detail);
        if let Some(on_step) = self.on_step.as_mut() {
            on_step(&step);
        }
        self.steps.push(step);
    }

    pub(super) fn take_steps(&mut self) -> Vec<String> {
        std::mem::take(&mut self.steps)
    }
}

/// A forced reinstall replaces a runtime, and with it every package installed into it, so the old
/// one is only set aside until the new one is in place.
pub(super) fn set_aside_existing_install(
    plan: &InstallPlan,
    force: bool,
) -> Result<SetAside, EnchiError> {
    let install_dir = &plan.install_dir;
    // An empty folder holds nothing to lose.
    if !install_dir.exists() || removal::remove_if_empty(install_dir) {
        return Ok(SetAside::nothing(install_dir));
    }
    if !force {
        return Err(EnchiError::VersionAlreadyInstalled(
            plan.resolved_version.clone(),
        ));
    }
    if !removal::is_link(install_dir) && !removal::is_runtime(install_dir) {
        return Err(EnchiError::Io(format!(
            "enchi: {} exists and is not a Python runtime, so it will not be replaced; move it yourself",
            install_dir.display()
        )));
    }
    if removal::has_nested_envs(install_dir) {
        return Err(EnchiError::Io(format!(
            "enchi: {} has environments inside it, which replacing it would delete; move or delete them first",
            install_dir.join("envs").display()
        )));
    }
    // The leading dot keeps the parked copy out of the list of installed versions.
    let parked = install_dir.with_file_name(format!(
        ".replaced-{}-{}",
        sanitize_for_fs(&plan.resolved_version),
        unique_suffix()
    ));
    SetAside::park(install_dir, parked).map_err(io_error)
}

pub(super) fn run_before_install_hooks(
    ctx: &AppContext,
    plan: &InstallPlan,
) -> Result<(), EnchiError> {
    run_hook_scripts(ctx, "install", &hook_env(plan, "before")).map(|_| ())
}

pub(super) fn run_after_install_hooks(
    ctx: &AppContext,
    plan: &InstallPlan,
) -> Result<(), EnchiError> {
    run_hook_scripts(ctx, "install", &hook_env(plan, "after")).map(|_| ())
}

pub(super) fn versions_dir(plan: &InstallPlan) -> Result<&Path, EnchiError> {
    plan.install_dir
        .parent()
        .ok_or_else(|| EnchiError::Io("enchi: invalid install directory".to_string()))
}

/// The leading dot keeps the folder out of `installed_version_names`, so it is never listed or
/// given shims, even when an interrupted install leaves it behind.
pub(super) fn staging_dir(versions_dir: &Path, plan: &InstallPlan, label: &str) -> PathBuf {
    versions_dir.join(format!(
        ".{label}-{}-{}",
        sanitize_for_fs(&plan.resolved_version),
        unique_suffix()
    ))
}

pub(super) fn seed_progress(
    tracker: &mut ProgressTracker<'_>,
    plan: &InstallPlan,
    download_detail: String,
) {
    tracker.push(
        "plan",
        format!(
            "resolved {} -> {} via {} [{}]",
            plan.requested_version, plan.resolved_version, plan.provider, plan.architecture
        ),
    );
    tracker.push("download", download_detail);
}

fn create_base_venv_if_requested(
    plan: &InstallPlan,
    progress: &mut ProgressTracker<'_>,
) -> Result<bool, EnchiError> {
    let mut base_venv_created = false;
    if plan.create_base_venv
        && let Some(base_venv_path) = &plan.base_venv_path
    {
        progress.push(
            "venv",
            format!(
                "creating base virtual environment at {}",
                base_venv_path.display()
            ),
        );
        let base_venv_arg = base_venv_path.display().to_string();
        // `--clear` replaces whatever an interrupted attempt left there.
        run_python(
            &plan.python_executable,
            &["-m", "venv", "--clear", base_venv_arg.as_str()],
        )?;
        base_venv_created = true;
    }
    Ok(base_venv_created)
}

/// Releases before 2.7.9 and 3.4 have no `ensurepip`, so there is nothing to get pip from.
fn predates_bundled_pip(plan: &InstallPlan) -> bool {
    compare_version_names(&plan.runtime_version, "3.4") == Ordering::Less
        && run_python(&plan.python_executable, &["-c", "import ensurepip"]).is_err()
}

fn bootstrap_pip_with_upgrade(
    plan: &InstallPlan,
    progress: &mut ProgressTracker<'_>,
) -> Result<bool, EnchiError> {
    if !plan.bootstrap_pip {
        return Ok(false);
    }

    progress.push("pip", "ensuring pip is available");
    let pip_available = match ensure_pip_available(&plan.python_executable) {
        Ok(available) => available,
        Err(_) if predates_bundled_pip(plan) => {
            progress.push(
                "pip",
                format!(
                    "warning: Python {} comes without pip (2.7.9 and 3.4 were the first to \
                     include it); installed without it",
                    plan.runtime_version
                ),
            );
            false
        }
        Err(error) => return Err(error),
    };
    if plan.provider.starts_with("windows-") {
        ensure_pip_wrappers(plan)?;
    }
    if pip_available {
        progress.push("pip", "upgrading pip to the latest release");
        if upgrade_pip_latest(&plan.python_executable) {
            progress.push("pip", "pip upgraded successfully");
        } else {
            progress.push(
                "pip",
                "pip upgrade skipped or failed; continuing with bundled pip",
            );
        }
    }
    Ok(pip_available)
}

/// Everything that follows once a runtime's files are in place. It is safe to run again after an
/// interruption.
pub(super) fn complete_install(
    ctx: &AppContext,
    plan: &InstallPlan,
    progress: &mut ProgressTracker<'_>,
) -> Result<InstallOutcome, EnchiError> {
    // `cfg!` rather than `#[cfg]`, so that Windows still compiles the Unix helper it tests.
    if cfg!(unix) {
        ensure_unix_runtime_aliases(&plan.install_dir, &plan.runtime_version)?;
    }
    #[cfg(windows)]
    ensure_windows_runtime_aliases(&plan.install_dir)?;
    progress.push("aliases", "ensured python/pip aliases exist in the runtime");
    validate_python(&plan.python_executable)?;
    progress.push(
        "verify",
        format!(
            "validated interpreter at {}",
            plan.python_executable.display()
        ),
    );

    let pip_bootstrapped = bootstrap_pip_with_upgrade(plan, progress)?;
    let base_venv_created = create_base_venv_if_requested(plan, progress)?;
    finalize_install(ctx, plan, pip_bootstrapped, base_venv_created, progress)
}

fn finalize_install(
    ctx: &AppContext,
    plan: &InstallPlan,
    pip_bootstrapped: bool,
    base_venv_created: bool,
    progress: &mut ProgressTracker<'_>,
) -> Result<InstallOutcome, EnchiError> {
    let receipt_path = write_install_receipt(plan)?;
    progress.push(
        "receipt",
        format!("wrote install receipt to {}", receipt_path.display()),
    );
    // The receipt says the runtime is whole from here on.
    let _ = fs::remove_file(plan.install_dir.join(removal::INCOMPLETE_MARK));
    progress.push("shims", rehash_shims(ctx)?.describe());
    let detail = crate::windows_registry::apply_pep514_registration(ctx, plan)?;
    progress.push("registry", detail);
    run_after_install_hooks(ctx, plan)?;

    Ok(InstallOutcome {
        plan: plan.clone(),
        receipt_path,
        pip_bootstrapped,
        base_venv_created,
        progress_steps: progress.take_steps(),
    })
}

pub(super) fn cleanup_paths(paths: &[&Path]) {
    for path in paths {
        let _ = if path.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
    }
}

fn hook_env(plan: &InstallPlan, stage: &str) -> [(&'static str, String); 5] {
    [
        ("ENCHI_VERSION_NAME", plan.resolved_version.clone()),
        ("ENCHI_VERSION", plan.resolved_version.clone()),
        ("ENCHI_PREFIX", plan.install_dir.display().to_string()),
        ("ENCHI_HOOK_STAGE", stage.to_string()),
        ("ENCHI_INSTALL_PROVIDER", plan.provider.clone()),
    ]
}
