// ./crates/enchi-core/src/install/plans.rs
//! Install-plan resolution across native providers and platform-specific backends.

use std::io::{self, Write};

use crate::catalog::{
    InstallListOptions, cmd_install_list, cpython_source_artifact, display_version_name,
    latest_version_from_names, release_directory_name,
};
use crate::command::CommandReport;
use crate::context::AppContext;
use crate::error::EnchiError;
use crate::meta::cmd_help;
use crate::runtime::BASE_VENV_DIR_NAME;
use crate::version::installed_version_dir;

use super::fetch::{
    find_pypy_release_by_provider_name, load_or_fetch_pypy_releases, pypy_provider_names,
};
use super::pending::{Leftover, inspect, interrupted, is_incomplete};
use super::platform::{
    cpython_source_provider_name, cpython_source_python_executable_path, current_platform,
    is_windows_platform, pypy_manifest_arches, pypy_provider_name, pypy_python_executable_path,
};
use super::providers::{
    cmd_provider_install_list, cpython_source_provider_versions, ensure_supported_cpython_version,
    is_free_threaded, is_pypy_request, normalize_requested_version, nuget_package_name,
    resolve_provider_version,
};
use super::report::{
    render_install_error_lines, render_json_lines, render_outcome_summary_lines, render_plan_lines,
};
use super::runtime::install_runtime;
use super::types::{
    DEFAULT_CPYTHON_SOURCE_BASE_URL, DEFAULT_NUGET_BASE_URL, InstallCommandOptions, InstallPlan,
};

pub fn cmd_install(ctx: &AppContext, options: &InstallCommandOptions) -> CommandReport {
    let platform = current_platform();
    if options.list {
        if !options.known {
            return cmd_provider_install_list(ctx, options, platform);
        }

        let list_options = InstallListOptions {
            family: options.family.clone(),
            json: options.json,
            pattern: options.versions.first().cloned(),
        };
        return cmd_install_list(ctx, &list_options);
    }

    if options.versions.is_empty() {
        use std::io::IsTerminal;
        if !cfg!(test)
            && std::io::stdin().is_terminal()
            && std::io::stdout().is_terminal()
            && !options.json
            && !options.list
        {
            return prompt_interactive_install(ctx, options);
        }
        return CommandReport::failure(
            vec![
                EnchiError::MissingInstallVersion.to_string(),
                "hint: `enchi available` lists what can be installed; `enchi install 3` gets the newest"
                    .to_string(),
            ],
            1,
        );
    }

    if is_split_help_request(&options.versions) {
        return cmd_help(ctx, Some("install"), false);
    }

    let mut plans = Vec::new();
    let mut outcomes = Vec::new();
    let mut stderr = Vec::new();
    // Said about other versions, so they do not fail this command.
    let mut stderr_notes = Vec::new();

    for requested in &options.versions {
        match resolve_install_plan_for_platform(ctx, requested, platform) {
            Ok(plan) => {
                if options.dry_run {
                    plans.push(plan);
                } else {
                    let log_path = ctx.root.join("logs").join("install-progress.jsonl");
                    let _ = std::fs::create_dir_all(ctx.root.join("logs"));
                    let _ = std::fs::write(&log_path, "");
                    let mut progress_started = false;
                    let json_mode = options.json;
                    let mut live_progress = |step: &str| {
                        append_install_progress_log(&log_path, step);
                        if json_mode {
                            let payload = serde_json::json!({
                                "event": "progress",
                                "step": step,
                            });
                            let _ = writeln!(io::stderr(), "{payload}");
                            let _ = io::stderr().flush();
                        } else {
                            if !progress_started {
                                let _ = writeln!(io::stdout(), "Progress:");
                                progress_started = true;
                            }
                            let _ = writeln!(io::stdout(), "  - {step}");
                            let _ = io::stdout().flush();
                        }
                    };
                    // Before the download, so nobody waits for it only to learn about a compiler.
                    if !json_mode
                        && cpython_source_provider_name(platform) == Some(plan.provider.as_str())
                        && (options.force
                            || !plan.install_dir.exists()
                            || needs_rebuild(&plan.install_dir))
                    {
                        crate::preflight::offer_build_packages();
                    }
                    match install_runtime(ctx, &plan, options.force, Some(&mut live_progress)) {
                        Ok(outcome) => outcomes.push(outcome),
                        Err(error) => stderr.extend(render_install_error_lines(&error, requested)),
                    }
                }
            }
            Err(error) => stderr.extend(render_install_error_lines(&error, requested)),
        }
    }

    if !options.dry_run && !options.json {
        stderr_notes.extend(offer_to_finish(ctx));
    }

    let stdout = if options.json {
        if options.dry_run {
            render_json_lines(&plans)
        } else {
            render_json_lines(&outcomes)
        }
    } else if options.dry_run {
        render_plan_lines(&plans)
    } else {
        render_outcome_summary_lines(&outcomes)
    };

    let exit_code = if stderr.is_empty() { 0 } else { 1 };
    stderr.extend(stderr_notes);
    CommandReport {
        stdout,
        stderr,
        exit_code,
    }
}

