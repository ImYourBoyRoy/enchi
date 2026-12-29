// ./crates/enchi-core/src/migrate/mod.rs
//! `enchi migrate`: bring an older setup into Enchi. A pyenv-native root (`~/.pyenv`) is moved to
//! `~/.enchi`, described here; another project's pyenv is imported without changing it (see
//! `import.rs`).
//!
//! Opt-in and never automatic. It plans first and changes nothing until `--apply`. Runtimes are
//! installed again in the new root (a source build bakes its install path into itself), managed
//! venvs are rebuilt from a snapshot of their packages and verified with `pip check`, settings and
//! the download cache are copied, and the shell profile and shims are rewired last. Every step is
//! journaled in the new root, so a crash resumes. The old root is never deleted: it is moved to
//! `<root>.pre-enchi` and the old path becomes a link to the new root, so scripts, editors and
//! services that hard-code the old path keep working. `--rollback` undoes it; `--cleanup` removes
//! the backup once you are happy.
//!
//! Anything that cannot be reproduced (a venv with a CUDA build of torch from another index, an
//! editable install, a classic pyenv checkout) is left where it is and reported, and then the old
//! root is not moved away.

mod engine;
mod import;
mod journal;
mod plan;
mod system;

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::command::CommandReport;
use crate::context::AppContext;
use crate::installer::{home_dir, package_source_for};
use crate::pyenv::{self, PyenvInstall};

pub use engine::{ApplyOptions, Backend, apply, cleanup, rollback};
pub use journal::{ItemState, Journal, Phase};
pub use plan::{Action, MigrationKind, MigrationPlan, PlanOptions, human_bytes};
pub use system::SystemBackend;

/// What to do. The default is to show the plan.
#[derive(Debug, Clone, Default)]
pub struct MigrateOptions {
    /// Where to bring things from. Default: the current pyenv-native root, else a pyenv found on
    /// this machine.
    pub from: Option<PathBuf>,
    /// New root for a move. Default: `~/.enchi`.
    pub to: Option<PathBuf>,
    pub apply: bool,
    pub rollback: bool,
    pub cleanup: bool,
    pub no_compat_link: bool,
    pub no_cache: bool,
    pub skip: Vec<String>,
    pub json: bool,
}

/// The default destination.
pub fn default_new_root() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".enchi"))
}

