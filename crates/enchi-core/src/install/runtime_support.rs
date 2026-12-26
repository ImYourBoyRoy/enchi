// ./crates/enchi-core/src/install/runtime_support.rs
//! Shared subprocess, alias, and pip-bootstrap helpers for runtime installation flows.

use crate::process::PyenvCommandExt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::context::AppContext;
use crate::error::PyenvError;
use crate::preflight::{
    add_posix_shm, android_source_build_env, compiler_api_level, is_termux_environment,
    macos_source_build_env, resolve_termux_prefix,
};

use super::archive::run_python;
use super::report::{format_command_output_suffix, io_error};
use super::types::InstallPlan;

pub(super) fn run_python_build_install(
    ctx: &AppContext,
    python_build: &Path,
    version: &str,
    prefix: &Path,
) -> Result<(), PyenvError> {
    let cache_dir = ctx.cache_dir().join("python-build");
    fs::create_dir_all(&cache_dir).map_err(io_error)?;

    let output = Command::new(python_build)
        .headless()
        .arg(version)
        .arg(prefix)
        .current_dir(&ctx.dir)
        .env("PYENV_ROOT", &ctx.root)
        .env("ENCHI_ROOT", &ctx.root)
        .env("PYTHON_BUILD_CACHE_PATH", cache_dir)
        .output()
        .map_err(|error| {
            PyenvError::Io(format!(
                "enchi: failed to execute {}: {error}",
                python_build.display()
            ))
        })?;

    if output.status.success() {
        return Ok(());
    }

    Err(PyenvError::Io(format!(
        "enchi: python-build failed for `{version}` with exit code {}{}",
        output.status.code().unwrap_or(1),
        format_command_output_suffix(&output.stdout, &output.stderr)
    )))
}

pub(super) fn build_cpython_source_install(
    plan: &InstallPlan,
    source_dir: &Path,
    build_dir: &Path,
    on_progress: Option<&mut dyn FnMut(&str)>,
) -> Result<(), PyenvError> {
    let configure_script = source_dir.join("configure");
    if !configure_script.is_file() {
        return Err(PyenvError::Io(format!(
            "enchi: extracted source tree is missing {}",
            configure_script.display()
        )));
    }

    if is_termux_environment()
        && let Some(prefix) = resolve_termux_prefix()
    {
        add_posix_shm(source_dir, &prefix).map_err(super::report::io_error)?;
    }

    let emit = |on_progress: &mut Option<&mut dyn FnMut(&str)>, phase: &str, detail: String| {
        if let Some(callback) = on_progress.as_mut() {
            callback(&format!("{phase}: {detail}"));
        }
    };

    let mut on_progress = on_progress;
    let prefix_arg = format!("--prefix={}", plan.install_dir.display());
    let mut configure = Command::new("sh");
    configure
        .headless()
        .current_dir(build_dir)
        .arg(&configure_script)
        .arg(&prefix_arg)
        .arg("--with-ensurepip=install");
    if plan.free_threaded {
        configure.arg("--disable-gil");
    }
    apply_source_build_env(&mut configure);
    emit(
        &mut on_progress,
        "configure",
        format!(
            "running configure for {} (OpenSSL/toolchain flags applied when available)",
            plan.resolved_version
        ),
    );
    run_checked_process(
        configure,
        format!("configure source build for `{}`", plan.resolved_version),
    )?;

    let jobs = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1);
    let mut make = Command::new("make");
    make.headless()
        .current_dir(build_dir)
        .arg(format!("-j{jobs}"));
    apply_source_build_env(&mut make);
    apply_make_shell(&mut make);
    emit(
        &mut on_progress,
        "compile",
        format!(
            "compiling {} with make -j{jobs} (this can take several minutes)",
            plan.resolved_version
        ),
    );
    run_checked_process(make, format!("build `{}`", plan.resolved_version))?;

    let mut install = Command::new("make");
    install.headless().current_dir(build_dir).arg("install");
    apply_source_build_env(&mut install);
    apply_make_shell(&mut install);
    emit(
        &mut on_progress,
        "install",
        format!(
            "installing compiled {} into {}",
            plan.resolved_version,
            plan.install_dir.display()
        ),
    );
    run_checked_process(
        install,
        format!(
            "install `{}` into {}",
            plan.resolved_version,
            plan.install_dir.display()
        ),
    )
}

fn run_checked_process(mut command: Command, description: String) -> Result<(), PyenvError> {
    let output = command
        .output()
        .map_err(|error| PyenvError::Io(format!("enchi: failed to {description}: {error}")))?;

    if output.status.success() {
        return Ok(());
    }

    Err(PyenvError::Io(format!(
        "enchi: failed to {description} with exit code {}{}",
        output.status.code().unwrap_or(1),
        format_command_output_suffix(&output.stdout, &output.stderr)
    )))
}