/// A half-installed runtime that finishing cannot rescue has to be built again.
fn needs_rebuild(install_dir: &std::path::Path) -> bool {
    let (Some(versions_dir), Some(name)) = (install_dir.parent(), install_dir.file_name()) else {
        return false;
    };
    is_incomplete(install_dir)
        && !matches!(
            inspect(versions_dir, &name.to_string_lossy()),
            Leftover::Finishable(_)
        )
}

/// Ask about each other install that only needs its last steps. Without a terminal to ask on,
/// say how to do it.
fn offer_to_finish(ctx: &AppContext) -> Vec<String> {
    use std::io::IsTerminal;

    let interactive =
        !cfg!(test) && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let mut notes = Vec::new();
    for (name, leftover) in interrupted(&ctx.versions_dir()) {
        let Leftover::Finishable(plan) = leftover else {
            continue;
        };
        let hint = format!("enchi: {name} is half-installed; `enchi install {name}` finishes it");
        if !interactive {
            notes.push(hint);
            continue;
        }

        let mut stdout = std::io::stdout();
        let _ = write!(
            stdout,
            "\nAn earlier install of {name} was interrupted near the end. Finish it now? [Y/n] "
        );
        let _ = stdout.flush();
        let mut input = String::new();
        let accepted = std::io::stdin().read_line(&mut input).is_ok_and(|read| {
            read > 0 && matches!(input.trim().to_ascii_lowercase().as_str(), "" | "y" | "yes")
        });
        if !accepted {
            notes.push(hint);
            continue;
        }
        let mut print = |step: &str| {
            let _ = writeln!(io::stdout(), "  - {step}");
        };
        match install_runtime(ctx, &plan, false, Some(&mut print)) {
            Ok(_) => {
                let _ = writeln!(io::stdout(), "Installed {name}");
            }
            Err(error) => notes.push(error.to_string()),
        }
    }
    notes
}

fn is_split_help_request(versions: &[String]) -> bool {
    if versions.is_empty() {
        return false;
    }

    let joined = versions.concat().to_ascii_lowercase();
    matches!(joined.as_str(), "-help" | "--help" | "/?")
}

fn append_install_progress_log(path: &std::path::Path, step: &str) {
    use std::io::Write as _;

    let payload = serde_json::json!({
        "event": "progress",
        "step": step,
        "ts_unix": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_secs())
            .unwrap_or(0),
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{payload}");
    }
}

pub fn cmd_available(
    ctx: &AppContext,
    family: Option<String>,
    pattern: Option<String>,
    known: bool,
    json: bool,
) -> CommandReport {
    cmd_install(
        ctx,
        &InstallCommandOptions {
            list: true,
            force: false,
            dry_run: false,
            json,
            known,
            family,
            versions: pattern.into_iter().collect(),
        },
    )
}

fn prompt_interactive_install(
    ctx: &AppContext,
    base_options: &InstallCommandOptions,
) -> CommandReport {
    let mut candidates = cpython_quick_install_versions(ctx);
    for prefix in ["pypy3.11", "pypy3.10", "pypy3.9"] {
        if let Some(latest) = crate::catalog::latest_known_version(ctx, prefix) {
            candidates.push(latest);
        }
    }

    if candidates.is_empty() {
        return CommandReport::failure(
            vec!["enchi: no catalog versions available for interactive prompt".to_string()],
            1,
        );
    }

    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "Available Python versions for quick install:");
    for (i, v) in candidates.iter().enumerate() {
        let _ = writeln!(stdout, "  {}) {}", i + 1, display_version_name(v));
    }
    let _ = write!(
        stdout,
        "Select a version to install [1-{} or 'q' to quit]: ",
        candidates.len()
    );
    let _ = stdout.flush();

    let mut input = String::new();
    if std::io::stdin().read_line(&mut input).is_err() {
        return CommandReport::failure(
            vec!["enchi: failed to read interactive input".to_string()],
            1,
        );
    }

    let input = input.trim();
    if input == "q" || input == "quit" || input.is_empty() {
        return CommandReport::failure(vec!["enchi: install cancelled".to_string()], 1);
    }

    match input.parse::<usize>() {
        Ok(idx) if idx > 0 && idx <= candidates.len() => {
            let selected = candidates[idx - 1].clone();
            let _ = writeln!(stdout, "\nInstalling {}...\n", selected);
            let mut opts = base_options.clone();
            opts.versions = vec![selected];
            cmd_install(ctx, &opts)
        }
        _ => CommandReport::failure(vec!["enchi: invalid selection".to_string()], 1),
    }
}

