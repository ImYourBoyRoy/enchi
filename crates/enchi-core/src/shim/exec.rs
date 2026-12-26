// ./crates/enchi-core/src/shim/exec.rs
//! Shim-backed executable dispatch for selected runtimes and managed envs.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::Command;

use crate::command::CommandReport;
use crate::context::AppContext;
use crate::executable::{find_command_in_version, find_system_command};
use crate::plugin::{parse_hook_actions, run_hook_scripts};
use crate::runtime::{managed_search_roots_for_version, prefix_bin_dirs};
use crate::version::resolve_selected_versions;

use super::paths::adjusted_path;
use super::rehash::rehash_after_change;
use super::types::ExecTarget;

/// Run `command` from the selected Python and wait for it.
pub fn cmd_exec(ctx: &AppContext, command: &str, args: &[String]) -> CommandReport {
    match prepare(ctx, command, args) {
        Ok(child) => run_and_wait(ctx, child, command, args),
        Err(report) => report,
    }
}

/// Like [`cmd_exec`], for the CLI and the shims: on Unix this process becomes the command, so
/// Ctrl-C, job control and exit signals behave as if the command had been started directly.
/// Commands that may add or remove programs are waited for, to refresh the shims afterwards.
pub fn exec_command(ctx: &AppContext, command: &str, args: &[String]) -> CommandReport {
    #[cfg(unix)]
    if !may_change_commands(command, args) {
        use std::os::unix::process::CommandExt;

        return match prepare(ctx, command, args) {
            Ok(mut child) => {
                let error = child.exec();
                start_failure(&child, &error)
            }
            Err(report) => report,
        };
    }
    cmd_exec(ctx, command, args)
}

fn run_and_wait(
    ctx: &AppContext,
    mut child: Command,
    command: &str,
    args: &[String],
) -> CommandReport {
    let status = match child.status() {
        Ok(status) => status,
        Err(error) => return start_failure(&child, &error),
    };
    let mut stderr = Vec::new();
    if may_change_commands(command, args)
        && let Some(change) = rehash_after_change(ctx)
        && std::io::stderr().is_terminal()
    {
        stderr.push(change);
    }
    CommandReport {
        stdout: Vec::new(),
        stderr,
        exit_code: exit_code(status),
    }
}

fn start_failure(child: &Command, error: &std::io::Error) -> CommandReport {
    CommandReport::failure(
        vec![format!(
            "enchi: failed to execute {}: {error}",
            child.get_program().to_string_lossy()
        )],
        1,
    )
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    status.code().unwrap_or(1)
}

/// Whether a command installs or removes programs next to Python: pip and friends, or
/// `python -m pip`.
fn may_change_commands(command: &str, args: &[String]) -> bool {
    const INSTALLERS: &[&str] = &[
        "conda",
        "easy_install",
        "ensurepip",
        "flit",
        "hatch",
        "mamba",
        "pdm",
        "poetry",
        "uv",
    ];
    let installs = |name: &str| {
        let name = name.to_ascii_lowercase();
        INSTALLERS.contains(&name.as_str()) || name.starts_with("pip")
    };
    if installs(command) {
        return true;
    }
    command.to_ascii_lowercase().starts_with("python")
        && args
            .iter()
            .position(|arg| arg == "-m")
            .and_then(|index| args.get(index + 1))
            .is_some_and(|module| installs(module))
}

fn prepare(ctx: &AppContext, command: &str, args: &[String]) -> Result<Command, CommandReport> {
    let target = resolve_exec_target(ctx, command)?;

    let origin = crate::version::version_origin(ctx).to_string();
    let selected = resolve_selected_versions(ctx, false);
    let selected_value = selected.versions.join(":");
    let hook_results = match run_hook_scripts(
        ctx,
        "exec",
        &[
            ("PYENV_COMMAND", command.to_string()),
            (
                "PYENV_COMMAND_PATH",
                target.executable.display().to_string(),
            ),
            ("PYENV_VERSION", selected_value),
            ("PYENV_VERSION_ORIGIN", origin),
            (
                "PYENV_VERSION_RESOLVED",
                target
                    .version_name
                    .clone()
                    .unwrap_or_else(|| "system".to_string()),
            ),
        ],
    ) {
        Ok(results) => results,
        Err(error) => return Err(CommandReport::failure(vec![error.to_string()], 1)),
    };
    let hook_actions = parse_hook_actions(
        &hook_results
            .into_iter()
            .flat_map(|result| result.stdout)
            .collect::<Vec<_>>(),
    );

    let executable = hook_actions.command_path.unwrap_or(target.executable);
    let mut prefix_dirs = hook_actions.prepend_paths;
    prefix_dirs.extend(target.prefix_dirs);

    let mut child = Command::new(&executable);
    child.args(args);
    child.current_dir(&ctx.dir);
    child.env("PYENV_COMMAND", command);

    if let Some(path) = adjusted_path(ctx, &prefix_dirs) {
        child.env("PATH", path);
    }

    for (key, value) in hook_actions.env_pairs {
        child.env(key, value);
    }

    Ok(child)
}

fn resolve_exec_target(ctx: &AppContext, command: &str) -> Result<ExecTarget, CommandReport> {
    let selected = resolve_selected_versions(ctx, false);
    let origin = selected.origin.to_string();
    let mut searched_system = false;

    for version in &selected.versions {
        if version == "system" {
            searched_system = true;
            if let Some(path) = find_system_command(ctx, command) {
                return Ok(ExecTarget {
                    executable: path,
                    prefix_dirs: Vec::new(),
                    version_name: Some("system".to_string()),
                });
            }
            continue;
        }

        if let Some(path) = find_command_in_version(ctx, version, command) {
            return Ok(ExecTarget {
                executable: path,
                prefix_dirs: managed_search_roots_for_version(ctx, version)
                    .into_iter()
                    .flat_map(|prefix| prefix_bin_dirs(&prefix))
                    .collect::<Vec<PathBuf>>(),
                version_name: Some(version.clone()),
            });
        }
    }

    if !searched_system && let Some(path) = find_system_command(ctx, command) {
        return Ok(ExecTarget {
            executable: path,
            prefix_dirs: Vec::new(),
            version_name: Some("system".to_string()),
        });
    }

    let mut stderr = selected
        .missing
        .into_iter()
        .map(|version| {
            if version.contains("/envs/")
                || version.contains("\\envs\\")
                || version.starts_with("venv:")
            {
                format!("enchi: managed venv `{version}` no longer exists (set by {origin})")
            } else {
                format!(
                    "enchi: version `{version}` is not installed (set by {origin}); run `enchi install {version}`"
                )
            }
        })
        .collect::<Vec<_>>();
    stderr.push(format!("enchi: {command}: command not found"));
    let elsewhere = crate::executable::cmd_whence(ctx, command, false).stdout;
    if let Some(newest) = elsewhere.last() {
        stderr.push(format!(
            "The `{command}` command exists in: {}. Switch with `enchi use {newest}`.",
            elsewhere.join(", ")
        ));
    }
    Err(CommandReport::failure(stderr, 127))
}
