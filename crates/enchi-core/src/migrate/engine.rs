// ./crates/enchi-core/src/migrate/engine.rs
//! Running a migration: apply (and resume), roll back, and clean up.
//!
//! Everything that needs the network or changes the user's shell (installing runtimes, rebuilding
//! venvs, rewiring the profile) goes through [`Backend`], so the order of steps, the journal, the
//! link swap and the failure handling can be tested with a fake.

use std::fs;
use std::path::{Path, PathBuf};

use super::journal::{Journal, Phase, Status, backup_path};
use super::plan::{Action, ItemKind, MigrationPlan, PlanItem, PlanOptions, plan, venv_python};
use crate::config::{load_config, resolve_versions_dir};
use crate::install::install_receipt;
use crate::installer::{InstallLayout, OwnedItem, data_items, program_items, prune_empty};
use crate::removal;
pub(super) use crate::removal::is_link;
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

/// The journal entry that says a runtime's added packages are all in the new root.
fn packages_key(runtime: &str) -> String {
    format!("packages:{runtime}")
}

/// Written before an item is built in the new root and removed once it is finished, so a later run
/// knows which unfinished folders are its own.
fn building_marker(to: &Path, key: &str) -> PathBuf {
    to.join(super::journal::JOURNAL_DIR)
        .join("building")
        .join(key.replace(['/', '\\', ':'], "_"))
}

fn start_building(marker: &Path) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        if let Some(parent) = marker.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(marker, "")
    };
    write().map_err(|error| format!("cannot write {}: {error}", marker.display()))
}

/// The marker goes once nothing unfinished of this attempt is left. After a crash, or when the
/// clean-up of a failed attempt could not remove everything, it stays.
fn finish_building(marker: &Path, target: &Path, succeeded: bool) {
    if succeeded || !target.exists() {
        let _ = fs::remove_file(marker);
    }
}

/// Remove what an interrupted attempt left at `target`. A folder this migration did not start,
/// such as an environment the person made there themselves, is never deleted.
fn clear_half_built(boundary: &Path, target: &Path, marker: &Path) -> Result<(), String> {
    if !target.exists() || crate::removal::remove_if_empty(target) {
        return Ok(());
    }
    if !marker.is_file() {
        return Err(format!(
            "{} already exists and was not made by this migration; move it elsewhere and run this again",
            target.display()
        ));
    }
    removal::remove_tree(boundary, target)
        .map_err(|error| format!("cannot clear {}: {error}", target.display()))
}