fn cpython_quick_install_versions(ctx: &AppContext) -> Vec<String> {
    use std::cmp::Ordering;
    use std::collections::BTreeMap;

    let mut best = BTreeMap::<(u32, u32), String>::new();
    for version in cpython_source_provider_versions(ctx) {
        if is_free_threaded(&version) {
            continue;
        }
        let Some((major, minor)) = crate::catalog::cpython_major_minor(&version) else {
            continue;
        };
        let offered = (major == 2 && minor == 7) || major > 3 || (major == 3 && minor >= 9);
        if !offered {
            continue;
        }
        best.entry((major, minor))
            .and_modify(|current| {
                if crate::catalog::compare_version_names(&version, current) == Ordering::Greater {
                    *current = version.clone();
                }
            })
            .or_insert(version);
    }

    best.into_iter().rev().map(|(_, version)| version).collect()
}

pub fn resolve_install_plan(ctx: &AppContext, requested: &str) -> Result<InstallPlan, EnchiError> {
    resolve_install_plan_for_platform(ctx, requested, current_platform())
}

pub(super) fn resolve_install_plan_for_platform(
    ctx: &AppContext,
    requested: &str,
    platform: &str,
) -> Result<InstallPlan, EnchiError> {
    let normalized_request = normalize_requested_version(requested);
    if is_pypy_request(&normalized_request) {
        return resolve_pypy_install_plan(ctx, requested, &normalized_request, platform);
    }

    // Enchi installs CPython and PyPy with its own code; there is no other backend.
    if !is_windows_platform(platform) {
        if !normalized_request
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_digit())
        {
            return Err(EnchiError::UnsupportedInstallTarget(requested.to_string()));
        }
        return resolve_cpython_source_install_plan(ctx, requested, &normalized_request, platform);
    }

    ensure_supported_cpython_version(&normalized_request)?;
    resolve_windows_nuget_cpython_plan(ctx, requested, &normalized_request)
}

fn resolve_windows_nuget_cpython_plan(
    ctx: &AppContext,
    requested: &str,
    normalized_request: &str,
) -> Result<InstallPlan, EnchiError> {
    let free_threaded = is_free_threaded(normalized_request);
    let effective_arch = ctx.config.install.arch.effective();
    let package_name = nuget_package_name(effective_arch, free_threaded).to_string();
    let resolved_version =
        resolve_provider_version(ctx, &package_name, normalized_request, free_threaded)?;
    let package_version = resolved_version.trim_end_matches('t').to_string();

    let base_url = ctx
        .config
        .install
        .source_base_url
        .as_deref()
        .unwrap_or(DEFAULT_NUGET_BASE_URL)
        .trim_end_matches('/')
        .to_string();
    let package_name_lower = package_name.to_ascii_lowercase();
    let package_version_lower = package_version.to_ascii_lowercase();
    let download_url = format!(
        "{base_url}/{package_name_lower}/{package_version_lower}/{package_name_lower}.{package_version_lower}.nupkg"
    );

    let install_dir = installed_version_dir(ctx, &resolved_version);
    let cache_path = ctx
        .cache_dir()
        .join("packages")
        .join(format!("{package_name}.{package_version}.nupkg"));
    let base_venv_path = ctx
        .config
        .venv
        .auto_create_base_venv
        .then(|| install_dir.join(BASE_VENV_DIR_NAME));

    Ok(InstallPlan {
        requested_version: requested.to_string(),
        resolved_version,
        family: "CPython".to_string(),
        provider: "windows-cpython-nuget".to_string(),
        architecture: effective_arch.as_str().to_string(),
        runtime_version: package_version.clone(),
        free_threaded,
        package_name,
        package_version,
        download_url,
        cache_path,
        python_executable: install_dir.join("python.exe"),
        install_dir,
        bootstrap_pip: ctx.config.install.bootstrap_pip,
        create_base_venv: ctx.config.venv.auto_create_base_venv,
        base_venv_path,
    })
}