/// Where this machine stands with `enchi migrate`: whether to offer it, and what an earlier
/// attempt left behind. Read-only; the doctor hint and the GUI banner both come from here.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MigrationStatus {
    /// There is something to bring across.
    pub offer: bool,
    pub kind: MigrationKind,
    pub from: PathBuf,
    pub to: PathBuf,
    /// The record of an earlier attempt for this root, if any.
    pub record: Option<MigrationRecord>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MigrationRecord {
    pub phase: Phase,
    pub from: PathBuf,
    pub to: PathBuf,
    pub backup: PathBuf,
    pub backup_exists: bool,
    pub failures: Vec<RecordFailure>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RecordFailure {
    pub item: String,
    pub message: String,
}

impl MigrationRecord {
    /// Started and not finished: another `--apply` continues it, `--rollback` undoes it.
    pub fn unfinished(&self) -> bool {
        matches!(
            self.phase,
            Phase::Running | Phase::NeedsAttention | Phase::Rewired
        )
    }
}

/// Which of the two migrations applies here.
enum Source {
    /// Move `ctx.root`, a pyenv-native install.
    Move,
    /// Import into `ctx.root` from another folder.
    Import(PyenvInstall),
    /// A move into `ctx.root` with only the last step left: Windows cannot rename the folder the
    /// program runs from, so the program in the new root finishes it.
    Finish(Box<Journal>),
}

/// The move into `root` that only still has to set the old folder aside. An import is never in this
/// phase.
fn unfinished_move(root: &Path) -> Option<Journal> {
    Journal::load(root).filter(|journal| {
        journal.phase == Phase::Rewired
            && journal.from != journal.to
            && engine::same_dir(&journal.to, root)
            && journal.from.is_dir()
            && !is_link(&journal.from)
    })
}

fn is_link(path: &Path) -> bool {
    engine::is_link(path)
}

/// The folder a pyenv-native install used, when Enchi now runs from somewhere else and the old
/// data is still there (for example after a second, fresh install).
fn left_behind_root(current: &Path, home: Option<&Path>) -> Option<PyenvInstall> {
    let previous = home?.join(pyenv::DEFAULT_ROOT_DIR);
    if previous == current || is_link(&previous) || !pyenv::is_enchi_root(&previous) {
        return None;
    }
    pyenv::read(&previous)
}

/// Where to look for other installs. Tests pass their own, so they never see this computer's.
pub(crate) struct Machine {
    pub home: Option<PathBuf>,
    /// The value of `PYENV_ROOT`, which may name the pyenv to import from.
    pub pyenv_root: Option<std::ffi::OsString>,
}

impl Machine {
    pub(crate) fn current() -> Self {
        Self {
            home: home_dir(),
            pyenv_root: std::env::var_os(pyenv::ROOT_ENV),
        }
    }
}

fn source(ctx: &AppContext, options: &MigrateOptions) -> Result<Source, String> {
    source_on(ctx, options, &Machine::current())
}

fn source_on(
    ctx: &AppContext,
    options: &MigrateOptions,
    machine: &Machine,
) -> Result<Source, String> {
    // Before looking for other installs: the old folder of a move in progress looks like one.
    if let Some(journal) = unfinished_move(&ctx.root).filter(|journal| {
        options
            .from
            .as_ref()
            .is_none_or(|from| *from == journal.from)
            && options.to.as_ref().is_none_or(|to| *to == journal.to)
    }) {
        return Ok(Source::Finish(Box::new(journal)));
    }
    if let Some(from) = &options.from {
        if *from == ctx.root {
            return Ok(Source::Move);
        }
        return pyenv::read(from)
            .map(Source::Import)
            .ok_or_else(|| format!("there is no pyenv with Pythons in it at {}", from.display()));
    }
    let previous_name = ctx
        .root
        .file_name()
        .is_some_and(|name| name == pyenv::DEFAULT_ROOT_DIR);
    if options.to.is_some() || (previous_name && pyenv::is_enchi_root(&ctx.root)) {
        return Ok(Source::Move);
    }
    let home = machine.home.as_deref();
    left_behind_root(&ctx.root, home)
        .or_else(|| pyenv::detect(&ctx.root, home, machine.pyenv_root.clone()))
        .map(Source::Import)
        .ok_or_else(|| {
            "nothing to migrate: no pyenv or pyenv-native install was found (pass --from <dir> if yours is elsewhere)".to_string()
        })
}

/// Work out the status for `ctx.root`; `to` is where a move would go.
pub fn migration_status(ctx: &AppContext, to: &Path) -> MigrationStatus {
    migration_status_on(ctx, to, &Machine::current())
}

pub(crate) fn migration_status_on(
    ctx: &AppContext,
    to: &Path,
    machine: &Machine,
) -> MigrationStatus {
    let record = Journal::load(to)
        .filter(|journal| journal.from == ctx.root || journal.to == ctx.root)
        .map(|journal| MigrationRecord {
            phase: journal.phase,
            backup_exists: journal.backup.exists(),
            failures: journal
                .failures()
                .into_iter()
                .map(|(key, state)| RecordFailure {
                    item: key.clone(),
                    message: state.message.clone(),
                })
                .collect(),
            notes: journal.notes.clone(),
            from: journal.from,
            to: journal.to,
            backup: journal.backup,
        });
    match source_on(ctx, &MigrateOptions::default(), machine) {
        Ok(Source::Import(found)) => {
            let waiting = found
                .runtimes
                .iter()
                .any(|name| !ctx.versions_dir().join(name).is_dir())
                || found.venvs.iter().any(|venv| {
                    !ctx.root
                        .join("venvs")
                        .join(&venv.runtime)
                        .join(&venv.name)
                        .is_dir()
                });
            MigrationStatus {
                offer: waiting,
                kind: MigrationKind::Import,
                from: found.root,
                to: ctx.root.clone(),
                record,
            }
        }
        Ok(Source::Finish(journal)) => MigrationStatus {
            offer: false,
            kind: MigrationKind::Move,
            from: journal.from,
            to: journal.to,
            record,
        },
        other => MigrationStatus {
            offer: other.is_ok() && ctx.root.is_dir() && !is_link(&ctx.root) && !to.exists(),
            kind: MigrationKind::Move,
            from: ctx.root.clone(),
            to: to.to_path_buf(),
            record,
        },
    }
}

pub fn plan_migration(
    ctx: &AppContext,
    options: &MigrateOptions,
    backend: &dyn Backend,
) -> Result<MigrationPlan, String> {
    match source(ctx, options)? {
        Source::Import(found) => {
            return Ok(import::plan_import(
                &found,
                &ctx.root,
                &options.skip,
                backend,
            ));
        }
        Source::Finish(journal) => {
            return Ok(plan::plan_last_step(
                &journal.from,
                &journal.to,
                journal.compat_link && !options.no_compat_link,
            ));
        }
        Source::Move => {}
    }
    let to = destination(options)?;
    let resuming = Journal::load(&to).is_some_and(|journal| journal.from == ctx.root);
    Ok(plan::plan(
        &ctx.root,
        &to,
        &plan_options(ctx, options, resuming),
        &|python| backend.inspect_venv(python),
    ))
}

fn destination(options: &MigrateOptions) -> Result<PathBuf, String> {
    options
        .to
        .clone()
        .or_else(default_new_root)
        .ok_or_else(|| "cannot work out the new root; pass --to <dir>".to_string())
}

fn plan_options(ctx: &AppContext, options: &MigrateOptions, resuming: bool) -> PlanOptions {
    PlanOptions {
        compat_link: !options.no_compat_link,
        keep_cache: !options.no_cache,
        skip: options.skip.clone(),
        package_managed: package_source_for(&ctx.exe_path),
        resuming,
    }
}

/// The `enchi migrate` command.
pub fn cmd_migrate(
    ctx: &AppContext,
    options: &MigrateOptions,
    on_progress: &mut dyn FnMut(&str),
) -> CommandReport {
    let source_dir = ctx.exe_path.parent().map(Path::to_path_buf);
    let mut backend = SystemBackend::new(ctx, source_dir);
    cmd_migrate_with(ctx, options, &mut backend, on_progress)
}

pub(crate) fn cmd_migrate_with(
    ctx: &AppContext,
    options: &MigrateOptions,
    backend: &mut dyn Backend,
    on_progress: &mut dyn FnMut(&str),
) -> CommandReport {
    let to = match destination(options) {
        Ok(to) => to,
        Err(error) => return CommandReport::failure(vec![format!("enchi: {error}")], 1),
    };

    if options.rollback || options.cleanup {
        // The journal is in the new root. After a finished migration the old path is a link to it,
        // so the context's root may already be the new root; otherwise `--to` (or the default)
        // names it.
        let candidates = [
            to.clone(),
            ctx.root.canonicalize().unwrap_or_else(|_| ctx.root.clone()),
        ];
        let Some(journal_root) = candidates
            .iter()
            .find(|root| Journal::load(root).is_some())
            .cloned()
        else {
            return CommandReport::failure(
                vec![format!(
                    "enchi: no migration record found in {} or {}; pass --to <new root>",
                    candidates[0].display(),
                    candidates[1].display()
                )],
                1,
            );
        };
        let from = Journal::load(&journal_root)
            .map(|journal| journal.from)
            .unwrap_or_else(|| ctx.root.clone());
        let result = if options.rollback {
            rollback(&from, &journal_root, backend, on_progress)
        } else {
            cleanup(&journal_root, on_progress)
        };
        return match result {
            Ok(journal) => {
                let summary = if options.rollback {
                    "rolled back"
                } else if journal.backup.exists() {
                    "what was moved is removed from the backup; the rest is kept"
                } else {
                    "backup removed"
                };
                report_journal(&journal, options.json, summary)
            }
            Err(error) => CommandReport::failure(vec![format!("enchi: {error}")], 1),
        };
    }

    if !options.apply {
        return match plan_migration(ctx, options, backend) {
            Ok(plan) => render_plan(&plan, options.json),
            Err(error) => CommandReport::failure(vec![format!("enchi: {error}")], 1),
        };
    }

    match source(ctx, options) {
        Ok(Source::Move) => {}
        Ok(Source::Finish(mut journal)) => {
            let from = journal.from.clone();
            journal.compat_link &= !options.no_compat_link;
            let defer = cfg!(windows) && ctx.exe_path.starts_with(&from);
            return match engine::finish_link(&from, &mut journal, defer, on_progress) {
                Ok(()) => {
                    let summary = if journal.phase == Phase::Complete {
                        "migration complete"
                    } else {
                        "one step is left (see the notes)"
                    };
                    report_journal(&journal, options.json, summary)
                }
                Err(error) => CommandReport::failure(vec![format!("enchi: {error}")], 1),
            };
        }
        Ok(Source::Import(found)) => {
            return match import::apply_import(
                &found,
                &ctx.root,
                &options.skip,
                backend,
                on_progress,
            ) {
                Ok(journal) => {
                    let summary = if journal.phase == Phase::Complete {
                        "import complete; pyenv was not changed"
                    } else {
                        "some items failed. Fix them and run `enchi migrate --apply` again"
                    };
                    let mut report = report_journal(&journal, options.json, summary);
                    if journal.phase == Phase::NeedsAttention {
                        report.exit_code = 1;
                    }
                    report
                }
                Err(error) => CommandReport::failure(vec![format!("enchi: {error}")], 1),
            };
        }
        Err(error) => return CommandReport::failure(vec![format!("enchi: {error}")], 1),
    }

    let running_from_old_root = ctx.exe_path.starts_with(&ctx.root);
    let apply_options = ApplyOptions {
        plan: plan_options(ctx, options, false),
    };
    match apply(
        &ctx.root,
        &to,
        &apply_options,
        backend,
        running_from_old_root,
        on_progress,
    ) {
        Ok(journal) => {
            let summary = match journal.phase {
                Phase::Complete => "migration complete",
                Phase::Rewired => "everything moved; one step is left (see the notes)",
                Phase::NeedsAttention => {
                    "some items need attention; nothing was changed in the old root or the shell profile. Fix them and run `enchi migrate --apply` again to continue"
                }
                _ => "stopped",
            };
            let mut report = report_journal(&journal, options.json, summary);
            if journal.phase == Phase::NeedsAttention {
                report.exit_code = 1;
            }
            report
        }
        Err(error) => CommandReport::failure(
            error.lines().map(|line| format!("enchi: {line}")).collect(),
            1,
        ),
    }
}

#[derive(Serialize)]
struct JournalReport<'a> {
    summary: &'a str,
    phase: Phase,
    from: &'a Path,
    to: &'a Path,
    backup: &'a Path,
    failures: Vec<(&'a String, &'a ItemState)>,
    notes: &'a [String],
}

