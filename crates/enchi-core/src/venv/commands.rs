// ./crates/enchi-core/src/venv/commands.rs
//! Public managed-venv commands for list/info/create/delete/rename/use operations.

use crate::process::EnchiCommandExt;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use crate::command::CommandReport;
use crate::context::AppContext;
use crate::error::EnchiError;
use crate::fs_util::{prune_empty_parents, remove_dir_all_with_retry, rename_with_retry};
use crate::pip::prepare_self_upgrade;
use crate::removal::{self, SetAside};
use crate::shim::rehash_after_change;
use crate::venv_paths::{managed_venv_dir, managed_venv_spec, managed_venvs_root};
use crate::version::{cmd_global, cmd_local, installed_version_dir};

use super::helpers::{
    confirm_action, format_collision_error, io_error, is_safe_env_name, json_success,
};
use super::inventory::{
    build_managed_venv_info, find_env_name_matches, list_managed_venvs,
    resolve_installed_runtime_version, resolve_managed_venv,
};
use super::types::VenvUseScope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackageRestoreMode {
    Exact,
    Compatible,
}

pub fn cmd_venv_list(ctx: &AppContext, bare: bool, json: bool) -> CommandReport {
    match list_managed_venvs(ctx) {
        Ok(venvs) => {
            if json {
                return json_success(&venvs);
            }

            if bare {
                return CommandReport::success(venvs.into_iter().map(|info| info.spec).collect());
            }

            if venvs.is_empty() {
                return CommandReport::success(vec![
                    "No managed virtual environments found.".to_string(),
                    "Create one with `enchi venv create <runtime> <name>`.".to_string(),
                ]);
            }

            let mut stdout = vec!["Managed virtual environments:".to_string()];
            stdout.extend(venvs.into_iter().map(|info| {
                format!(
                    "  - {} (base {}, python {})",
                    info.spec,
                    info.base_version,
                    info.python_path
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "missing".to_string())
                )
            }));
            CommandReport::success(stdout)
        }
        Err(error) => CommandReport::failure(vec![error.to_string()], 1),
    }
}

pub fn cmd_venv_info(ctx: &AppContext, spec: &str, json: bool) -> CommandReport {
    match resolve_managed_venv(ctx, spec) {
        Ok(info) => {
            if json {
                return json_success(&info);
            }

            let mut stdout = vec![
                format!("Name: {}", info.name),
                format!("Spec: {}", info.spec),
                format!("Base runtime: {}", info.base_version),
                format!("Location: {}", info.path.display()),
            ];
            stdout.push(format!(
                "Python: {}",
                info.python_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "missing".to_string())
            ));
            stdout.push(format!(
                "Pip: {}",
                info.pip_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "missing".to_string())
            ));
            CommandReport::success(stdout)
        }
        Err(error) => CommandReport::failure(vec![error.to_string()], 1),
    }
}

pub fn cmd_venv_create(
    ctx: &AppContext,
    requested_version: &str,
    name: &str,
    force: bool,
    set_local: bool,
) -> CommandReport {
    match create_managed_venv(ctx, requested_version, name, force, set_local, true) {
        Ok((info, local_written, progress_steps)) => {
            let mut stdout = vec!["Progress:".to_string()];
            stdout.extend(progress_steps.into_iter().map(|step| format!("  - {step}")));
            stdout.push(format!("Managed venv created: {}", info.spec));
            stdout.push(format!("Location: {}", info.path.display()));
            stdout.push(format!(
                "Python: {}",
                info.python_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "missing".to_string())
            ));
            stdout.push(format!(
                "Pip: {}",
                info.pip_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "missing".to_string())
            ));
            stdout.push(format!("Local version updated: {local_written}"));
            stdout.extend(rehash_after_change(ctx));
            CommandReport::success(stdout)
        }
        Err(error) => CommandReport::failure(vec![error.to_string()], 1),
    }
}

/// What `enchi venv create <runtime> <name>` would do, without creating anything (`--dry-run`).
pub fn plan_venv_create(
    ctx: &AppContext,
    requested_version: &str,
    name: &str,
    force: bool,
) -> CommandReport {
    if !is_safe_env_name(name) {
        return CommandReport::failure(
            vec![format!(
                "enchi: invalid managed venv name `{name}`; use letters, numbers, ., _, or -"
            )],
            1,
        );
    }
    let resolved = match resolve_installed_runtime_version(ctx, requested_version) {
        Ok(version) => version,
        Err(error) => return CommandReport::failure(vec![error.to_string()], 1),
    };
    let collisions = find_env_name_matches(ctx, name).unwrap_or_default();
    let exact_spec = managed_venv_spec(&resolved, name);
    if !collisions.is_empty() && !(force && collisions.iter().all(|item| item.spec == exact_spec)) {
        return CommandReport::failure(vec![format_collision_error(name, &collisions)], 1);
    }
    let path = managed_venv_dir(ctx, &resolved, name);
    if path.exists() && !force {
        return CommandReport::failure(
            vec![format!(
                "enchi: managed venv `{exact_spec}` already exists; use --force to recreate it"
            )],
            1,
        );
    }
    if path.exists()
        && let Some(why) = removal::venv_blocker(&path)
    {
        return CommandReport::failure(
            vec![format!(
                "enchi: the existing environment will not be replaced: {why}"
            )],
            1,
        );
    }
    let mut stdout = vec![format!(
        "Would create managed venv {exact_spec} from runtime {resolved} at {}",
        path.display()
    )];
    if path.exists() {
        stdout.push("Would first remove the existing environment (--force).".to_string());
    }
    stdout.push("Dry run: nothing was changed.".to_string());
    CommandReport::success(stdout)
}

/// What `enchi venv delete <spec>` would remove, without removing it (`--dry-run`).
pub fn plan_venv_delete(ctx: &AppContext, spec: &str) -> CommandReport {
    match resolve_managed_venv(ctx, spec) {
        Ok(info) if removal::venv_blocker(&info.path).is_some() => CommandReport::failure(
            vec![format!(
                "enchi: refusing to delete: {}",
                removal::venv_blocker(&info.path).unwrap_or_default()
            )],
            1,
        ),
        Ok(info) => CommandReport::success(vec![
            format!(
                "Would remove managed venv {} ({})",
                info.spec,
                info.path.display()
            ),
            "Dry run: nothing was changed.".to_string(),
        ]),
        Err(error) => CommandReport::failure(vec![error.to_string()], 1),
    }
}