fn resolve_cpython_source_install_plan(
    ctx: &AppContext,
    requested: &str,
    normalized_request: &str,
    platform: &str,
) -> Result<InstallPlan, EnchiError> {
    let provider = cpython_source_provider_name(platform)
        .ok_or_else(|| EnchiError::UnsupportedInstallTarget(requested.to_string()))?;
    ensure_supported_cpython_version(normalized_request)?;

    let provider_versions = cpython_source_provider_versions(ctx);
    let resolved_version = if provider_versions
        .iter()
        .any(|candidate| candidate == normalized_request)
    {
        normalized_request.to_string()
    } else {
        latest_version_from_names(normalized_request, &provider_versions)
            .ok_or_else(|| EnchiError::UnknownVersion(requested.to_string()))?
    };

    let effective_arch = ctx.config.install.arch.effective();
    let package_version = resolved_version.trim_end_matches('t').to_string();
    let (release_directory, package_name) = cpython_source_artifact(ctx, &resolved_version)
        .unwrap_or_else(|| {
            (
                release_directory_name(&package_version),
                format!("Python-{package_version}.tgz"),
            )
        });
    let download_url = format!(
        "{}/{}/{}",
        DEFAULT_CPYTHON_SOURCE_BASE_URL.trim_end_matches('/'),
        release_directory,
        package_name
    );
    let install_dir = installed_version_dir(ctx, &resolved_version);
    let base_venv_path = ctx
        .config
        .venv
        .auto_create_base_venv
        .then(|| install_dir.join(BASE_VENV_DIR_NAME));

    Ok(InstallPlan {
        requested_version: requested.to_string(),
        resolved_version,
        family: "CPython".to_string(),
        provider: provider.to_string(),
        architecture: effective_arch.as_str().to_string(),
        runtime_version: package_version.clone(),
        free_threaded: is_free_threaded(normalized_request),
        package_name: package_name.clone(),
        package_version: package_version.clone(),
        download_url,
        cache_path: ctx.cache_dir().join("packages").join(package_name),
        python_executable: cpython_source_python_executable_path(&install_dir),
        install_dir,
        bootstrap_pip: ctx.config.install.bootstrap_pip,
        create_base_venv: ctx.config.venv.auto_create_base_venv,
        base_venv_path,
    })
}

fn resolve_pypy_install_plan(
    ctx: &AppContext,
    requested: &str,
    normalized_request: &str,
    platform: &str,
) -> Result<InstallPlan, EnchiError> {
    let effective_arch = ctx.config.install.arch.effective();
    if pypy_manifest_arches(effective_arch, platform).is_empty() {
        return Err(EnchiError::UnsupportedInstallTarget(requested.to_string()));
    }
    let provider = pypy_provider_name(platform)
        .ok_or_else(|| EnchiError::UnsupportedInstallTarget(requested.to_string()))?;

    let releases = load_or_fetch_pypy_releases(ctx)?;
    let provider_names = pypy_provider_names(&releases, effective_arch, platform);
    let resolved_version = if provider_names
        .iter()
        .any(|candidate| candidate == normalized_request)
    {
        normalized_request.to_string()
    } else {
        latest_version_from_names(normalized_request, &provider_names)
            .ok_or_else(|| EnchiError::UnknownVersion(requested.to_string()))?
    };

    let (release, archive) =
        find_pypy_release_by_provider_name(&releases, &resolved_version, effective_arch, platform)
            .ok_or_else(|| EnchiError::UnsupportedInstallTarget(requested.to_string()))?;

    let install_dir = installed_version_dir(ctx, &resolved_version);
    let cache_path = ctx.cache_dir().join("packages").join(&archive.filename);
    let base_venv_path = ctx
        .config
        .venv
        .auto_create_base_venv
        .then(|| install_dir.join(BASE_VENV_DIR_NAME));

    Ok(InstallPlan {
        requested_version: requested.to_string(),
        resolved_version,
        family: "PyPy".to_string(),
        provider: provider.to_string(),
        architecture: effective_arch.as_str().to_string(),
        runtime_version: release.python_version.clone(),
        free_threaded: false,
        package_name: archive.filename.clone(),
        package_version: release.pypy_version.clone(),
        download_url: archive.download_url.clone(),
        cache_path,
        python_executable: pypy_python_executable_path(&install_dir, platform),
        install_dir,
        bootstrap_pip: ctx.config.install.bootstrap_pip,
        create_base_venv: ctx.config.venv.auto_create_base_venv,
        base_venv_path,
    })
}
