// ./crates/enchi-core/src/install/runtime_support.rs
//! Shared subprocess, alias, and pip-bootstrap helpers for runtime installation flows.

use crate::process::EnchiCommandExt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use crate::error::EnchiError;
use crate::pip::prepare_self_upgrade;
use crate::preflight::{
    add_posix_shm, android_source_build_env, compiler_api_level, is_termux_environment,
    macos_source_build_env, resolve_termux_prefix,
};
use crate::removal;

use super::archive::run_python;
use super::build_log::{BuildLog, StepFailure, failed_modules, ssl_module_problem, transcript};
use super::compiler_compat::{CompilerFix, compiler_command, fixes_for, flags, remaining_fixes};
use super::openssl::{self, Library, Line};
use super::report::io_error;
use super::source_patches::{patch_math_sinpi, patch_ssl_for_openssl4};
use super::types::InstallPlan;

pub(super) fn build_cpython_source_install(
    plan: &InstallPlan,
    source_dir: &Path,
    build_dir: &Path,
    log_dir: &Path,
    libraries: &Libraries,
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
    // Read before the source is patched: what Enchi adds would look like OpenSSL 1.1 support.
    let line = openssl::line_for(source_dir);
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
    build_adapting_to_compiler(
        plan,
        &configure_script,
        line,
        build_dir,
        &log,
        libraries,
        &mut on_progress,
    )
}

/// Where Enchi keeps the libraries it builds for itself, and their downloads.
pub(super) struct Libraries {
    pub root: PathBuf,
    pub cache_dir: PathBuf,
}

/// One run of `configure`, `make` and `make install`.
struct Attempt {
    result: Result<(), EnchiError>,
    /// What the compiling steps printed, to look for settings that would have helped.
    transcript: String,
    /// `ssl` did not build, and not because of a compiler setting still to be tried.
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

/// Builds, and does it again from a clean build folder for as long as something that went wrong
/// has an answer not tried yet: a setting for the compiler, or another OpenSSL.
fn build_adapting_to_compiler(
    plan: &InstallPlan,
    configure_script: &Path,
    line: Line,
    build_dir: &Path,
    log: &BuildLog,
    libraries: &Libraries,
    on_progress: &mut Option<&mut dyn FnMut(&str)>,
) -> Result<(), EnchiError> {
    let mut fixes: Vec<&'static CompilerFix> = Vec::new();
    // Set once this system's OpenSSL has turned out not to suit the release.
    let mut library: Option<Library> = None;
    loop {
        let attempt = build_once(
            plan,
            configure_script,
            build_dir,
            log,
            &fixes,
            library.as_ref(),
            on_progress,
        );
        // A module that does not compile does not fail `make`, so look at successes too.
        let mut more = fixes_for(&attempt.transcript, &fixes);
        if more.is_empty() && attempt.result.is_err() && !attempt.without_ssl && !fixes.is_empty() {
            more = remaining_fixes(&fixes);
        }
        let needs_library = attempt.without_ssl && library.is_none() && openssl::can_provide();
        if more.is_empty() && !needs_library {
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
                let mut message = error.to_string();
                if let Some(library) = &library {
                    message.push_str(&format!(
                        "\nbuilt against Enchi's own OpenSSL {}",
                        library.version
                    ));
                }
                if !fixes.is_empty() {
                    message.push_str(&format!(
                        "\nalso tried for this system's compiler: {}",
                        flags(&fixes)
                    ));
                }
                if library.is_none() && fixes.is_empty() {
                    error
                } else {
                    EnchiError::Io(message)
                }
            });
        }

        if needs_library {
            let own = provide_openssl(plan, line, log, libraries, on_progress);
            library = match own {
                Ok(library) => Some(library),
                Err(error) => {
                    return Err(EnchiError::Io(format!(
                        "{}\nEnchi could not build an OpenSSL of its own either: {error}",
                        attempt
                            .result
                            .err()
                            .map(|e| e.to_string())
                            .unwrap_or_default()
                    )));
                }
            };
        }
        if !more.is_empty() {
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
        }
        // `configure` has to run again: its own test programs are compiled with these too.
        removal::remove_tree(build_dir.parent().unwrap_or(build_dir), build_dir)
            .map_err(io_error)?;
        fs::create_dir_all(build_dir).map_err(io_error)?;
        // Keep the folder, and the mark that says this install made it.
        if plan.install_dir.exists() {
            removal::remove_tree(
                plan.install_dir.parent().unwrap_or(&plan.install_dir),
                &plan.install_dir,
            )
            .map_err(io_error)?;
            removal::mark_incomplete(&plan.install_dir).map_err(io_error)?;
        }
    }
}

/// Builds, or finds, the OpenSSL this release can use, and says what that means.
fn provide_openssl(
    plan: &InstallPlan,
    line: Line,
    log: &BuildLog,
    libraries: &Libraries,
    on_progress: &mut Option<&mut dyn FnMut(&str)>,
) -> Result<Library, EnchiError> {
    let library = openssl::provide(
        line,
        &libraries.root,
        &libraries.cache_dir,
        log,
        on_progress,
    )?;
    let note = format!(
        "Python {} cannot use this system's OpenSSL; building with Enchi's own OpenSSL {}",
        plan.resolved_version, library.version
    );
    log.note(&note);
    if let Some(callback) = on_progress.as_mut() {
        callback(&format!("openssl: {note}"));
        if line == Line::Legacy {
            callback(&format!(
                "warning: Python {} needs OpenSSL 1.0.2, which has had no public security fixes \
                 since 2019; do not trust its HTTPS on a network you do not trust",
                plan.resolved_version
            ));
        }
    }
    Ok(library)
}

