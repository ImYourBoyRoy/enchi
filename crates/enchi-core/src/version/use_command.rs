// ./crates/enchi-core/src/version/use_command.rs
//! `enchi use`: select a Python version (or managed venv) and install it first when it is missing.

use crate::catalog::latest_installed_version;
use crate::command::CommandReport;
use crate::context::AppContext;
use crate::install::{InstallCommandOptions, cmd_install};
use crate::venv::{VenvUseScope, cmd_venv_use, resolve_managed_venv};

use super::commands::{cmd_global, cmd_local};
use super::files::{find_local_version_file, read_version_file};
use super::selection::ensure_versions_exist;

/// Select `version` for this directory (or everywhere with `global`). Without a version, install
/// whatever the nearest `.python-version` asks for. `json` keeps install progress off stdout.
pub fn cmd_use(ctx: &AppContext, version: Option<&str>, global: bool, json: bool) -> CommandReport {
    match version.map(str::trim).filter(|value| !value.is_empty()) {
        Some(version) => use_version(ctx, version, global, json),
        None if global => CommandReport::failure(
            vec!["enchi: `use --global` needs a version, such as `enchi use --global 3.14`".into()],
            1,
        ),
        None => use_project_file(ctx, json),
    }
}

fn use_version(ctx: &AppContext, version: &str, global: bool, json: bool) -> CommandReport {
    if resolve_managed_venv(ctx, version).is_ok() {
        let scope = if global {
            VenvUseScope::Global
        } else {
            VenvUseScope::Local
        };
        return with_notes(ctx, global, cmd_venv_use(ctx, version, scope));
    }

    if let Err(report) = ensure_installed(ctx, version, json) {
        return report;
    }

    let versions = [version.to_string()];
    let written = if global {
        cmd_global(ctx, &versions, false)
    } else {
        cmd_local(ctx, &versions, false, false)
    };
    if written.exit_code != 0 {
        return written;
    }

    let resolved = display_version(ctx, version);
    let place = if global {
        "by default".to_string()
    } else {
        format!("in {}", ctx.dir.display())
    };
    with_notes(
        ctx,
        global,
        CommandReport::success_one(format!("Using {resolved} {place}.")),
    )
}

fn use_project_file(ctx: &AppContext, json: bool) -> CommandReport {
    let Some(file) = find_local_version_file(&ctx.dir) else {
        return CommandReport::failure(
            vec![
                "enchi: no version given, and no .python-version file here or in a parent folder"
                    .into(),
                "hint: run `enchi use 3`, or `enchi available` to see what can be installed".into(),
            ],
            1,
        );
    };
    let versions = match read_version_file(&file) {
        Ok(versions) => versions,
        Err(errors) => {
            let lines = errors.iter().map(ToString::to_string).collect();
            return CommandReport::failure(lines, 1);
        }
    };
    for version in &versions {
        if let Err(report) = ensure_installed(ctx, version, json) {
            return report;
        }
    }
    let resolved: Vec<String> = versions
        .iter()
        .map(|version| display_version(ctx, version))
        .collect();
    with_notes(
        ctx,
        false,
        CommandReport::success_one(format!(
            "Using {} (from {}).",
            resolved.join(", "),
            file.display()
        )),
    )
}

/// Install `version` unless something installed already satisfies it.
fn ensure_installed(ctx: &AppContext, version: &str, json: bool) -> Result<(), CommandReport> {
    if ensure_versions_exist(ctx, &[version.to_string()], false, "enchi use").is_ok() {
        return Ok(());
    }
    // A venv spec names something only `venv create` can make; installing would misread it.
    if version.contains("/envs/") || version.starts_with("venv:") {
        return Err(CommandReport::failure(
            vec![
                format!("enchi: managed venv `{version}` does not exist"),
                "hint: create it with `enchi venv create <version> <name>`".into(),
            ],
            1,
        ));
    }
    let report = cmd_install(
        ctx,
        &InstallCommandOptions {
            list: false,
            force: false,
            dry_run: false,
            json,
            known: false,
            family: None,
            versions: vec![version.to_string()],
        },
    );
    if report.exit_code == 0 {
        Ok(())
    } else {
        Err(report)
    }
}

