// ./crates/enchi-core/src/migrate/import.rs
//! Bringing another pyenv's runtimes and environments into Enchi's root.
//!
//! Unlike a move, nothing outside Enchi's root is changed: the same runtimes are installed here,
//! their packages and the virtual environments are rebuilt from snapshots, and the source is only
//! read. Whatever is already here is skipped, so running it again finishes an interrupted import.

use std::fs;
use std::path::Path;

use super::engine::Backend;
use super::journal::{Journal, Phase, Status};
use super::plan::{
    Action, ItemKind, MigrationKind, MigrationPlan, PlanItem, dir_size, free_bytes, human_bytes,
    venv_python,
};
use crate::config::{load_config, resolve_versions_dir};
use crate::install::install_receipt;
use crate::pyenv::PyenvInstall;

/// Runtimes Enchi has its own installers for: CPython releases and PyPy.
fn installable(name: &str) -> bool {
    (name.starts_with(|ch: char| ch.is_ascii_digit()) && !name.ends_with("-dev"))
        || name.starts_with("pypy")
}

fn installed(to: &Path, name: &str) -> bool {
    let versions = resolve_versions_dir(to, &load_config(to).unwrap_or_default());
    install_receipt(&versions.join(name)).is_some()
}

fn runtime_python(source: &PyenvInstall, name: &str) -> Option<std::path::PathBuf> {
    let prefix = source.versions_dir.join(name);
    venv_python(&prefix).or_else(|| {
        let windows = prefix.join("python.exe");
        windows.exists().then_some(windows)
    })
}

pub(super) fn plan_import(
    source: &PyenvInstall,
    to: &Path,
    skip: &[String],
    backend: &dyn Backend,
) -> MigrationPlan {
    let mut plan = MigrationPlan {
        kind: MigrationKind::Import,
        from: source.root.clone(),
        to: to.to_path_buf(),
        items: Vec::new(),
        warnings: Vec::new(),
        blockers: Vec::new(),
        bytes_needed: 0,
        bytes_free: None,
        compat_link: false,
        finishing: false,
    };
    let skipped = |name: &str| skip.iter().any(|wanted| wanted.trim() == name);
    let mut push = |kind, name: &str, action, reason: String| {
        plan.items.push(PlanItem {
            kind,
            name: name.to_string(),
            action,
            reason,
        });
    };

    let mut bytes = 0;
    let mut available: Vec<&str> = Vec::new();
    for name in &source.runtimes {
        let (action, reason) = if skipped(name) {
            (Action::Leave, "skipped (--skip)".to_string())
        } else if installed(to, name) {
            available.push(name);
            (Action::Leave, "already in Enchi".to_string())
        } else if !installable(name) {
            (
                Action::Leave,
                "not CPython or PyPy, which are what Enchi installs".to_string(),
            )
        } else {
            available.push(name);
            bytes += dir_size(&source.versions_dir.join(name));
            (
                Action::Reinstall,
                "the same version is installed in Enchi, with the packages added to it".to_string(),
            )
        };
        push(ItemKind::Runtime, name, action, reason);
    }

    for venv in &source.venvs {
        let spec = format!("{}/envs/{}", venv.runtime, venv.name);
        let (action, reason) = if skipped(&spec) || skipped(&venv.name) {
            (Action::Leave, "skipped (--skip)".to_string())
        } else if to
            .join("venvs")
            .join(&venv.runtime)
            .join(&venv.name)
            .is_dir()
        {
            (Action::Leave, "already in Enchi".to_string())
        } else if !available.contains(&venv.runtime.as_str()) {
            (
                Action::Leave,
                format!("its runtime {} is not being imported", venv.runtime),
            )
        } else {
            match venv_python(&venv.path) {
                None => (Action::Leave, "has no usable interpreter".to_string()),
                Some(python) => match backend.inspect_venv(&python) {
                    Ok(packages) if packages.unreproducible.is_empty() => {
                        bytes += dir_size(&venv.path);
                        (
                            Action::Rebuild,
                            format!(
                                "rebuilt from a snapshot of its {} packages and verified with `pip check`",
                                packages.count
                            ),
                        )
                    }
                    Ok(packages) => (
                        Action::Leave,
                        format!(
                            "cannot be reproduced automatically: {}",
                            packages.unreproducible.join("; ")
                        ),
                    ),
                    Err(error) => (
                        Action::Leave,
                        format!("its packages could not be read ({error})"),
                    ),
                },
            }
        };
        push(ItemKind::Venv, &spec, action, reason);
    }

    if !source.venvs.is_empty() {
        plan.warnings.push(
            "`.python-version` files that name a pyenv-virtualenv environment need the form <runtime>/envs/<name>".to_string(),
        );
    }
    plan.bytes_needed = bytes;
    plan.bytes_free = free_bytes(to);
    if let Some(free) = plan.bytes_free
        && bytes > free
    {
        plan.blockers.push(format!(
            "not enough free space: about {} needed, {} free",
            human_bytes(bytes),
            human_bytes(free)
        ));
    }
    plan
}