fn report_journal(journal: &Journal, json: bool, summary: &str) -> CommandReport {
    if json {
        let report = JournalReport {
            summary,
            phase: journal.phase,
            from: &journal.from,
            to: &journal.to,
            backup: &journal.backup,
            failures: journal.failures(),
            notes: &journal.notes,
        };
        return json_report(&report);
    }
    let mut lines = vec![format!("{summary}.")];
    for (key, state) in journal.failures() {
        lines.push(format!("  failed {key}: {}", state.message));
    }
    for note in &journal.notes {
        lines.push(format!("  note: {note}"));
    }
    match journal.phase {
        Phase::Complete => {
            lines.push(format!("The new root is {}.", journal.to.display()));
            if journal.backup.exists() {
                lines.push(format!(
                    "The old root is kept at {}; `enchi migrate --cleanup` removes it, `enchi migrate --rollback` brings it back.",
                    journal.backup.display()
                ));
            }
            lines.push("Open a new terminal: running shells still hold the old paths.".to_string());
        }
        Phase::RolledBack => lines.push(format!(
            "The new root {} was left in place; delete it when you no longer want it.",
            journal.to.display()
        )),
        _ => {}
    }
    CommandReport::success(lines)
}

fn json_report<T: Serialize>(value: &T) -> CommandReport {
    match serde_json::to_string_pretty(value) {
        Ok(text) => CommandReport::success(text.lines().map(str::to_string).collect()),
        Err(error) => CommandReport::failure(vec![format!("enchi: {error}")], 1),
    }
}

