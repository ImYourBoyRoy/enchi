// ./crates/enchi-core/src/install/runtime_support.rs
//! Shared subprocess, alias, and pip-bootstrap helpers for runtime installation flows.

use crate::process::EnchiCommandExt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use crate::error::EnchiError;
use crate::preflight::{
    add_posix_shm, android_source_build_env, compiler_api_level, is_termux_environment,
    macos_source_build_env, resolve_termux_prefix,
};
use crate::removal;

use super::archive::run_python;
use super::build_log::{BuildLog, StepFailure, failed_modules, ssl_module_problem, transcript};
use super::compiler_compat::{CompilerFix, compiler_command, fixes_for, flags, remaining_fixes};
use super::report::io_error;
use super::source_patches::{patch_math_sinpi, patch_ssl_for_openssl4};
use super::types::InstallPlan;

pub(super) fn build_cpython_source_install(
    plan: &InstallPlan,
    source_dir: &Path,
    build_dir: &Path,
    log_dir: &Path,
    on_progress: Option<&mut dyn FnMut(&str)>,
) -> Result<(), EnchiError> {
    let configure_script = source_dir.join("configure");
    if !configure_script.is_file() {
        return Err(EnchiError::Io(format!(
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
    if patch_ssl_for_openssl4(source_dir).map_err(io_error)? {
        emit(
            &mut on_progress,
            "patch",
            "prepared the ssl module so that it also builds with OpenSSL 4".to_string(),
        );
    }
    if patch_math_sinpi(source_dir).map_err(io_error)? {
        emit(
            &mut on_progress,
            "patch",
            "renamed the math module's own sinpi, which the C library now declares".to_string(),
        );
    }
    let log = BuildLog::create(log_dir, &plan.resolved_version);
    build_adapting_to_compiler(plan, &configure_script, build_dir, &log, &mut on_progress)
}

/// One run of `configure`, `make` and `make install`.
struct Attempt {
    result: Result<(), EnchiError>,
    /// What the compiling steps printed, to look for settings that would have helped.
    transcript: String,
    /// It compiled, but without `ssl`. No compiler setting brings that back.
    without_ssl: bool,
    /// Other modules that were left out.
    failed_modules: Vec<String>,
}

impl From<StepFailure> for Attempt {
    fn from(failure: StepFailure) -> Self {
        Self {
            result: Err(failure.error),
            transcript: failure.output,
            without_ssl: false,
            failed_modules: Vec::new(),
        }
    }
}

/// Builds, and does it again from a clean build folder for as long as the compiler's complaints
/// point at a setting that has not been tried.
fn build_adapting_to_compiler(
    plan: &InstallPlan,
    configure_script: &Path,
    build_dir: &Path,
    log: &BuildLog,
    on_progress: &mut Option<&mut dyn FnMut(&str)>,
) -> Result<(), EnchiError> {
    let mut fixes: Vec<&'static CompilerFix> = Vec::new();
    loop {
        let attempt = build_once(plan, configure_script, build_dir, log, &fixes, on_progress);
        // A module that does not compile does not fail `make`, so look at successes too.
        let mut more = fixes_for(&attempt.transcript, &fixes);
        if more.is_empty() && attempt.result.is_err() && !attempt.without_ssl && !fixes.is_empty() {
            more = remaining_fixes(&fixes);
        }
        if more.is_empty() {
            if attempt.result.is_ok()
                && !attempt.failed_modules.is_empty()
                && let Some(callback) = on_progress.as_mut()
            {
                callback(&format!(
                    "warning: Python {} was built without these modules, which did not compile \
                     or import on this system: {}",
                    plan.resolved_version,
                    attempt.failed_modules.join(", ")
                ));
            }
            return attempt.result.map_err(|error| {
                if fixes.is_empty() {
                    error
                } else {
                    EnchiError::Io(format!(
                        "{error}\nalso tried for this system's compiler: {}",
                        flags(&fixes)
                    ))
                }
            });
        }

        let note = format!(
            "this compiler rejects some of Python {}'s code; building again with {}",
            plan.resolved_version,
            flags(&more)
        );
        log.note(&note);
        if let Some(callback) = on_progress.as_mut() {
            callback(&format!("compatibility: {note}"));
        }
        fixes.extend(more);
        // `configure` has to run again: its own test programs are compiled with these too.
        fs::remove_dir_all(build_dir).map_err(io_error)?;
        fs::create_dir_all(build_dir).map_err(io_error)?;
        if plan.install_dir.exists() {
            fs::remove_dir_all(&plan.install_dir).map_err(io_error)?;
        }
        // Emptied for the next attempt, and still this install's.
        removal::mark_incomplete(&plan.install_dir).map_err(io_error)?;
    }
}

fn build_once(
    plan: &InstallPlan,
    configure_script: &Path,
    build_dir: &Path,
    log: &BuildLog,
    fixes: &[&'static CompilerFix],
    on_progress: &mut Option<&mut dyn FnMut(&str)>,
) -> Attempt {
    let emit = |on_progress: &mut Option<&mut dyn FnMut(&str)>, phase: &str, detail: String| {
        if let Some(callback) = on_progress.as_mut() {
            callback(&format!("{phase}: {detail}"));
        }
    };

    let prefix_arg = format!("--prefix={}", plan.install_dir.display());
    let mut configure = Command::new("sh");
    configure
        .headless()
        .current_dir(build_dir)
        .arg(configure_script)
        .arg(&prefix_arg)
        .arg("--with-ensurepip=install");
    if plan.free_threaded {
        configure.arg("--disable-gil");
    }
    apply_source_build_env(&mut configure);
    apply_compiler_fixes(&mut configure, fixes);
    emit(
        on_progress,
        "configure",
        format!(
            "running configure for {} (OpenSSL/toolchain flags applied when available)",
            plan.resolved_version
        ),
    );
    if let Err(failure) = log.run(
        configure,
        &format!("configure source build for `{}`", plan.resolved_version),
    ) {
        return failure.into();
    }

    if let Err(failure) = compile_ssl_first(plan, build_dir, log, fixes, on_progress) {
        return failure.into();
    }

    let jobs = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1);
    let mut make = Command::new("make");
    make.headless()
        .current_dir(build_dir)
        .arg(format!("-j{jobs}"));
    apply_source_build_env(&mut make);
    apply_compiler_fixes(&mut make, fixes);
    apply_make_shell(&mut make);
    emit(
        on_progress,
        "compile",
        format!(
            "compiling {} with make -j{jobs} (this can take several minutes)",
            plan.resolved_version
        ),
    );
    let built = match log.run(make, &format!("build `{}`", plan.resolved_version)) {
        Ok(built) => built,
        Err(failure) => return failure.into(),
    };
    // Stop here: pip cannot download anything without `ssl`.
    if let Some(reason) = ssl_module_problem(&built.stdout, &built.stderr) {
        return Attempt {
            result: Err(EnchiError::Io(format!(
                "enchi: Python {} built without a working `ssl` module, so it was not installed\n  \
                 {reason}{}\n{SSL_ADVICE}",
                plan.resolved_version,
                log.pointer()
            ))),
            transcript: transcript(&built),
            without_ssl: true,
            failed_modules: Vec::new(),
        };
    }

    let mut install = Command::new("make");
    install.headless().current_dir(build_dir).arg("install");
    apply_source_build_env(&mut install);
    apply_compiler_fixes(&mut install, fixes);
    apply_make_shell(&mut install);
    emit(
        on_progress,
        "install",
        format!(
            "installing compiled {} into {}",
            plan.resolved_version,
            plan.install_dir.display()
        ),
    );
    let installed = log.run(
        install,
        &format!(
            "install `{}` into {}",
            plan.resolved_version,
            plan.install_dir.display()
        ),
    );
    let mut all = transcript(&built);
    // `make install` runs the new interpreter and ignores some of its failures.
    let result = match installed {
        Ok(output) => {
            all.push_str(&transcript(&output));
            check_interpreter_runs(plan, &mut all, log)
        }
        Err(failure) => {
            all.push_str(&failure.output);
            Err(failure.error)
        }
    };
    Attempt {
        result,
        transcript: all,
        without_ssl: false,
        failed_modules: failed_modules(&built.stdout, &built.stderr),
    }
}

/// What a new interpreter has to get through. Whether a miscompiled one crashes can depend on
/// where each object happens to land in memory, so this makes a few hundred `ctypes` objects
/// instead of relying on one import. pip is what the user runs next.
const EXERCISE_INTERPRETER: &str = "\
try:
    import ctypes
except ImportError:
    ctypes = None
if ctypes:
    kinds = (ctypes.c_char, ctypes.c_int, ctypes.c_double, ctypes.c_longdouble, ctypes.c_void_p)
    keep = [kind() for _ in range(64) for kind in kinds]
    keep += [ctypes.CFUNCTYPE(None)() for _ in range(64)]
import pip
";

/// A compiler can produce an interpreter that crashes only once it is used.
fn check_interpreter_runs(
    plan: &InstallPlan,
    transcript_so_far: &mut String,
    log: &BuildLog,
) -> Result<(), EnchiError> {
    let Some(python) = first_existing_file(&[
        plan.install_dir.join("bin/python3"),
        plan.install_dir.join("bin/python"),
    ]) else {
        return Ok(());
    };
    let mut command = Command::new(python);
    command.headless().args(["-c", EXERCISE_INTERPRETER]);
    let Ok(output) = command.output() else {
        return Ok(());
    };
    if !crashed(&output.status) {
        return Ok(());
    }
    let report = format!(
        "Segmentation fault: the new interpreter ended with {}",
        output.status
    );
    log.note(&report);
    transcript_so_far.push_str(&report);
    Err(EnchiError::Io(format!(
        "enchi: Python {} was built, but its interpreter crashes on this system{}",
        plan.resolved_version,
        log.pointer()
    )))
}

/// Ended by a signal rather than by exiting.
fn crashed(status: &ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal().is_some()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        false
    }
}

/// Before 3.12 `setup.py` builds the extension modules and takes `CC` from the environment, so
/// `make` needs this as much as `configure` does.
fn apply_compiler_fixes(command: &mut Command, fixes: &[&'static CompilerFix]) {
    if fixes.is_empty() {
        return;
    }
    let base = command
        .get_envs()
        .find(|(key, _)| *key == "CC")
        .and_then(|(_, value)| value)
        .map(|value| value.to_string_lossy().into_owned())
        .or_else(|| std::env::var("CC").ok());
    command.env("CC", compiler_command(base.as_deref(), fixes));
}

const SSL_ADVICE: &str = "This release does not work with this system's OpenSSL. Install a newer \
Python, or point PKG_CONFIG_PATH, CPPFLAGS and LDFLAGS at an OpenSSL that this release supports, \
then install again.";

/// An OpenSSL that is too new for a release shows up when `_ssl` is compiled. Do that first,
/// which takes seconds, rather than after the whole interpreter is built.
fn compile_ssl_first(
    plan: &InstallPlan,
    build_dir: &Path,
    log: &BuildLog,
    fixes: &[&'static CompilerFix],
    on_progress: &mut Option<&mut dyn FnMut(&str)>,
) -> Result<(), StepFailure> {
    // Before 3.11, `setup.py` builds these modules and the Makefile has no rule for them.
    let makefile = fs::read_to_string(build_dir.join("Makefile")).map_err(|error| StepFailure {
        error: io_error(error),
        output: String::new(),
    })?;
    let objects: Vec<&str> = ["Modules/_ssl.o", "Modules/_hashopenssl.o"]
        .into_iter()
        .filter(|object| {
            let rule = format!("{object}:");
            makefile.lines().any(|line| line.starts_with(&rule))
        })
        .collect();
    if objects.is_empty() {
        return Ok(());
    }

    if let Some(callback) = on_progress.as_mut() {
        callback("compile: checking that the ssl module compiles against this OpenSSL");
    }
    let mut make = Command::new("make");
    make.headless().current_dir(build_dir).args(&objects);
    apply_source_build_env(&mut make);
    apply_compiler_fixes(&mut make, fixes);
    apply_make_shell(&mut make);
    log.run(
        make,
        &format!(
            "compile the `ssl` module of Python {} against this system's OpenSSL",
            plan.resolved_version
        ),
    )
    .map_err(|failure| StepFailure {
        error: EnchiError::Io(format!("{}\n{SSL_ADVICE}", failure.error)),
        output: failure.output,
    })?;
    Ok(())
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
    // The compatibility retries read what the compiler says, so it has to say it in English.
    if let Some(locale) = std::env::var_os("LC_ALL") {
        command.env("LANG", locale).env_remove("LC_ALL");
    }
    command.env("LC_MESSAGES", "C");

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
) -> Result<(), EnchiError> {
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
pub(super) fn ensure_windows_runtime_aliases(prefix: &Path) -> Result<(), EnchiError> {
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

fn ensure_path_alias(source: &Path, destination: &Path) -> Result<(), EnchiError> {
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
                    .ok_or_else(|| EnchiError::Io("enchi: invalid alias source".to_string()))?,
            )
        } else {
            source.to_path_buf()
        };

        match symlink(&link_target, destination) {
            Ok(_) => Ok(()),
            Err(error) => {
                fs::copy(source, destination).map_err(|copy_error| {
                    EnchiError::Io(format!(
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

pub(super) fn ensure_pip_available(python_executable: &Path) -> Result<bool, EnchiError> {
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