/// What `enchi venv rename <spec> <new-name>` would do, without renaming (`--dry-run`).
pub fn plan_venv_rename(ctx: &AppContext, spec: &str, new_name: &str) -> CommandReport {
    let info = match resolve_managed_venv(ctx, spec) {
        Ok(info) => info,
        Err(error) => return CommandReport::failure(vec![error.to_string()], 1),
    };
    if !is_safe_env_name(new_name) {
        return CommandReport::failure(
            vec![format!(
                "enchi: invalid managed venv name `{new_name}`; use letters, numbers, ., _, or -"
            )],
            1,
        );
    }
    let collisions = find_env_name_matches(ctx, new_name).unwrap_or_default();
    if collisions.iter().any(|item| item.spec != info.spec) {
        return CommandReport::failure(vec![format_collision_error(new_name, &collisions)], 1);
    }
    let target = managed_venv_dir(ctx, &info.base_version, new_name);
    if target.exists() {
        return CommandReport::failure(
            vec![format!(
                "enchi: managed venv target already exists at {}",
                target.display()
            )],
            1,
        );
    }
    CommandReport::success(vec![
        format!(
            "Would rename managed venv {} -> {}/envs/{new_name}",
            info.spec, info.base_version
        ),
        "Dry run: nothing was changed.".to_string(),
    ])
}

/// What `enchi venv upgrade <spec> <runtime>` would do, without recreating anything (`--dry-run`).
pub fn plan_venv_upgrade(
    ctx: &AppContext,
    spec: &str,
    new_runtime: &str,
    replace_existing: bool,
) -> CommandReport {
    let info = match resolve_managed_venv(ctx, spec) {
        Ok(info) => info,
        Err(error) => return CommandReport::failure(vec![error.to_string()], 1),
    };
    let resolved = match resolve_installed_runtime_version(ctx, new_runtime) {
        Ok(version) => version,
        Err(error) => {
            return CommandReport::failure(
                vec![
                    format!("enchi: target new runtime `{new_runtime}` is not installed."),
                    format!("Error: {error}"),
                    format!("Hint: install it first with `enchi install {new_runtime}`"),
                ],
                1,
            );
        }
    };
    if info.base_version == resolved {
        return CommandReport::failure(
            vec![format!(
                "enchi: managed venv {} is already using runtime {resolved}",
                info.spec
            )],
            1,
        );
    }
    let destination = managed_venv_dir(ctx, &resolved, &info.name);
    if let Some(why) = replacement_blocker(&info.path, &destination, replace_existing) {
        return CommandReport::failure(
            vec![format!(
                "enchi: cannot migrate to `{}`: {why}",
                managed_venv_spec(&resolved, &info.name)
            )],
            1,
        );
    }
    let mut stdout = vec![format!(
        "Would migrate managed venv {} from runtime {} to {resolved}, recreating it at {} and reinstalling its packages",
        info.spec,
        info.base_version,
        destination.display()
    )];
    if destination.exists() {
        stdout.push("Would replace the existing target venv (kept as a rollback until the migration succeeds).".to_string());
    }
    stdout.push("Dry run: nothing was changed.".to_string());
    CommandReport::success(stdout)
}

pub fn cmd_venv_delete(ctx: &AppContext, spec: &str, force: bool) -> CommandReport {
    let info = match resolve_managed_venv(ctx, spec) {
        Ok(info) => info,
        Err(error) => return CommandReport::failure(vec![error.to_string()], 1),
    };

    if !force && !confirm_action(&format!("enchi: remove managed venv {}? [y/N] ", info.spec)) {
        return CommandReport::failure(
            vec!["enchi: managed venv removal cancelled".to_string()],
            1,
        );
    }

    match removal::remove_venv(&managed_venvs_root(ctx), &info.path) {
        Ok(()) => {
            prune_empty_parents(&info.path, &managed_venvs_root(ctx));
            let mut stdout = vec![
                format!("Removed managed venv {}", info.spec),
                "Hint: update any `.python-version` files that pointed at this venv.".to_string(),
            ];
            stdout.extend(rehash_after_change(ctx));
            CommandReport::success(stdout)
        }
        Err(error) => CommandReport::failure(
            vec![format!(
                "enchi: failed to remove managed venv {}: {error}",
                info.path.display()
            )],
            1,
        ),
    }
}

pub fn cmd_venv_rename(ctx: &AppContext, spec: &str, new_name: &str) -> CommandReport {
    let info = match resolve_managed_venv(ctx, spec) {
        Ok(info) => info,
        Err(error) => return CommandReport::failure(vec![error.to_string()], 1),
    };

    if !is_safe_env_name(new_name) {
        return CommandReport::failure(
            vec![format!(
                "enchi: invalid managed venv name `{new_name}`; use letters, numbers, ., _, or -"
            )],
            1,
        );
    }

    let collisions = find_env_name_matches(ctx, new_name).unwrap_or_default();
    if collisions.iter().any(|item| item.spec != info.spec) {
        return CommandReport::failure(vec![format_collision_error(new_name, &collisions)], 1);
    }

    let target = managed_venv_dir(ctx, &info.base_version, new_name);
    if target.exists() {
        return CommandReport::failure(
            vec![format!(
                "enchi: managed venv target already exists at {}",
                target.display()
            )],
            1,
        );
    }

    match fs::rename(&info.path, &target) {
        Ok(_) => CommandReport::success(vec![
            format!(
                "Renamed managed venv {} -> {}/envs/{}",
                info.spec, info.base_version, new_name
            ),
            "Hint: update any `.python-version` files that referenced the old venv spec."
                .to_string(),
            "Warning: activate scripts, script shebangs, and (on Windows) console-script launchers inside the venv still reference the old path; prefer `enchi venv upgrade` or recreate the venv if entry points such as `pip` stop working."
                .to_string(),
        ]),
        Err(error) => CommandReport::failure(
            vec![format!(
                "enchi: failed to rename managed venv {}: {error}",
                info.spec
            )],
            1,
        ),
    }
}