fn run_item(
    from: &Path,
    to: &Path,
    item: &PlanItem,
    journal: &mut Journal,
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
            if install_receipt(&target).is_none() {
                let marker = building_marker(to, &item.key());
                clear_half_built(&versions, &target, &marker)?;
                start_building(&marker)?;
                let installed = backend.install_runtime(to, &item.name, progress);
                finish_building(&marker, &target, installed.is_ok());
                installed?;
            }
            // Also on a resume: an earlier run may have stopped while copying them.
            let old =
                resolve_versions_dir(from, &load_config(from).unwrap_or_default()).join(&item.name);
            let python = venv_python(&old).unwrap_or_else(|| old.join("python.exe"));
            let copied = if python.exists() {
                backend.carry_packages(&python, to, &item.name, progress)
            } else {
                Err(format!("{} has no interpreter to ask", old.display()))
            };
            match copied {
                Ok(()) => {
                    journal.set(&packages_key(&item.name), Status::Done, String::new());
                    Ok(String::new())
                }
                Err(error) => {
                    let note = format!(
                        "the packages added to {} were not copied ({error}); the old runtime is kept",
                        item.name
                    );
                    progress(&format!("  {note}"));
                    journal.notes.push(note.clone());
                    Ok(note)
                }
            }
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
            let venvs = to.join("venvs");
            let marker = building_marker(to, &item.key());
            let destination = venvs.join(runtime).join(name);
            clear_half_built(&venvs, &destination, &marker)?;
            start_building(&marker)?;
            let outcome = backend.rebuild_venv(&python, to, runtime, name, progress);
            finish_building(&marker, &destination, outcome.is_ok());
            outcome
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
    if journal.cleaned {
        return Err(format!(
            "`--cleanup` already removed what was moved from {}, so it cannot be restored; the runtimes and environments are in {}",
            journal.backup.display(),
            journal.to.display()
        ));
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
    // Nothing is waiting any more.
    journal
        .notes
        .retain(|note| !note.starts_with(DEFERRED_NOTE));
    journal.phase = Phase::RolledBack;
    journal.save()?;
    Ok(journal)
}

/// Reclaim the space of the old root's backup once the new one has proven itself.
///
/// Only what the new root demonstrably replaces is deleted: the programs, shims and downloads,
/// and each runtime and environment that was moved and is there. Skipped items, settings, hooks,
/// plugins and any file of the person's own stay in the backup.
pub fn cleanup(to: &Path, progress: &mut dyn FnMut(&str)) -> Result<Journal, String> {
    let mut journal = Journal::load(to)
        .ok_or_else(|| format!("no migration record found in {}", to.display()))?;
    if journal.phase != Phase::Complete {
        return Err(format!(
            "the migration is not finished (it is {:?}); there is nothing to clean up yet",
            journal.phase
        ));
    }
    let backup = journal.backup.clone();
    if !backup.exists() {
        return Ok(journal);
    }
    // The record is a file on disk: trust only the backup folder a migration makes.
    if backup != backup_path(&journal.from)
        || is_link(&backup)
        || same_dir(&backup, to)
        || removal::holds_home(&backup)
    {
        return Err(format!(
            "{} is not the backup this migration made, so nothing was deleted",
            backup.display()
        ));
    }

    let layout = InstallLayout::new(&backup);
    let mut items = program_items(&layout);
    items.extend(
        data_items(&layout)
            .into_iter()
            .filter(|item| replaced_in(&journal, &backup, to, item)),
    );
    progress(&format!("removing what moved from {}", backup.display()));
    // Recorded first: a half-cleaned backup is not something to roll back to either.
    journal.cleaned = true;
    journal.save()?;
    for item in &items {
        item.remove()
            .map_err(|error| format!("cannot remove {}: {error}", item.path().display()))?;
    }
    prune_empty(&layout);
    if backup.exists() {
        journal.notes.push(format!(
            "{} still holds files that were not moved (skipped items, settings, hooks, or your own files); delete it yourself once you have what you need",
            backup.display()
        ));
    }
    Ok(journal)
}

/// Whether the new root has its own copy of this item of the backup, or it can be fetched again.
fn replaced_in(journal: &Journal, backup: &Path, to: &Path, item: &OwnedItem) -> bool {
    let OwnedItem::Tree { path, .. } = item else {
        return false;
    };
    let Ok(relative) = path.strip_prefix(backup) else {
        return false;
    };
    let parts: Vec<String> = relative
        .iter()
        .map(|part| part.to_string_lossy().into_owned())
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    match parts.as_slice() {
        ["cache", _] => true,
        ["venvs", runtime, name] => {
            let moved = to.join("venvs").join(runtime).join(name);
            journal.status(&format!("venv:{runtime}/envs/{name}")) == Status::Done
                && removal::is_venv(&moved)
                && !same_dir(path, &moved)
                && removal::venv_blocker(path).is_none()
                && has_every_package(path, &moved)
        }
        [.., name] if name.starts_with(".building-") || name.starts_with(".installing-") => true,
        [.., name] => {
            let config = load_config(to).unwrap_or_default();
            let moved = resolve_versions_dir(to, &config).join(name);
            journal.status(&format!("runtime:{name}")) == Status::Done
                && journal.status(&packages_key(name)) == Status::Done
                && !removal::has_nested_envs(path)
                && removal::has_receipt(&moved)
                && !same_dir(path, &moved)
                && has_every_package(path, &moved)
        }
        [] => false,
    }
}

/// Whether every package installed under `old` is installed under `new` as well. The shell may
/// have stayed on the old root for a while, so this is asked at the time of deleting.
fn has_every_package(old: &Path, new: &Path) -> bool {
    installed_packages(old).is_subset(&installed_packages(new))
}

/// The names of the distributions in the `site-packages` of the Python at `prefix`.
fn installed_packages(prefix: &Path) -> std::collections::BTreeSet<String> {
    let entries = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten();
    let mut folders = vec![
        prefix.join("Lib").join("site-packages"),
        // PyPy 2.7 and 3.7 on Linux and macOS.
        prefix.join("site-packages"),
    ];
    for lib in ["lib", "lib64"] {
        folders.extend(entries(prefix.join(lib)).map(|entry| entry.path().join("site-packages")));
    }
    folders
        .into_iter()
        .flat_map(entries)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let stem = name
                .strip_suffix(".dist-info")
                .or_else(|| name.strip_suffix(".egg-info"))?;
            let package = stem.split('-').next()?.to_ascii_lowercase();
            Some(package.replace(['_', '.'], "-"))
        })
        // What a new environment brings by itself, or no longer does.
        .filter(|name| !["pip", "setuptools", "wheel", "distribute"].contains(&name.as_str()))
        .collect()
}

/// Copy a file or a directory tree, keeping symlinks as links.
fn copy_entry(from: &Path, to: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(from)
        .map_err(|error| format!("cannot read {}: {error}", from.display()))?;
    // Copying a file onto itself empties it, and writing to a link changes what it points at.
    if to.exists() && same_dir(from, to) {
        return Ok(());
    }
    if is_link(to) {
        removal::remove_link(to)
            .map_err(|error| format!("cannot replace the link {}: {error}", to.display()))?;
    }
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

/// Whether two paths are the same folder, however they are spelled.
pub(super) fn same_dir(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => left == right,
    }
}

#[cfg(unix)]
fn make_dir_link(link: &Path, target: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// A junction needs no special privilege, unlike a symlink.
#[cfg(windows)]
fn make_dir_link(link: &Path, target: &Path) -> std::io::Result<()> {
    // Captured: `mklink` prints a line that would otherwise land in the middle of `--json` output.
    let output = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "mklink /J exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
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