/// Points the build at Enchi's OpenSSL, ahead of anything the environment names, and records
/// where the built modules find it when they run.
fn apply_library(command: &mut Command, library: Option<&Library>) {
    let Some(library) = library else {
        return;
    };
    let include = library.prefix.join("include");
    let lib = library.prefix.join("lib");
    // A macOS library names its own full path. Old releases target macOS 10.4 there, where the
    // linker refuses `-rpath` and `configure` then fails.
    let link = if cfg!(target_os = "macos") {
        format!("-L{}", lib.display())
    } else {
        format!("-L{} -Wl,-rpath,{}", lib.display(), lib.display())
    };
    for (name, value, separator) in [
        ("CPPFLAGS", format!("-I{}", include.display()), ' '),
        ("LDFLAGS", link, ' '),
        (
            "PKG_CONFIG_PATH",
            lib.join("pkgconfig").display().to_string(),
            ':',
        ),
    ] {
        let current = environment_value(command, name);
        let joined = match current.filter(|current| !current.is_empty()) {
            Some(current) => format!("{value}{separator}{current}"),
            None => value,
        };
        command.env(name, joined);
    }
}

/// What `command` would pass on as `name`.
fn environment_value(command: &Command, name: &str) -> Option<String> {
    match command.get_envs().find(|(key, _)| *key == name) {
        Some((_, value)) => value.map(|value| value.to_string_lossy().into_owned()),
        None => std::env::var(name).ok(),
    }
}

fn build_once(
    plan: &InstallPlan,
    configure_script: &Path,
    build_dir: &Path,
    log: &BuildLog,
    fixes: &[&'static CompilerFix],
    library: Option<&Library>,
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
    apply_library(&mut configure, library);
    // Releases from 3.7 on take the folder directly; older ones search the flags above.
    if let Some(library) = library
        && fs::read_to_string(configure_script).is_ok_and(|text| text.contains("--with-openssl"))
    {
        configure.arg(format!("--with-openssl={}", library.prefix.display()));
    }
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

    if let Err(failure) = compile_ssl_first(plan, build_dir, log, fixes, library, on_progress) {
        // A compiler setting still to be tried may be all it needs.
        let without_ssl = fixes_for(&failure.output, fixes).is_empty();
        return Attempt {
            without_ssl,
            ..failure.into()
        };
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
    apply_library(&mut make, library);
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
            result: Err(missing_ssl(plan, log, &reason)),
            transcript: transcript(&built),
            without_ssl: true,
            failed_modules: Vec::new(),
        };
    }

    let mut install = Command::new("make");
    install.headless().current_dir(build_dir).arg("install");
    apply_source_build_env(&mut install);
    apply_compiler_fixes(&mut install, fixes);
    apply_library(&mut install, library);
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
    let mut without_ssl = false;
    // `make install` runs the new interpreter and ignores some of its failures.
    let result = match installed {
        Ok(output) => {
            all.push_str(&transcript(&output));
            check_interpreter_runs(plan, &mut all, log).and_then(|()| {
                // What `make` prints does not always name a module that failed to import.
                without_ssl = !ssl_imports(plan);
                if without_ssl {
                    Err(missing_ssl(
                        plan,
                        log,
                        "its `ssl` module cannot be imported",
                    ))
                } else {
                    Ok(())
                }
            })
        }
        Err(failure) => {
            all.push_str(&failure.output);
            Err(failure.error)
        }
    };
    Attempt {
        result,
        transcript: all,
        without_ssl,
        failed_modules: failed_modules(&built.stdout, &built.stderr),
    }
}

fn missing_ssl(plan: &InstallPlan, log: &BuildLog, reason: &str) -> EnchiError {
    EnchiError::Io(format!(
        "enchi: Python {} built without a working `ssl` module, so it was not installed\n  \
         {reason}{}\n{SSL_ADVICE}",
        plan.resolved_version,
        log.pointer()
    ))
}

/// Whether the installed interpreter has `ssl`, without which pip cannot download anything.
fn ssl_imports(plan: &InstallPlan) -> bool {
    let Some(python) = first_existing_file(&[
        plan.install_dir.join("bin/python3"),
        plan.install_dir.join("bin/python"),
    ]) else {
        return true;
    };
    let mut command = Command::new(python);
    command.headless().args(["-c", "import ssl"]);
    command
        .output()
        .map_or(true, |output| output.status.success())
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
    // The second is what the install does next. CPython 3.5.2 gets through `import pip` and then
    // crashes there.
    let crash = [
        &["-c", EXERCISE_INTERPRETER][..],
        &["-m", "pip", "--version"],
    ]
    .into_iter()
    .find_map(|args| {
        let mut command = Command::new(&python);
        command.headless().args(args);
        let status = command.output().ok()?.status;
        crashed(&status).then_some(status)
    });
    let Some(status) = crash else {
        return Ok(());
    };
    let report = format!("Segmentation fault: the new interpreter ended with {status}");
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

const SSL_ADVICE: &str = "This release could not build `ssl` against the OpenSSL it was given. \
Install a newer Python, or point PKG_CONFIG_PATH, CPPFLAGS and LDFLAGS at an OpenSSL that this \
release supports, then install again.";

/// An OpenSSL that is too new for a release shows up when `_ssl` is compiled. Do that first,
/// which takes seconds, rather than after the whole interpreter is built.
fn compile_ssl_first(
    plan: &InstallPlan,
    build_dir: &Path,
    log: &BuildLog,
    fixes: &[&'static CompilerFix],
    library: Option<&Library>,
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
    apply_library(&mut make, library);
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
    prepare_self_upgrade(python_executable)
        && run_python(python_executable, &["-m", "pip", "install", "-U", "pip"]).is_ok()
}