pub fn cmd_venv_use(ctx: &AppContext, spec: &str, scope: VenvUseScope) -> CommandReport {
    let info = match resolve_managed_venv(ctx, spec) {
        Ok(info) => info,
        Err(error) => return CommandReport::failure(vec![error.to_string()], 1),
    };

    let report = match scope {
        VenvUseScope::Local => cmd_local(ctx, std::slice::from_ref(&info.spec), false, true),
        VenvUseScope::Global => cmd_global(ctx, std::slice::from_ref(&info.spec), false),
    };

    if report.exit_code != 0 {
        return report;
    }

    let scope_label = match scope {
        VenvUseScope::Local => "local",
        VenvUseScope::Global => "global",
    };
    CommandReport::success(vec![
        format!("Selected managed venv {} for {scope_label} use.", info.spec),
        format!(
            "Hint: `python` and `pip` will now resolve from {} once shims are active.",
            info.spec
        ),
    ])
}

fn create_managed_venv(
    ctx: &AppContext,
    requested_version: &str,
    name: &str,
    force: bool,
    set_local: bool,
    check_name_collisions: bool,
) -> Result<(super::types::ManagedVenvInfo, bool, Vec<String>), EnchiError> {
    if !is_safe_env_name(name) {
        return Err(EnchiError::Io(format!(
            "enchi: invalid managed venv name `{name}`; use letters, numbers, ., _, or -"
        )));
    }

    let resolved_version = resolve_installed_runtime_version(ctx, requested_version)?;
    if check_name_collisions {
        let collisions = find_env_name_matches(ctx, name)?;
        if !collisions.is_empty() {
            let exact_spec = managed_venv_spec(&resolved_version, name);
            if !(force && collisions.iter().all(|item| item.spec == exact_spec)) {
                return Err(EnchiError::Io(format_collision_error(name, &collisions)));
            }
        }
    }

    let base_prefix = installed_version_dir(ctx, &resolved_version);
    let interpreter_path =
        super::helpers::interpreter_for_prefix(&base_prefix).ok_or_else(|| {
            EnchiError::Io(format!(
                "enchi: failed to locate a Python interpreter under {}",
                base_prefix.display()
            ))
        })?;

    let registry_root = managed_venvs_root(ctx);
    fs::create_dir_all(&registry_root).map_err(io_error)?;
    let venv_path = managed_venv_dir(ctx, &resolved_version, name);

    let mut progress_steps = vec![
        format!(
            "plan: resolved base runtime {} -> {}",
            requested_version, resolved_version
        ),
        format!("venv: target managed env path {}", venv_path.display()),
    ];

    if let Some(parent) = venv_path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }

    // An empty folder holds nothing to lose.
    let mut replaced = SetAside::nothing(&venv_path);
    if venv_path.exists() && !removal::remove_if_empty(&venv_path) {
        if !force {
            let spec = managed_venv_spec(&resolved_version, name);
            return Err(EnchiError::Io(format!(
                "enchi: managed venv `{}` already exists; use --force to recreate it",
                spec
            )));
        }
        if let Some(why) = removal::venv_blocker(&venv_path) {
            return Err(EnchiError::Io(format!(
                "enchi: the existing environment will not be replaced: {why}"
            )));
        }
        // Set aside, not deleted: if creating the new one fails, this one comes back.
        // Beside the old one, so that the rename stays on one disk.
        let parked = venv_path.with_file_name(format!(".replaced-{name}-{}", std::process::id()));
        replaced = SetAside::park(&venv_path, parked).map_err(io_error)?;
        progress_steps.push(format!(
            "cleanup: replacing the existing managed env at {}",
            venv_path.display()
        ));
    }

    // Output is captured, never inherited: this also runs inside hosts whose stdout is a protocol
    // channel (the MCP server) or a JSON document (`enchi migrate --json`).
    let status = Command::new(&interpreter_path)
        .headless()
        .arg("-m")
        .arg("venv")
        .arg(&venv_path)
        .output()
        .map(|output| output.status)
        .map_err(|error| {
            EnchiError::Io(format!(
                "enchi: failed to run '{}' -m venv {}: {error}",
                interpreter_path.display(),
                venv_path.display()
            ))
        })?;
    if !status.success() {
        return Err(EnchiError::Io(format!(
            "enchi: '{}' -m venv {} exited with status {:?}",
            interpreter_path.display(),
            venv_path.display(),
            status.code()
        )));
    }
    replaced.discard();
    progress_steps.push(format!("venv: created managed env {}", venv_path.display()));

    let info = build_managed_venv_info(resolved_version.clone(), name.to_string(), venv_path);

    if let Some(python_path) = info.python_path.as_ref() {
        progress_steps.push("pip: upgrading pip to the latest release".to_string());
        let upgraded = prepare_self_upgrade(python_path)
            && Command::new(python_path)
                .headless()
                .args(["-m", "pip", "install", "-U", "pip"])
                .output()
                .is_ok_and(|output| output.status.success());
        progress_steps.push(if upgraded {
            "pip: pip upgraded successfully".to_string()
        } else {
            "pip: pip upgrade skipped or failed; continuing with bundled pip".to_string()
        });
    }

    let local_written = if set_local {
        let report = cmd_local(ctx, std::slice::from_ref(&info.spec), false, true);
        if report.exit_code != 0 {
            return Err(EnchiError::Io(report.stderr.join("\n")));
        }
        progress_steps.push(format!(
            "selection: wrote local .python-version for {}",
            info.spec
        ));
        true
    } else {
        false
    };

    Ok((info, local_written, progress_steps))
}

/// Whether a venv upgrade may ask for confirmation on stdin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpgradeConfirmation {
    Prompt,
    AssumeYes,
}