/// CPython's Makefile runs its recipes with `/bin/sh`, which older Android versions do not have.
fn apply_make_shell(make: &mut Command) {
    if is_termux_environment()
        && let Some(prefix) = resolve_termux_prefix()
    {
        make.arg(format!("SHELL={} -e", prefix.join("bin/sh").display()));
    }
}

fn apply_source_build_env(command: &mut Command) {
    // Runtime OS checks keep macOS OpenSSL env helpers compiled on all hosts (CI/Linux)
    // while still applying them only when installing on macOS.
    if std::env::consts::OS == "macos" {
        for (key, value) in macos_source_build_env() {
            command.env(key, value);
        }
    }

    if (cfg!(target_os = "android") || is_termux_environment())
        && let Some(prefix) = resolve_termux_prefix()
    {
        for (key, value) in android_source_build_env(&prefix, compiler_api_level(&prefix)) {
            command.env(key, value);
        }
    }
}

pub(super) fn ensure_unix_runtime_aliases(
    prefix: &Path,
    runtime_version: &str,
) -> Result<(), PyenvError> {
    let bin_dir = prefix.join("bin");
    if !bin_dir.is_dir() {
        return Ok(());
    }

    let parts = runtime_version.split('.').collect::<Vec<_>>();
    let major = parts.first().copied().unwrap_or("3");
    let major_minor = parts.iter().take(2).copied().collect::<Vec<_>>().join(".");

    let python_candidates = [
        bin_dir.join("python"),
        bin_dir.join("python3"),
        bin_dir.join(format!("python{major}")),
        bin_dir.join(format!("python{major_minor}")),
    ];
    if let Some(source) = first_existing_file(&python_candidates) {
        ensure_path_alias(&source, &bin_dir.join("python3"))?;
        ensure_path_alias(&source, &bin_dir.join("python"))?;
    }

    let pip_candidates = [
        bin_dir.join("pip"),
        bin_dir.join("pip3"),
        bin_dir.join(format!("pip{major}")),
        bin_dir.join(format!("pip{major_minor}")),
    ];
    if let Some(source) = first_existing_file(&pip_candidates) {
        ensure_path_alias(&source, &bin_dir.join("pip3"))?;
        ensure_path_alias(&source, &bin_dir.join("pip"))?;
    }

    Ok(())
}

#[cfg(windows)]
pub(super) fn ensure_windows_runtime_aliases(prefix: &Path) -> Result<(), PyenvError> {
    let python = prefix.join("python.exe");
    if python.is_file() {
        ensure_path_alias(&python, &prefix.join("python3.exe"))?;
    }

    let scripts = prefix.join("Scripts");
    if scripts.is_dir() {
        let pip = scripts.join("pip.exe");
        if pip.is_file() {
            ensure_path_alias(&pip, &scripts.join("pip3.exe"))?;
        }
    }

    Ok(())
}

fn first_existing_file(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().find(|path| path.is_file()).cloned()
}

fn ensure_path_alias(source: &Path, destination: &Path) -> Result<(), PyenvError> {
    if source == destination || destination.exists() {
        return Ok(());
    }

    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let link_target = if source.parent() == destination.parent() {
            PathBuf::from(
                source
                    .file_name()
                    .ok_or_else(|| PyenvError::Io("enchi: invalid alias source".to_string()))?,
            )
        } else {
            source.to_path_buf()
        };

        match symlink(&link_target, destination) {
            Ok(_) => Ok(()),
            Err(error) => {
                fs::copy(source, destination).map_err(|copy_error| {
                    PyenvError::Io(format!(
                        "enchi: failed to create alias {} -> {}: {error}; copy fallback also failed: {copy_error}",
                        destination.display(),
                        source.display()
                    ))
                })?;
                Ok(())
            }
        }
    }

    #[cfg(not(unix))]
    {
        fs::copy(source, destination).map_err(io_error)?;
        Ok(())
    }
}

pub(super) fn ensure_pip_available(python_executable: &Path) -> Result<bool, PyenvError> {
    if run_python(python_executable, &["-m", "pip", "--version"]).is_ok() {
        return Ok(true);
    }

    run_python(python_executable, &["-m", "ensurepip", "--default-pip"])?;
    run_python(python_executable, &["-m", "pip", "--version"])?;
    Ok(true)
}

/// Best-effort `python -m pip install -U pip` after a fresh interpreter or venv is created.
pub(super) fn upgrade_pip_latest(python_executable: &Path) -> bool {
    run_python(python_executable, &["-m", "pip", "install", "-U", "pip"]).is_ok()
}