/// Run an import. The returned record is not saved: the next run works out what is left from the
/// runtimes and environments that are already here.
pub(super) fn apply_import(
    source: &PyenvInstall,
    to: &Path,
    skip: &[String],
    backend: &mut dyn Backend,
    progress: &mut dyn FnMut(&str),
) -> Result<Journal, String> {
    let plan = plan_import(source, to, skip, backend);
    if !plan.can_start() {
        return Err(plan.blockers.join("\n"));
    }
    let mut journal = Journal::new(&source.root, to, false);
    journal.backup = Default::default();

    for item in plan
        .items
        .iter()
        .filter(|item| item.action != Action::Leave)
    {
        let key = item.key();
        let outcome = match item.kind {
            ItemKind::Runtime => {
                progress(&format!("installing {}", item.name));
                backend.install_runtime(to, &item.name, progress).map(|()| {
                    if let Some(python) = runtime_python(source, &item.name)
                        && let Err(error) =
                            backend.carry_packages(&python, to, &item.name, progress)
                    {
                        journal.notes.push(format!(
                            "the packages added to {} were not copied: {error}",
                            item.name
                        ));
                    }
                    String::new()
                })
            }
            ItemKind::Venv => {
                progress(&format!("rebuilding {}", item.name));
                rebuild(source, to, &item.name, &journal, backend, progress)
            }
            _ => continue,
        };
        match outcome {
            Ok(message) => journal.set(&key, Status::Done, message),
            Err(error) => {
                progress(&format!("  failed: {error}"));
                journal.set(&key, Status::Failed, error);
            }
        }
    }

    write_global_version(source, to)?;
    backend.rehash(to, progress)?;
    journal.phase = if journal.failures().is_empty() {
        Phase::Complete
    } else {
        Phase::NeedsAttention
    };
    Ok(journal)
}

fn rebuild(
    source: &PyenvInstall,
    to: &Path,
    spec: &str,
    journal: &Journal,
    backend: &mut dyn Backend,
    progress: &mut dyn FnMut(&str),
) -> Result<String, String> {
    let venv = source
        .venvs
        .iter()
        .find(|venv| format!("{}/envs/{}", venv.runtime, venv.name) == spec)
        .ok_or_else(|| format!("{spec} is no longer there"))?;
    if journal.status(&format!("runtime:{}", venv.runtime)) == Status::Failed {
        return Err(format!("its runtime {} was not installed", venv.runtime));
    }
    let python =
        venv_python(&venv.path).ok_or_else(|| format!("{spec} has no usable interpreter"))?;
    backend.rebuild_venv(&python, to, &venv.runtime, &venv.name, progress)
}

/// Take over the global version, only if Enchi has none yet and only the entries that came across.
fn write_global_version(source: &PyenvInstall, to: &Path) -> Result<(), String> {
    let file = to.join("version");
    if file.exists() {
        return Ok(());
    }
    let kept: Vec<String> = source
        .global
        .iter()
        .filter_map(|entry| {
            if entry == "system" || installed(to, entry) {
                return Some(entry.clone());
            }
            // pyenv-virtualenv lets an environment be named on its own.
            source
                .venvs
                .iter()
                .find(|venv| venv.name == *entry)
                .filter(|venv| {
                    to.join("venvs")
                        .join(&venv.runtime)
                        .join(&venv.name)
                        .is_dir()
                })
                .map(|venv| format!("{}/envs/{}", venv.runtime, venv.name))
        })
        .collect();
    if kept.is_empty() {
        return Ok(());
    }
    fs::write(file, kept.join("\n") + "\n")
        .map_err(|error| format!("cannot write the global version file: {error}"))
}