/// Upgrade (migrate) a managed venv onto another installed runtime.
///
/// `force` only skips the confirmation prompt. `replace_existing` permits replacing a venv that
/// is already at the target, with every package in it.
pub fn cmd_venv_upgrade(
    ctx: &AppContext,
    spec: &str,
    new_runtime: &str,
    force: bool,
    replace_existing: bool,
    set_local: bool,
) -> CommandReport {
    let confirmation = if force {
        UpgradeConfirmation::AssumeYes
    } else {
        UpgradeConfirmation::Prompt
    };
    refresh_after(
        ctx,
        venv_upgrade_impl(
            ctx,
            spec,
            new_runtime,
            replace_existing,
            set_local,
            confirmation,
        ),
    )
}

/// Same as [`cmd_venv_upgrade`] but never reads from stdin. Use this from hosts whose stdin/stdout
/// are a protocol channel (the stdio MCP server) or that have no terminal (GUI). `replace_existing`
/// only controls whether an already-present target venv may be replaced via a rollback path.
pub fn cmd_venv_upgrade_noninteractive(
    ctx: &AppContext,
    spec: &str,
    new_runtime: &str,
    replace_existing: bool,
    set_local: bool,
) -> CommandReport {
    refresh_after(
        ctx,
        venv_upgrade_impl(
            ctx,
            spec,
            new_runtime,
            replace_existing,
            set_local,
            UpgradeConfirmation::AssumeYes,
        ),
    )
}

fn refresh_after(ctx: &AppContext, mut report: CommandReport) -> CommandReport {
    report.stdout.extend(rehash_after_change(ctx));
    report
}

/// Why the environment already at `destination` cannot make way for the one moving there.
fn replacement_blocker(source: &Path, destination: &Path, replace: bool) -> Option<String> {
    if !destination.exists() {
        return None;
    }
    if let (Ok(a), Ok(b)) = (fs::canonicalize(source), fs::canonicalize(destination))
        && a == b
    {
        return Some("the source and the target are the same folder".to_string());
    }
    if !replace {
        return Some(format!(
            "there is already an environment at {}; delete it first, or add `--replace` to replace it and its packages",
            destination.display()
        ));
    }
    removal::venv_blocker(destination)
}