fn render_plan(plan: &MigrationPlan, json: bool) -> CommandReport {
    if json {
        let mut report = json_report(plan);
        if !plan.can_start() {
            report.exit_code = 1;
        }
        return report;
    }
    let title = match plan.kind {
        MigrationKind::Move => "Move",
        MigrationKind::Import => "Import",
    };
    let mut lines = vec![
        format!("{title} {} -> {}", plan.from.display(), plan.to.display()),
        String::new(),
    ];
    if plan.finishing {
        lines.push(if plan.compat_link {
            "Everything has moved. One step is left: the old folder is kept as a backup and its path becomes a link to the new root.".to_string()
        } else {
            "Everything has moved. The old folder stays where it is.".to_string()
        });
        lines.push(
            "Nothing was changed. Run `enchi migrate --apply` to finish, or `--rollback` to undo."
                .to_string(),
        );
        return CommandReport::success(lines);
    }
    let width = plan
        .items
        .iter()
        .map(|item| item.name.len())
        .max()
        .unwrap_or(0);
    for item in &plan.items {
        let action = match item.action {
            Action::Install => "install",
            Action::Reinstall => "reinstall",
            Action::Rebuild => "rebuild",
            Action::Copy => "copy",
            Action::Leave => "leave",
        };
        lines.push(format!(
            "  {action:<9} {:<width$}  {}",
            item.name, item.reason
        ));
    }
    if plan.items.is_empty() {
        lines.push("  (nothing found to migrate)".to_string());
    }
    if let Some(free) = plan.bytes_free {
        lines.push(String::new());
        lines.push(format!(
            "Space: about {} needed, {} free.",
            human_bytes(plan.bytes_needed),
            human_bytes(free)
        ));
    }
    for warning in &plan.warnings {
        lines.push(format!("warning: {warning}"));
    }
    if !plan.blockers.is_empty() {
        lines.push(String::new());
        for blocker in &plan.blockers {
            lines.push(format!("cannot start: {blocker}"));
        }
        return CommandReport {
            stdout: lines,
            stderr: Vec::new(),
            exit_code: 1,
        };
    }
    lines.push(String::new());
    let nothing_to_import = plan.kind == MigrationKind::Import
        && plan.items.iter().all(|item| item.action == Action::Leave);
    lines.push(if nothing_to_import {
        "Nothing to import. pyenv and its folder are only read.".to_string()
    } else if plan.kind == MigrationKind::Import {
        "Nothing was changed. Run `enchi migrate --apply` to do this. pyenv and its folder are only read.".to_string()
    } else if plan.compat_link {
        "Nothing was changed. Run `enchi migrate --apply` to do this. The old root is kept as a backup and the old path becomes a link to the new root.".to_string()
    } else {
        "Nothing was changed. Run `enchi migrate --apply` to do this. The old root stays where it is.".to_string()
    });
    CommandReport::success(lines)
}

#[cfg(test)]
mod tests;
