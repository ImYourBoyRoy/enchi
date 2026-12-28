// ./crates/enchi-core/src/migrate/engine.rs
//! Running a migration: apply (and resume), roll back, and clean up.
//!
//! Everything that needs the network or changes the user's shell (installing runtimes, rebuilding
//! venvs, rewiring the profile) goes through [`Backend`], so the order of steps, the journal, the
//! link swap and the failure handling can be tested with a fake.

use std::fs;
use std::path::Path;

use super::journal::{Journal, Phase, Status};
use super::plan::{Action, ItemKind, MigrationPlan, PlanItem, PlanOptions, plan, venv_python};
use crate::config::{load_config, resolve_versions_dir};
use crate::install::install_receipt;
use crate::venv::VenvPackages;

/// The parts of a migration that touch the network or the user's shell.
pub trait Backend {
    /// What a venv holds, to tell whether a rebuild can reproduce it.
    fn inspect_venv(&self, python: &Path) -> Result<VenvPackages, String>;
    /// Install Enchi's programs into `to` without touching shell profiles.
    fn install_enchi(&mut self, to: &Path, progress: &mut dyn FnMut(&str)) -> Result<(), String>;
    fn install_runtime(
        &mut self,
        to: &Path,
        name: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<(), String>;
    /// Rebuild the venv whose interpreter is `python` as `<runtime>/envs/<name>` under `to`.
    fn rebuild_venv(
        &mut self,
        python: &Path,
        to: &Path,
        runtime: &str,
        name: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<String, String>;
    /// Install into runtime `name` under `to` the packages added to the interpreter `python`.
    fn carry_packages(
        &mut self,
        python: &Path,
        to: &Path,
        name: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<(), String>;
    /// Regenerate the shims under `to`.
    fn rehash(&mut self, to: &Path, progress: &mut dyn FnMut(&str)) -> Result<(), String>;
    /// Point the shell profile and shims at `root` (whose programs are in `root/bin`).
    fn rewire(&mut self, root: &Path, progress: &mut dyn FnMut(&str)) -> Result<(), String>;
}

#[derive(Debug, Clone, Default)]
pub struct ApplyOptions {
    pub plan: PlanOptions,
}

/// Run the migration described by `plan_options` from `from` into `to`.
///
/// `running_from_old_root` says the program doing this lives in the old root, which on Windows
/// cannot be renamed while it runs; the last step is then left for the new program to finish.
pub fn apply(
    from: &Path,
    to: &Path,
    options: &ApplyOptions,
    backend: &mut dyn Backend,
    running_from_old_root: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<Journal, String> {
    let existing = Journal::load(to).filter(|journal| {
        journal.from == from && !matches!(journal.phase, Phase::RolledBack | Phase::Complete)
    });
    if let Some(done) =
        Journal::load(to).filter(|journal| journal.from == from && journal.phase == Phase::Complete)
    {
        return Err(format!(
            "this migration already finished ({} -> {}); run `enchi migrate --cleanup` to remove the old root's backup",
            done.from.display(),
            done.to.display()
        ));
    }

    let mut plan_options = options.plan.clone();
    plan_options.resuming = existing.is_some();
    let migration = plan(from, to, &plan_options, &|python| {
        backend.inspect_venv(python)
    });
    if !migration.can_start() {
        return Err(migration.blockers.join("\n"));
    }

    let mut journal = match existing {
        Some(journal) => {
            progress(&format!(
                "resuming the migration that was started earlier ({:?})",
                journal.phase
            ));
            journal
        }
        None => Journal::new(from, to, migration.compat_link),
    };
    journal.compat_link = migration.compat_link;
    fs::create_dir_all(to).map_err(|error| format!("cannot create {}: {error}", to.display()))?;
    journal.save()?;

    if journal.phase == Phase::Running || journal.phase == Phase::NeedsAttention {
        journal.phase = Phase::Running;
        journal.save()?;
        move_items(from, to, &migration, &mut journal, backend, progress)?;
        write_version_file(from, to, &migration, &journal, progress)?;

        if !journal.failures().is_empty() {
            journal.phase = Phase::NeedsAttention;
            journal.save()?;
            return Ok(journal);
        }

        progress("pointing the shell profile and shims at the new root");
        backend.rewire(to, progress)?;
        journal.phase = Phase::Rewired;
        journal.save()?;
    }

    if journal.phase == Phase::Rewired {
        // Windows cannot rename a directory that holds the running program.
        let defer = running_from_old_root && cfg!(windows);
        finish_link(from, &mut journal, defer, progress)?;
    }
    Ok(journal)
}

/// Copy, install and rebuild every item in the plan that is not already done.
fn move_items(
    from: &Path,
    to: &Path,
    migration: &MigrationPlan,
    journal: &mut Journal,
    backend: &mut dyn Backend,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let order = [
        ItemKind::Binaries,
        ItemKind::Config,
        ItemKind::Hooks,
        ItemKind::Plugins,
        ItemKind::Cache,
        ItemKind::Runtime,
        ItemKind::Venv,
    ];
    for kind in order {
        for item in migration.items.iter().filter(|item| item.kind == kind) {
            if item.action == Action::Leave {
                continue;
            }
            let key = item.key();
            if journal.status(&key) == Status::Done {
                continue;
            }
            progress(&format!("{} {}", verb(item), item.name));
            let outcome = run_item(from, to, item, journal, backend, progress);
            match outcome {
                Ok(message) => journal.set(&key, Status::Done, message),
                Err(error) => {
                    progress(&format!("  failed: {error}"));
                    journal.set(&key, Status::Failed, error);
                }
            }
            journal.save()?;
        }
    }
    Ok(())
}

fn verb(item: &PlanItem) -> &'static str {
    match item.action {
        Action::Install => "installing",
        Action::Reinstall => "reinstalling",
        Action::Rebuild => "rebuilding",
        Action::Copy => "copying",
        Action::Leave => "leaving",
    }
}

fn run_item(
    from: &Path,
    to: &Path,
    item: &PlanItem,
    journal: &Journal,
    backend: &mut dyn Backend,
    progress: &mut dyn FnMut(&str),
) -> Result<String, String> {
    match item.kind {
        ItemKind::Binaries => backend.install_enchi(to, progress).map(|()| String::new()),
        ItemKind::Config | ItemKind::Hooks | ItemKind::Plugins | ItemKind::Cache => {
            let name = if item.kind == ItemKind::Hooks {
                "enchi.d"
            } else {
                &item.name
            };
            copy_entry(&from.join(&item.name), &to.join(name))?;
            Ok(String::new())
        }
        ItemKind::Runtime => {
            // The settings were copied first, so the new root's own config says where runtimes go.
            let versions = resolve_versions_dir(to, &load_config(to).unwrap_or_default());
            let target = versions.join(&item.name);
            if install_receipt(&target).is_some() {
                return Ok("already installed in the new root".to_string());
            }
            // A half-built runtime from a crashed attempt must not be mistaken for a finished one.
            if target.exists() {
                fs::remove_dir_all(&target)
                    .map_err(|error| format!("cannot clear {}: {error}", target.display()))?;
            }
            backend.install_runtime(to, &item.name, progress)?;
            let old =
                resolve_versions_dir(from, &load_config(from).unwrap_or_default()).join(&item.name);
            let python = venv_python(&old).or_else(|| Some(old.join("python.exe")));
            if let Some(python) = python.filter(|python| python.exists())
                && let Err(error) = backend.carry_packages(&python, to, &item.name, progress)
            {
                return Ok(format!("its added packages were not copied: {error}"));
            }
            Ok(String::new())
        }
        ItemKind::Venv => {
            let (runtime, name) = item
                .name
                .split_once("/envs/")
                .ok_or_else(|| format!("unexpected venv name {}", item.name))?;
            let source = from.join("venvs").join(runtime).join(name);
            let python = venv_python(&source)
                .ok_or_else(|| format!("{} has no interpreter", source.display()))?;
            if journal.status(&format!("runtime:{runtime}")) != Status::Done {
                return Err(format!(
                    "its runtime {runtime} was not installed in the new root"
                ));
            }
            backend.rebuild_venv(&python, to, runtime, name, progress)
        }
        ItemKind::Other => Ok(String::new()),
    }
}

/// The global version, minus anything that did not make it across.
fn write_version_file(
    from: &Path,
    to: &Path,
    migration: &MigrationPlan,
    journal: &Journal,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let Ok(text) = fs::read_to_string(from.join("version")) else {
        return Ok(());
    };
    let moved = |name: &str| {
        name == "system"
            || migration.items.iter().any(|item| {
                matches!(item.kind, ItemKind::Runtime | ItemKind::Venv)
                    && item.name == name
                    && journal.status(&item.key()) == Status::Done
            })
    };
    let mut kept = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if moved(line) {
            kept.push(line.to_string());
        } else {
            progress(&format!(
                "the global version {line} was not migrated, so it is left out of the new version file"
            ));
        }
    }
    if kept.is_empty() {
        return Ok(());
    }
    fs::write(to.join("version"), kept.join("\n") + "\n")
        .map_err(|error| format!("cannot write the new version file: {error}"))
}

/// The note left while the last step waits for a program outside the old root.
const DEFERRED_NOTE: &str = "the program that is running lives in";

/// Move the old root aside and leave a link to the new one, if that was asked for and is safe.
/// With `defer` the step is left for a later run (from the new root) and a note says so.
pub(super) fn finish_link(
    from: &Path,
    journal: &mut Journal,
    defer: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    if !journal.compat_link {
        journal.phase = Phase::Complete;
        journal
            .notes
            .push("the old root was left where it is".to_string());
        return journal.save();
    }
    if defer {
        let message = format!(
            "{DEFERRED_NOTE} {}, which Windows cannot move while it runs; open a new terminal and run `enchi migrate --apply` again to finish",
            from.display()
        );
        progress(&message);
        if !journal.notes.contains(&message) {
            journal.notes.push(message);
        }
        return journal.save();
    }
    if journal.backup.exists() {
        return Err(format!(
            "{} already exists; move it away and run the migration again to finish",
            journal.backup.display()
        ));
    }
    progress(&format!(
        "moving the old root to {} and linking {} to the new root",
        journal.backup.display(),
        from.display()
    ));
    fs::rename(from, &journal.backup)
        .map_err(|error| format!("cannot move {} aside: {error}", from.display()))?;
    if let Err(error) = make_dir_link(from, &journal.to) {
        // Put the old root back so the machine is as it was.
        let _ = fs::rename(&journal.backup, from);
        return Err(format!(
            "cannot link {} to the new root: {error}",
            from.display()
        ));
    }
    // The step that note was waiting for is done; leaving it would tell the user to run it again.
    journal
        .notes
        .retain(|note| !note.starts_with(DEFERRED_NOTE));
    journal.phase = Phase::Complete;
    journal.save()
}

/// Undo a migration: put the old root back and point the profile at it again. The new root is
/// left alone (delete it yourself, or keep it).
pub fn rollback(
    from: &Path,
    to: &Path,
    backend: &mut dyn Backend,
    progress: &mut dyn FnMut(&str),
) -> Result<Journal, String> {
    let mut journal = Journal::load(to)
        .ok_or_else(|| format!("no migration record found in {}", to.display()))?;
    if journal.phase == Phase::RolledBack {
        return Err("this migration was already rolled back".to_string());
    }

    let was_rewired = matches!(journal.phase, Phase::Rewired | Phase::Complete);
    if is_link(from) {
        progress(&format!("removing the link {}", from.display()));
        remove_dir_link(from)
            .map_err(|error| format!("cannot remove the link {}: {error}", from.display()))?;
    }
    if journal.backup.exists() && !from.exists() {
        progress(&format!(
            "moving {} back to {}",
            journal.backup.display(),
            from.display()
        ));
        fs::rename(&journal.backup, from)
            .map_err(|error| format!("cannot restore {}: {error}", from.display()))?;
    }
    if was_rewired {
        progress("pointing the shell profile and shims back at the old root");
        backend.rewire(from, progress)?;
    }
    journal.phase = Phase::RolledBack;
    journal.save()?;
    Ok(journal)
}

/// Delete the backup of the old root once the new one has proven itself.
pub fn cleanup(to: &Path, progress: &mut dyn FnMut(&str)) -> Result<Journal, String> {
    let journal = Journal::load(to)
        .ok_or_else(|| format!("no migration record found in {}", to.display()))?;
    if journal.phase != Phase::Complete {
        return Err(format!(
            "the migration is not finished (it is {:?}); there is nothing to clean up yet",
            journal.phase
        ));
    }
    if journal.backup.exists() {
        progress(&format!("removing {}", journal.backup.display()));
        fs::remove_dir_all(&journal.backup)
            .map_err(|error| format!("cannot remove {}: {error}", journal.backup.display()))?;
    }
    Ok(journal)
}

/// Copy a file or a directory tree, keeping symlinks as links.
fn copy_entry(from: &Path, to: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(from)
        .map_err(|error| format!("cannot read {}: {error}", from.display()))?;
    if metadata.is_dir() {
        fs::create_dir_all(to)
            .map_err(|error| format!("cannot create {}: {error}", to.display()))?;
        for entry in fs::read_dir(from)
            .map_err(|error| format!("cannot read {}: {error}", from.display()))?
        {
            let entry = entry.map_err(|error| error.to_string())?;
            copy_entry(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else if metadata.file_type().is_symlink() {
        let target = fs::read_link(from).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            if to.exists() || fs::symlink_metadata(to).is_ok() {
                let _ = fs::remove_file(to);
            }
            std::os::unix::fs::symlink(target, to)
                .map_err(|error| format!("cannot link {}: {error}", to.display()))
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            fs::copy(from, to)
                .map(|_| ())
                .map_err(|error| format!("cannot copy {}: {error}", from.display()))
        }
    } else {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        fs::copy(from, to)
            .map(|_| ())
            .map_err(|error| format!("cannot copy {}: {error}", from.display()))
    }
}

/// Whether `path` is a symlink, or on Windows a junction.
pub(super) fn is_link(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            metadata.file_type().is_symlink() || (cfg!(windows) && fs::read_link(path).is_ok())
        }
        Err(_) => false,
    }
}

#[cfg(unix)]
fn make_dir_link(link: &Path, target: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// A junction needs no special privilege, unlike a symlink.
#[cfg(windows)]
fn make_dir_link(link: &Path, target: &Path) -> std::io::Result<()> {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "mklink /J exited with {status}"
        )))
    }
}

#[cfg(unix)]
fn remove_dir_link(link: &Path) -> std::io::Result<()> {
    fs::remove_file(link)
}

#[cfg(windows)]
fn remove_dir_link(link: &Path) -> std::io::Result<()> {
    fs::remove_dir(link)
}