fn venv_upgrade_impl(
    ctx: &AppContext,
    spec: &str,
    new_runtime: &str,
    replace_existing: bool,
    set_local: bool,
    confirmation: UpgradeConfirmation,
) -> CommandReport {
    let info = match resolve_managed_venv(ctx, spec) {
        Ok(i) => i,
        Err(e) => return CommandReport::failure(vec![e.to_string()], 1),
    };

    let resolved_new_version = match resolve_installed_runtime_version(ctx, new_runtime) {
        Ok(ver) => ver,
        Err(e) => {
            return CommandReport::failure(
                vec![
                    format!("enchi: target new runtime `{new_runtime}` is not installed."),
                    format!("Error: {e}"),
                    format!("Hint: install it first with `enchi install {new_runtime}`"),
                ],
                1,
            );
        }
    };

    if info.base_version == resolved_new_version {
        return CommandReport::failure(
            vec![format!(
                "enchi: managed venv {} is already using runtime {}",
                info.spec, resolved_new_version
            )],
            1,
        );
    }

    let destination = managed_venv_dir(ctx, &resolved_new_version, &info.name);
    let destination_exists = destination.exists();
    if let Some(why) = replacement_blocker(&info.path, &destination, replace_existing) {
        return CommandReport::failure(
            vec![format!(
                "enchi: cannot migrate to `{}`: {why}",
                managed_venv_spec(&resolved_new_version, &info.name)
            )],
            1,
        );
    }

    let snapshot = match snapshot_packages(info.python_path.as_deref()) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            return CommandReport::failure(
                vec![
                    "enchi: cannot inventory packages in the source venv; refusing to migrate."
                        .to_string(),
                    error,
                ],
                1,
            );
        }
    };

    let exact_package_requirements = snapshot.exact_requirements;
    let compatible_package_requirements = snapshot.compatible_requirements;
    let package_count = snapshot.package_count;

    if confirmation == UpgradeConfirmation::Prompt {
        let msg = format!(
            "enchi: migrate managed venv {} to runtime {}? (this will recreate the environment and reinstall {} packages) [y/N] ",
            info.spec, resolved_new_version, package_count
        );
        if !confirm_action(&msg) {
            return CommandReport::failure(
                vec!["enchi: virtual environment upgrade cancelled".to_string()],
                1,
            );
        }
    }

    let mut stdout = vec!["Progress:".to_string()];
    stdout.push(format!(
        "  - backup: captured {} custom packages from {}",
        package_count, info.spec
    ));

    // The new environment is built directly at its final path. A venv bakes its own absolute path
    // into `activate*`, script shebangs and (on Windows) the console-script `.exe` launchers, so
    // building it elsewhere and renaming the directory would leave every entry point broken.
    // An existing target is moved aside first so it can be restored if anything fails.
    let backup_path = if destination_exists {
        let backup = match allocate_replacement_backup_path(ctx, &resolved_new_version, &info.name)
        {
            Ok(path) => path,
            Err(error) => {
                stdout.push(format!(
                    "enchi: cannot prepare the existing target for replacement: {error}"
                ));
                stdout.push("The source venv was left unchanged.".to_string());
                return CommandReport::failure(stdout, 1);
            }
        };
        if let Err(error) = rename_with_retry(&destination, &backup) {
            stdout.push(format!(
                "enchi: could not move the existing target venv to a rollback path: {error}"
            ));
            stdout.push("The source venv was left unchanged.".to_string());
            return CommandReport::failure(stdout, 1);
        }
        stdout.push(format!(
            "  - target: moved existing {} to {} for rollback",
            managed_venv_spec(&resolved_new_version, &info.name),
            backup.display()
        ));
        Some(backup)
    } else {
        None
    };
    let backup_ref = backup_path.as_deref();

    let (mut new_info, _local_written, create_steps) =
        match create_managed_venv(ctx, &resolved_new_version, &info.name, false, false, false) {
            Ok(res) => res,
            Err(e) => {
                return abort_upgrade(
                    stdout,
                    &destination,
                    backup_ref,
                    Some(format!("enchi: failed to create migration venv: {e}")),
                );
            }
        };
    stdout.extend(create_steps.into_iter().map(|s| format!("  - {s}")));

    let new_py_path = match &new_info.python_path {
        Some(p) if p.exists() => p.clone(),
        _ => {
            let reason = format!(
                "enchi: new python interpreter was not found on disk at {:?}",
                new_info.python_path
            );
            return abort_upgrade(stdout, &destination, backup_ref, Some(reason));
        }
    };

    stdout.push("  - verify: checking dependency constraints...".to_string());
    let mut restore_mode = PackageRestoreMode::Exact;
    let exact_restore = restore_packages_and_verify(
        &new_py_path,
        &new_info.path,
        &exact_package_requirements,
        false,
    );
    if let Err(exact_error) = exact_restore {
        if package_count == 0 {
            stdout.push(format!(
                "  - verification failed for the fresh environment: {exact_error}"
            ));
            return abort_upgrade(
                stdout,
                &destination,
                backup_ref,
                Some("enchi: dependency verification failed.".to_string()),
            );
        }

        stdout.push(format!(
            "  - compatibility: exact package restore was not usable on runtime {}: {exact_error}",
            resolved_new_version
        ));
        if let Err(cleanup_error) = remove_dir_all_with_retry(&new_info.path) {
            let reason = format!(
                "enchi: could not reset the migration staging environment: {cleanup_error}"
            );
            return abort_upgrade(stdout, &destination, backup_ref, Some(reason));
        }

        let (refreshed_info, _local_written, refresh_steps) = match create_managed_venv(
            ctx,
            &resolved_new_version,
            &info.name,
            false,
            false,
            false,
        ) {
            Ok(res) => res,
            Err(error) => {
                let reason = format!(
                    "enchi: could not recreate the compatibility staging environment: {error}"
                );
                return abort_upgrade(stdout, &destination, backup_ref, Some(reason));
            }
        };
        new_info = refreshed_info;
        stdout.extend(
            refresh_steps
                .into_iter()
                .map(|step| format!("  - compatibility: {step}")),
        );

        let refreshed_python = match &new_info.python_path {
            Some(path) if path.exists() => path.clone(),
            _ => {
                let reason =
                    "enchi: compatibility staging environment has no usable Python interpreter."
                        .to_string();
                return abort_upgrade(stdout, &destination, backup_ref, Some(reason));
            }
        };

        stdout.push(format!(
            "  - compatibility: resolving {} package lower bounds for the target Python...",
            package_count
        ));
        if let Err(compatible_error) = restore_packages_and_verify(
            &refreshed_python,
            &new_info.path,
            &compatible_package_requirements,
            true,
        ) {
            let reason = format!(
                "enchi: compatible package restore and verification failed: {compatible_error}"
            );
            return abort_upgrade(stdout, &destination, backup_ref, Some(reason));
        }
        restore_mode = PackageRestoreMode::Compatible;
    }

    match restore_mode {
        PackageRestoreMode::Exact => stdout.push(format!(
            "  - restore: preserved {} package versions",
            package_count
        )),
        PackageRestoreMode::Compatible => stdout.push(format!(
            "  - restore: installed {} target-compatible package versions",
            package_count
        )),
    }
    stdout.push("    - verification success: all dependency constraints satisfied!".to_string());
    stdout.push(format!(
        "  - finalize: activated migrated venv at {}",
        destination.display()
    ));

    // The migration itself has succeeded. Point selections at the new venv *before* cleanup so a
    // locked file on the old environment (common on Windows) can never leave `.python-version`
    // pointing at a stale spec.
    let final_spec = managed_venv_spec(&resolved_new_version, &info.name);
    retarget_selection_files(ctx, &info.spec, &final_spec, &mut stdout);

    let mut selection_error = None;
    if set_local {
        let report = cmd_local(ctx, std::slice::from_ref(&final_spec), false, true);
        if report.exit_code != 0 {
            stdout.extend(report.stderr);
            selection_error = Some(format!(
                "enchi: migrated to {final_spec}, but writing .python-version failed."
            ));
        } else {
            stdout.push(format!(
                "  - selection: wrote local .python-version for {final_spec}"
            ));
        }
    }

    // Cleanup is best-effort: failures are reported as warnings, not as a failed migration.
    let mut warnings = Vec::new();
    stdout.push("  - cleanup: removing old virtual environment...".to_string());
    match removal::remove_venv(&managed_venvs_root(ctx), &info.path) {
        Ok(()) => {
            prune_empty_parents(&info.path, &managed_venvs_root(ctx));
            stdout.push(format!(
                "    - removed old managed venv at {}",
                info.path.display()
            ))
        }
        Err(error) => {
            warnings.push(format!(
                "the old venv at {} was kept ({error}). Move out anything you want to keep, close what is using it (editors, shells, language servers), then run `enchi venv delete {}`",
                info.path.display(),
                info.spec
            ));
        }
    }

    if let Some(backup) = backup_path {
        match remove_dir_all_with_retry(&backup) {
            Ok(()) => stdout.push(format!(
                "  - target: removed rollback copy {}",
                backup.display()
            )),
            Err(error) => warnings.push(format!(
                "the previous target rollback copy at {} could not be removed ({error}); delete it manually",
                backup.display()
            )),
        }
    }

    for warning in &warnings {
        stdout.push(format!("enchi: warning: {warning}"));
    }

    if let Some(message) = selection_error {
        stdout.push(message);
        return CommandReport::failure(stdout, 1);
    }

    stdout.push(format!(
        "Managed venv successfully upgraded to: {final_spec}"
    ));
    CommandReport::success(stdout)
}

/// What a managed venv holds, as far as moving it to another root is concerned.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VenvPackages {
    /// Installed distributions, not counting pip, setuptools and wheel.
    pub count: usize,
    /// Packages that a rebuild from `pip freeze` cannot reproduce faithfully, with the reason:
    /// builds with a local version label (`torch+cu126`, installed from another index), VCS and URL
    /// installs, and editable installs.
    pub unreproducible: Vec<String>,
}