fn display_version(ctx: &AppContext, version: &str) -> String {
    match latest_installed_version(ctx, version) {
        _ if version == "system" => "the system Python".to_string(),
        Some(resolved) => format!("Python {resolved}"),
        None => version.to_string(),
    }
}

/// Say so when the new selection will not take effect in this shell.
fn with_notes(ctx: &AppContext, global: bool, mut report: CommandReport) -> CommandReport {
    if report.exit_code != 0 {
        return report;
    }
    if let Some(active) = &ctx.env_version {
        report.stdout.push(format!(
            "Note: this shell is pinned to {active} by ENCHI_VERSION; run `enchi shell --unset` to release it."
        ));
    } else if global && let Some(file) = find_local_version_file(&ctx.dir) {
        report.stdout.push(format!(
            "Note: {} still decides the version in this folder.",
            file.display()
        ));
    }
    let shims = ctx.shims_dir();
    let on_path = ctx
        .path_env
        .as_ref()
        .is_some_and(|path| std::env::split_paths(path).any(|entry| entry == shims));
    if !on_path {
        report.stdout.push(
            "Note: `python` will not follow this yet because Enchi's shims are not on PATH; run `enchi init` to see how to add them."
                .into(),
        );
    }
    report
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    fn test_context() -> (TempDir, AppContext) {
        let temp = TempDir::new().unwrap();
        let mut ctx = crate::test_support::context(&temp.path().join("root"));
        ctx.dir = temp.path().join("work");
        fs::create_dir_all(&ctx.dir).unwrap();
        (temp, ctx)
    }

    #[test]
    fn selects_an_installed_version_by_prefix() {
        let (_temp, ctx) = test_context();
        fs::create_dir_all(ctx.versions_dir().join("3.14.7")).unwrap();
        let report = cmd_use(&ctx, Some("3.14"), false, false);
        assert_eq!(report.exit_code, 0, "{:?}", report.stderr);
        assert!(report.stdout[0].starts_with("Using Python 3.14.7 in "));
        assert_eq!(
            fs::read_to_string(ctx.dir.join(".python-version"))
                .unwrap()
                .trim(),
            "3.14"
        );
    }

    #[test]
    fn global_scope_warns_when_a_project_file_wins() {
        let (_temp, ctx) = test_context();
        fs::create_dir_all(ctx.versions_dir().join("3.14.7")).unwrap();
        fs::write(ctx.dir.join(".python-version"), "3.14\n").unwrap();
        let report = cmd_use(&ctx, Some("3.14.7"), true, false);
        assert_eq!(report.exit_code, 0, "{:?}", report.stderr);
        assert!(ctx.root.join("version").is_file());
        assert!(
            report
                .stdout
                .iter()
                .any(|line| line.contains("still decides"))
        );
    }

    #[test]
    fn without_a_version_it_follows_the_project_file_or_explains_itself() {
        let (_temp, ctx) = test_context();
        let report = cmd_use(&ctx, None, false, false);
        assert_eq!(report.exit_code, 1);
        assert!(report.stderr[1].contains("enchi use 3"));

        fs::create_dir_all(ctx.versions_dir().join("3.14.7")).unwrap();
        fs::write(ctx.dir.join(".python-version"), "3.14.7\n").unwrap();
        let report = cmd_use(&ctx, None, false, false);
        assert_eq!(report.exit_code, 0, "{:?}", report.stderr);
        assert!(report.stdout[0].starts_with("Using Python 3.14.7 (from "));
    }

    #[test]
    fn a_missing_venv_is_not_mistaken_for_a_runtime_to_install() {
        let (_temp, ctx) = test_context();
        let report = cmd_use(&ctx, Some("3.14.7/envs/api"), false, false);
        assert_eq!(report.exit_code, 1);
        assert!(report.stderr[0].contains("does not exist"));
        assert!(!ctx.dir.join(".python-version").exists());
    }
}