/// Read the packages of the venv at `python_path` and flag the ones a rebuild cannot reproduce.
pub fn inspect_venv_packages(python_path: &Path) -> Result<VenvPackages, String> {
    let snapshot = snapshot_packages(Some(python_path))?;
    Ok(VenvPackages {
        count: snapshot.package_count,
        unreproducible: unreproducible_requirements(&snapshot.exact_requirements),
    })
}

fn unreproducible_requirements(requirements: &[String]) -> Vec<String> {
    let mut flagged = Vec::new();
    for line in requirements {
        let line = line.trim();
        if line.starts_with("-e ") || line.starts_with("--editable") {
            flagged.push(format!("{line} (editable install)"));
        } else if line.contains(" @ ") || line.contains("://") || line.starts_with("git+") {
            flagged.push(format!("{line} (installed from a URL or VCS)"));
        } else if let Some((name, version)) = line.split_once("==")
            && let Some((_, label)) = version.split_once('+')
            && !label.is_empty()
        {
            flagged.push(format!(
                "{name}=={version} (local build +{label}, installed from another index; the default index would substitute a different build)"
            ));
        }
    }
    flagged
}

/// How a rebuilt venv was restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildMode {
    /// Every package at its exact version.
    Exact,
    /// Exact versions were not available; ordinary pins were retried as lower bounds.
    Compatible,
}

/// The result of [`rebuild_venv_in_root`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VenvRebuild {
    pub packages: usize,
    pub mode: RebuildMode,
    pub path: std::path::PathBuf,
}

/// Rebuild the venv whose interpreter is `source_python` as `<runtime>/envs/<name>` under the
/// root of `dest`, from a snapshot of its packages. The source is only read. The new venv is built
/// at its final path (a venv bakes its own path into scripts, so it cannot be renamed into place),
/// must pass `pip check`, and is removed again if anything fails.
///
/// A venv that holds packages a rebuild cannot reproduce is refused (see
/// [`inspect_venv_packages`]): restoring `torch==2.14.1+cu126` from the default index would
/// quietly install a different build.
pub fn rebuild_venv_in_root(
    source_python: &Path,
    runtime: &str,
    name: &str,
    dest: &AppContext,
) -> Result<VenvRebuild, String> {
    let snapshot = snapshot_packages(Some(source_python))?;
    let flagged = unreproducible_requirements(&snapshot.exact_requirements);
    if !flagged.is_empty() {
        return Err(format!(
            "cannot be rebuilt faithfully: {}",
            flagged.join("; ")
        ));
    }

    let runtime_version =
        resolve_installed_runtime_version(dest, runtime).map_err(|error| error.to_string())?;
    let destination = managed_venv_dir(dest, &runtime_version, name);
    // Whatever is already there is somebody's environment: only an empty folder gives way.
    if destination.exists() && !removal::remove_if_empty(&destination) {
        return Err(format!(
            "{} already exists; move it elsewhere or remove it with `enchi venv delete`",
            destination.display()
        ));
    }

    let build = |dest: &AppContext| -> Result<super::types::ManagedVenvInfo, String> {
        let (info, _, _) = create_managed_venv(dest, &runtime_version, name, false, false, false)
            .map_err(|error| error.to_string())?;
        Ok(info)
    };
    let fail = |reason: String| -> Result<VenvRebuild, String> {
        let _ = remove_dir_all_with_retry(&destination);
        prune_empty_parents(&destination, &managed_venvs_root(dest));
        Err(reason)
    };

    let mut info = match build(dest) {
        Ok(info) => info,
        Err(error) => return fail(error),
    };
    let mut python = match info.python_path.clone().filter(|path| path.exists()) {
        Some(path) => path,
        None => return fail("the new environment has no usable interpreter".to_string()),
    };

    let mut mode = RebuildMode::Exact;
    if let Err(exact_error) =
        restore_packages_and_verify(&python, &info.path, &snapshot.exact_requirements, false)
    {
        if snapshot.package_count == 0 {
            return fail(format!(
                "verification failed for the fresh environment: {exact_error}"
            ));
        }
        if let Err(error) = remove_dir_all_with_retry(&info.path) {
            return fail(format!("could not reset the staging environment: {error}"));
        }
        info = match build(dest) {
            Ok(info) => info,
            Err(error) => return fail(error),
        };
        python = match info.python_path.clone().filter(|path| path.exists()) {
            Some(path) => path,
            None => return fail("the new environment has no usable interpreter".to_string()),
        };
        if let Err(error) = restore_packages_and_verify(
            &python,
            &info.path,
            &snapshot.compatible_requirements,
            true,
        ) {
            return fail(format!(
                "exact restore failed ({exact_error}) and so did the lower-bound retry ({error})"
            ));
        }
        mode = RebuildMode::Compatible;
    }

    Ok(VenvRebuild {
        packages: snapshot.package_count,
        mode,
        path: info.path,
    })
}

/// Packages carried from one runtime to another by [`carry_runtime_packages`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeCarry {
    /// Third-party packages in the old runtime (pip, setuptools and wheel are not counted).
    pub packages: usize,
    /// How they were restored; `None` when there was nothing to carry.
    pub mode: Option<RebuildMode>,
}

/// Install the third-party packages of runtime `old` into runtime `new`, so that moving a global
/// or local pin from one patch to the next does not leave `python` without its packages.
///
/// The packages are restored at their exact versions, then (if that fails) with ordinary pins as
/// lower bounds, and `pip check` must pass. Anything a snapshot cannot reproduce faithfully (a
/// local build such as `torch+cu126`, a URL or VCS install, an editable install) is refused up
/// front. If the restore fails, whatever it installed is removed again so the new runtime is left
/// as it was. The old runtime is only read.
pub fn carry_runtime_packages(
    ctx: &AppContext,
    old: &str,
    new: &str,
) -> Result<RuntimeCarry, String> {
    let old_prefix = installed_version_dir(ctx, old);
    let old_python = super::helpers::interpreter_for_prefix(&old_prefix)
        .ok_or_else(|| format!("{old} has no interpreter"))?;
    carry_packages_into(ctx, &old_python, new)
}

/// [`carry_runtime_packages`] with the old interpreter given by path, for one outside this root.
pub fn carry_packages_into(
    ctx: &AppContext,
    old_python: &Path,
    new: &str,
) -> Result<RuntimeCarry, String> {
    let new_prefix = installed_version_dir(ctx, new);
    let new_python = super::helpers::interpreter_for_prefix(&new_prefix)
        .ok_or_else(|| format!("{new} has no interpreter"))?;

    let snapshot = snapshot_packages(Some(old_python))?;
    if snapshot.package_count == 0 {
        return Ok(RuntimeCarry {
            packages: 0,
            mode: None,
        });
    }
    let flagged = unreproducible_requirements(&snapshot.exact_requirements);
    if !flagged.is_empty() {
        return Err(format!(
            "cannot be carried over faithfully: {}",
            flagged.join("; ")
        ));
    }
    // What the newer runtime already has stays as it is: it is neither replaced by the old
    // version nor taken away should the rest fail.
    let present = snapshot_packages(Some(&new_python))?.exact_requirements;
    let snapshot = snapshot.without(&present);
    if snapshot.package_count == 0 {
        return Ok(RuntimeCarry {
            packages: 0,
            mode: None,
        });
    }

    if let Err(exact_error) = restore_packages_and_verify(
        &new_python,
        &new_prefix,
        &snapshot.exact_requirements,
        false,
    ) {
        uninstall_requirements(&new_python, &snapshot.exact_requirements);
        if let Err(lower_error) = restore_packages_and_verify(
            &new_python,
            &new_prefix,
            &snapshot.compatible_requirements,
            true,
        ) {
            uninstall_requirements(&new_python, &snapshot.compatible_requirements);
            return Err(format!(
                "exact restore failed ({exact_error}) and so did the lower-bound retry ({lower_error}); {new} was returned to a clean state"
            ));
        }
        return Ok(RuntimeCarry {
            packages: snapshot.package_count,
            mode: Some(RebuildMode::Compatible),
        });
    }
    Ok(RuntimeCarry {
        packages: snapshot.package_count,
        mode: Some(RebuildMode::Exact),
    })
}

/// The package a freeze-style line is about, in the spelling that compares equal (PEP 503).
/// `None` for an option line.
fn requirement_name(line: &str) -> Option<String> {
    if line.trim().starts_with('-') {
        return None;
    }
    let name = line
        .split(['=', '<', '>', '!', '~', '@', ' ', ';', '['])
        .next()
        .unwrap_or_default()
        .trim();
    (!name.is_empty()).then(|| name.to_ascii_lowercase().replace(['_', '.'], "-"))
}

impl PackageSnapshot {
    /// The snapshot less the packages that `present` already lists.
    fn without(mut self, present: &[String]) -> Self {
        let present: Vec<String> = present
            .iter()
            .filter_map(|line| requirement_name(line))
            .collect();
        let wanted =
            |line: &String| requirement_name(line).is_none_or(|name| !present.contains(&name));
        self.exact_requirements.retain(wanted);
        self.compatible_requirements.retain(wanted);
        self.package_count = self
            .exact_requirements
            .iter()
            .filter(|line| requirement_name(line).is_some())
            .count();
        self
    }
}

/// Remove the packages named by freeze-style `requirements`, ignoring what is not installed.
fn uninstall_requirements(python: &Path, requirements: &[String]) {
    let names: Vec<String> = requirements
        .iter()
        .filter(|line| !line.trim().starts_with('-'))
        .filter_map(|line| {
            let name = line
                .split(['=', '<', '>', '!', '~', '@', ' ', ';', '['])
                .next()
                .unwrap_or_default()
                .trim();
            (!name.is_empty()).then(|| name.to_string())
        })
        .collect();
    if names.is_empty() {
        return;
    }
    let _ = Command::new(python)
        .headless()
        .args(["-m", "pip", "uninstall", "-y"])
        .args(&names)
        .output();
}

/// Roll back a failed upgrade: drop the partially built target and restore any replaced target.
/// The source venv is never touched before this point, so it is always left unchanged.
pub(super) fn abort_upgrade(
    mut stdout: Vec<String>,
    destination: &Path,
    backup: Option<&Path>,
    reason: Option<String>,
) -> CommandReport {
    if let Some(reason) = reason {
        stdout.push(reason);
    }
    if destination.exists() {
        match remove_dir_all_with_retry(destination) {
            // `venvs/<runtime>/<name>`: drop the runtime folder too if this was its only venv.
            Ok(()) => {
                if let Some(venvs_root) = destination.parent().and_then(Path::parent) {
                    prune_empty_parents(destination, venvs_root);
                }
            }
            Err(error) => stdout.push(format!(
                "enchi: could not remove the partially built environment at {}: {error}",
                destination.display()
            )),
        }
    }
    if let Some(backup) = backup {
        if destination.exists() {
            stdout.push(format!(
                "enchi: the previous target venv was kept at {} because {} could not be cleared",
                backup.display(),
                destination.display()
            ));
        } else if let Err(error) = rename_with_retry(backup, destination) {
            stdout.push(format!(
                "enchi: failed to restore the previous target venv from {} to {}: {error}",
                backup.display(),
                destination.display()
            ));
        } else {
            stdout.push("  - target: restored the previous target venv".to_string());
        }
    }
    stdout.push("The source venv was left unchanged.".to_string());
    CommandReport::failure(stdout, 1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PackageSnapshot {
    exact_requirements: Vec<String>,
    compatible_requirements: Vec<String>,
    package_count: usize,
}

fn snapshot_packages(python_path: Option<&Path>) -> Result<PackageSnapshot, String> {
    let python_path = python_path.ok_or_else(|| {
        "enchi: source managed venv does not have a usable Python interpreter".to_string()
    })?;
    let output = Command::new(python_path)
        .headless()
        .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
        .env("PIP_NO_COLOR", "1")
        .env("NO_COLOR", "1")
        .args(["-m", "pip", "freeze", "--all"])
        .output()
        .map_err(|error| format!("enchi: failed to run pip freeze: {error}"))?;
    if !output.status.success() {
        return Err(format_process_failure("pip freeze", &output));
    }

    let exact_requirements = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter(|line| !is_bootstrap_requirement(line))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    let compatible_requirements = exact_requirements
        .iter()
        .map(|line| lower_bound_requirement(line))
        .collect::<Vec<_>>();
    let package_count = exact_requirements
        .iter()
        .filter(|line| !line.starts_with("--"))
        .count();

    Ok(PackageSnapshot {
        exact_requirements,
        compatible_requirements,
        package_count,
    })
}

fn is_bootstrap_requirement(line: &str) -> bool {
    let lowered = line.to_ascii_lowercase();
    if lowered.contains("#egg=pip")
        || lowered.contains("#egg=setuptools")
        || lowered.contains("#egg=wheel")
        || lowered.contains("#egg=distribute")
    {
        return true;
    }

    let candidate = line.strip_prefix("-e ").unwrap_or(line).trim();
    let name = candidate
        .split(['[', '=', '<', '>', '!', '~', '@', ' ', ';'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(name.as_str(), "pip" | "setuptools" | "wheel" | "distribute")
}

pub(super) fn lower_bound_requirement(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.starts_with("git+")
        || trimmed.contains(" @ ")
        || trimmed.contains("://")
    {
        return trimmed.to_string();
    }

    let Some((name, version)) = trimmed.split_once("==") else {
        return trimmed.to_string();
    };
    let safe_name = !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'));
    if safe_name && !version.is_empty() {
        format!("{name}>={version}")
    } else {
        trimmed.to_string()
    }
}

fn restore_packages_and_verify(
    python_path: &Path,
    staging_path: &Path,
    requirements: &[String],
    lower_bound: bool,
) -> Result<(), String> {
    let requirements_path = if requirements.is_empty() {
        None
    } else {
        Some(write_requirements_file(staging_path, requirements)?)
    };
    let install_result = if let Some(requirements_path) = requirements_path.as_ref() {
        run_pip_install_requirements(python_path, requirements_path, lower_bound)
    } else {
        Ok(())
    };
    if let Some(requirements_path) = requirements_path {
        let _ = fs::remove_file(requirements_path);
    }
    install_result?;
    run_pip_check(python_path)
}

fn write_requirements_file(
    staging_path: &Path,
    requirements: &[String],
) -> Result<std::path::PathBuf, String> {
    let path = staging_path.join(".pyenv-migration-requirements.txt");
    let mut contents = requirements.join("\n");
    contents.push('\n');
    fs::write(&path, contents)
        .map_err(|error| format!("enchi: failed to write migration requirements: {error}"))?;
    Ok(path)
}

fn run_pip_install_requirements(
    python_path: &Path,
    requirements_path: &Path,
    lower_bound: bool,
) -> Result<(), String> {
    let mut command = Command::new(python_path);
    command.headless().args(["-m", "pip", "install"]);
    if lower_bound {
        command.args(["--upgrade", "--upgrade-strategy", "eager"]);
    }
    let output = command
        .args(["-r", &requirements_path.to_string_lossy()])
        .output()
        .map_err(|error| format!("failed to launch pip install: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format_process_failure("pip install", &output))
    }
}

fn run_pip_check(python_path: &Path) -> Result<(), String> {
    let output = Command::new(python_path)
        .headless()
        .args(["-m", "pip", "check"])
        .output()
        .map_err(|error| format!("failed to launch pip check: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format_process_failure("pip check", &output))
    }
}

fn format_process_failure(label: &str, output: &Output) -> String {
    let mut details = String::new();
    for text in [
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    ] {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !details.is_empty() {
            details.push_str(" | ");
        }
        details.push_str(trimmed);
    }

    if details.is_empty() {
        format!(
            "{label} exited with status {:?}",
            output.status.code().unwrap_or(1)
        )
    } else {
        format!(
            "{label} exited with status {:?}: {details}",
            output.status.code().unwrap_or(1)
        )
    }
}

fn allocate_replacement_backup_path(
    ctx: &AppContext,
    base_version: &str,
    name: &str,
) -> Result<std::path::PathBuf, EnchiError> {
    for suffix in 0..100u32 {
        let candidate = if suffix == 0 {
            format!("{name}-previous")
        } else {
            format!("{name}-previous-{suffix}")
        };
        if !is_safe_env_name(&candidate) {
            continue;
        }
        let path = managed_venv_dir(ctx, base_version, &candidate);
        if !path.exists() {
            return Ok(path);
        }
    }
    Err(EnchiError::Io(format!(
        "enchi: could not allocate a rollback path for managed venv `{name}`"
    )))
}

fn retarget_selection_files(
    ctx: &AppContext,
    old_spec: &str,
    new_spec: &str,
    stdout: &mut Vec<String>,
) {
    let local = ctx.dir.join(".python-version");
    if replace_spec_in_file(&local, old_spec, new_spec) {
        stdout.push(format!(
            "  - selection: updated {} from {old_spec} to {new_spec}",
            local.display()
        ));
    }
    let global = ctx.root.join("version");
    if replace_spec_in_file(&global, old_spec, new_spec) {
        stdout.push(format!(
            "  - selection: updated global version file from {old_spec} to {new_spec}"
        ));
    }
}

fn replace_spec_in_file(path: &std::path::Path, old_spec: &str, new_spec: &str) -> bool {
    let Ok(contents) = fs::read_to_string(path) else {
        return false;
    };
    let mut changed = false;
    let mut lines = Vec::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed == old_spec {
            lines.push(new_spec.to_string());
            changed = true;
        } else {
            lines.push(line.to_string());
        }
    }
    if !changed {
        return false;
    }
    let mut next = lines.join("\n");
    if contents.ends_with('\n') {
        next.push('\n');
    }
    fs::write(path, next).is_ok()
}
