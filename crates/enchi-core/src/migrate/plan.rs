// ./crates/enchi-core/src/migrate/plan.rs
//! What `enchi migrate` would do: classify everything under the old root and say why.
//!
//! Planning only reads. The one exception is asking the backend to look inside each managed venv
//! for packages a rebuild could not reproduce.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{load_config, resolve_cache_dir, resolve_versions_dir};
use crate::venv::VenvPackages;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Binaries,
    Runtime,
    Venv,
    Config,
    Hooks,
    Plugins,
    Cache,
    /// Something Enchi did not create, or that cannot move.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Install Enchi's own programs into the new root.
    Install,
    /// Install the runtime again in the new root. Source builds bake their install path into the
    /// build, so a runtime is not moved.
    Reinstall,
    /// Build the venv again from a snapshot of its packages, then verify it.
    Rebuild,
    Copy,
    /// Stays in the old root.
    Leave,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub kind: ItemKind,
    pub name: String,
    pub action: Action,
    pub reason: String,
}

impl PlanItem {
    /// Key used in the journal.
    pub fn key(&self) -> String {
        format!("{}:{}", kind_name(self.kind), self.name)
    }
}

pub fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Binaries => "binaries",
        ItemKind::Runtime => "runtime",
        ItemKind::Venv => "venv",
        ItemKind::Config => "config",
        ItemKind::Hooks => "hooks",
        ItemKind::Plugins => "plugins",
        ItemKind::Cache => "cache",
        ItemKind::Other => "other",
    }
}

/// What happens to the source folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationKind {
    /// A pyenv-native root moves to Enchi's folder.
    Move,
    /// Another pyenv is read, and its runtimes and environments are made again in Enchi.
    Import,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MigrationPlan {
    pub kind: MigrationKind,
    pub from: PathBuf,
    pub to: PathBuf,
    pub items: Vec<PlanItem>,
    pub warnings: Vec<String>,
    /// Reasons the migration cannot start. Empty means it can.
    pub blockers: Vec<String>,
    pub bytes_needed: u64,
    pub bytes_free: Option<u64>,
    /// Leave `from` as a link to `to` once everything has moved.
    pub compat_link: bool,
    /// Everything has moved and only the old folder is left to set aside.
    pub finishing: bool,
}

impl MigrationPlan {
    pub fn can_start(&self) -> bool {
        self.blockers.is_empty()
    }

    /// Whether anything stays behind in the old root on purpose (`--skip`, anything that cannot be
    /// rebuilt), which means the old root must not be moved away.
    pub fn leaves_items_behind(&self) -> bool {
        self.items.iter().any(|item| {
            item.action == Action::Leave && matches!(item.kind, ItemKind::Runtime | ItemKind::Venv)
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct PlanOptions {
    pub compat_link: bool,
    pub keep_cache: bool,
    /// Runtimes and venvs (`3.14.10`, `3.14.10/envs/api`) to leave in the old root.
    pub skip: Vec<String>,
    /// The package format when this program was installed by a system package manager.
    pub package_managed: Option<String>,
    /// A journal for this exact move already exists, so a non-empty destination is expected.
    pub resuming: bool,
}

/// The plan for a move that has only its last step left.
pub(super) fn plan_last_step(from: &Path, to: &Path, compat_link: bool) -> MigrationPlan {
    MigrationPlan {
        kind: MigrationKind::Move,
        from: from.to_path_buf(),
        to: to.to_path_buf(),
        items: Vec::new(),
        warnings: Vec::new(),
        blockers: Vec::new(),
        bytes_needed: 0,
        bytes_free: None,
        compat_link,
        finishing: true,
    }
}

pub(super) fn plan(
    from: &Path,
    to: &Path,
    options: &PlanOptions,
    inspect_venv: &dyn Fn(&Path) -> Result<VenvPackages, String>,
) -> MigrationPlan {
    let mut plan = MigrationPlan {
        kind: MigrationKind::Move,
        from: from.to_path_buf(),
        to: to.to_path_buf(),
        items: Vec::new(),
        warnings: Vec::new(),
        blockers: Vec::new(),
        bytes_needed: 0,
        bytes_free: None,
        compat_link: options.compat_link,
        finishing: false,
    };

    if let Some(source) = &options.package_managed {
        plan.blockers.push(format!(
            "this Enchi was installed by a system package manager ({source}); its program files are not in the root. Move only the data by setting ENCHI_ROOT to a new directory and reinstalling your runtimes there"
        ));
    }
    if super::engine::is_link(from) {
        plan.blockers.push(format!(
            "{} is already a link (to {}); nothing to migrate",
            from.display(),
            fs::read_link(from)
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        ));
    } else if !from.is_dir() {
        plan.blockers
            .push(format!("the old root {} does not exist", from.display()));
    }
    if same_path(from, to) {
        plan.blockers
            .push("the old and new roots are the same directory".to_string());
    } else if to.starts_with(from) || from.starts_with(to) {
        plan.blockers.push(format!(
            "{} and {} are nested inside each other",
            from.display(),
            to.display()
        ));
    }
    if to.exists() && !options.resuming && !dir_is_empty(to) {
        plan.blockers.push(format!(
            "the new root {} already exists and is not empty; remove it (after a rollback it is left for you to delete) or choose another folder with --to",
            to.display()
        ));
    }
    if !plan.blockers.is_empty() {
        return plan;
    }

    // Where this root really keeps its runtimes and downloads. A relative setting moves with the
    // root; one that points outside it would end up shared by the old and the new install.
    let config = match load_config(from) {
        Ok(config) => config,
        Err(error) => {
            plan.blockers
                .push(format!("cannot read the settings in the old root: {error}"));
            return plan;
        }
    };
    let versions_dir = resolve_versions_dir(from, &config);
    let cache_dir = resolve_cache_dir(from, &config);
    for (setting, configured, resolved) in [
        (
            "storage.versions_dir",
            config.storage.versions_dir.is_some(),
            &versions_dir,
        ),
        (
            "storage.cache_dir",
            config.storage.cache_dir.is_some(),
            &cache_dir,
        ),
    ] {
        // `starts_with` compares spellings, so `..` has to be ruled out first.
        let climbs = resolved
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir));
        // A fixed path is copied as it is into the new settings, even one inside the old root.
        let fixed = match setting {
            "storage.versions_dir" => config.storage.versions_dir.as_ref(),
            _ => config.storage.cache_dir.as_ref(),
        }
        .is_some_and(|path| path.is_absolute());
        if configured && (fixed || climbs || !resolved.starts_with(from)) {
            plan.blockers.push(format!(
                "config.toml sets {setting} to {}. A fixed or outside folder is not moved, so the old and the new install would share it. Remove the setting (or make it a folder relative to the root) and run this again",
                resolved.display()
            ));
        }
    }
    if !plan.blockers.is_empty() {
        return plan;
    }
    let versions_name = relative_name(from, &versions_dir, "versions");
    let cache_name = relative_name(from, &cache_dir, "cache");

    let classic = from.join("libexec").is_dir() || from.join(".git").is_dir();
    let skipped = |name: &str| options.skip.iter().any(|wanted| wanted.trim() == name);
    let mut runtimes_moving: Vec<String> = Vec::new();

    // Enchi's own programs, then the small things that simply move.
    if from.join("bin").is_dir() {
        add(
            &mut plan,
            ItemKind::Binaries,
            "bin",
            Action::Install,
            "Enchi's programs are installed fresh into the new root".to_string(),
        );
    }
    if from.join("config.toml").is_file() {
        add(
            &mut plan,
            ItemKind::Config,
            "config.toml",
            Action::Copy,
            "settings move with you".to_string(),
        );
    }
    // Hooks are copied to `enchi.d`, whichever name they are under now.
    for (dir, kind) in [
        ("enchi.d", ItemKind::Hooks),
        ("pyenv.d", ItemKind::Hooks),
        ("plugins", ItemKind::Plugins),
    ] {
        if from.join(dir).is_dir() {
            if classic {
                add(
                    &mut plan,
                    kind,
                    dir,
                    Action::Leave,
                    "part of a classic pyenv checkout; Enchi has native replacements".to_string(),
                );
            } else {
                add(
                    &mut plan,
                    kind,
                    dir,
                    Action::Copy,
                    "yours, so it moves".to_string(),
                );
            }
        }
    }
    if cache_dir.is_dir() {
        if options.keep_cache {
            add(
                &mut plan,
                ItemKind::Cache,
                &cache_name,
                Action::Copy,
                "downloaded sources and metadata, so reinstalling is faster".to_string(),
            );
            plan.bytes_needed += dir_size(&cache_dir);
        } else {
            add(
                &mut plan,
                ItemKind::Cache,
                &cache_name,
                Action::Leave,
                "dropped (--no-cache); it is rebuilt on demand".to_string(),
            );
        }
    }

    // Runtimes.
    let mut entries: Vec<PathBuf> = fs::read_dir(&versions_dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    for path in entries {
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        // A leading dot marks an install's working folders and set-aside copies.
        if name.starts_with('.') {
            add(
                &mut plan,
                ItemKind::Runtime,
                &name,
                Action::Leave,
                "left over from an interrupted install".to_string(),
            );
            continue;
        }
        if super::engine::is_link(&path) {
            add(
                &mut plan,
                ItemKind::Other,
                &format!("{versions_name}/{name}"),
                Action::Leave,
                format!(
                    "an alias to {}; recreate it with `enchi venv` if you still need it",
                    fs::read_link(&path)
                        .map(|t| t.display().to_string())
                        .unwrap_or_default()
                ),
            );
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        if !looks_like_runtime(&path) {
            add(
                &mut plan,
                ItemKind::Other,
                &format!("{versions_name}/{name}"),
                Action::Leave,
                "not a runtime Enchi recognises".to_string(),
            );
            continue;
        }
        if skipped(&name) {
            add(
                &mut plan,
                ItemKind::Runtime,
                &name,
                Action::Leave,
                "skipped (--skip)".to_string(),
            );
            continue;
        }
        plan.bytes_needed += dir_size(&path);
        runtimes_moving.push(name.clone());
        add(
            &mut plan,
            ItemKind::Runtime,
            &name,
            Action::Reinstall,
            "installed again in the new root; a source build bakes its install path into itself, so it cannot be moved".to_string(),
        );
        // Classic pyenv-virtualenv environments live inside the runtime.
        let envs = path.join("envs");
        let mut classic_envs: Vec<String> = fs::read_dir(&envs)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().join("pyvenv.cfg").is_file())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .collect();
        classic_envs.sort();
        for env in classic_envs {
            add(
                &mut plan,
                ItemKind::Other,
                &format!("{versions_name}/{name}/envs/{env}"),
                Action::Leave,
                "a classic pyenv-virtualenv environment, which Enchi does not manage; adopt it by copying it to venvs/<runtime>/<name> and running `enchi venv upgrade`".to_string(),
            );
        }
    }

    // Managed venvs.
    let venvs_dir = from.join("venvs");
    let mut venv_paths: Vec<(String, String, PathBuf)> = Vec::new();
    for runtime_dir in sorted_dirs(&venvs_dir) {
        let runtime = file_name(&runtime_dir);
        for venv in sorted_dirs(&runtime_dir) {
            venv_paths.push((runtime.clone(), file_name(&venv), venv));
        }
    }
    for (runtime, name, path) in venv_paths {
        let spec = format!("{runtime}/envs/{name}");
        if name.starts_with(".replaced-") {
            add(
                &mut plan,
                ItemKind::Venv,
                &spec,
                Action::Leave,
                "left over from an interrupted replacement".to_string(),
            );
            continue;
        }
        if skipped(&spec) || skipped(&name) {
            add(
                &mut plan,
                ItemKind::Venv,
                &spec,
                Action::Leave,
                "skipped (--skip)".to_string(),
            );
            continue;
        }
        if !runtimes_moving.contains(&runtime) {
            add(
                &mut plan,
                ItemKind::Venv,
                &spec,
                Action::Leave,
                format!("its runtime {runtime} is not being migrated"),
            );
            continue;
        }
        let Some(python) = venv_python(&path) else {
            add(
                &mut plan,
                ItemKind::Venv,
                &spec,
                Action::Leave,
                "has no usable interpreter".to_string(),
            );
            continue;
        };
        match inspect_venv(&python) {
            Ok(packages) if packages.unreproducible.is_empty() => {
                plan.bytes_needed += dir_size(&path);
                add(
                    &mut plan,
                    ItemKind::Venv,
                    &spec,
                    Action::Rebuild,
                    format!(
                        "rebuilt from a snapshot of its {} packages and verified with `pip check`; a venv cannot be moved because its scripts hold absolute paths",
                        packages.count
                    ),
                );
            }
            Ok(packages) => add(
                &mut plan,
                ItemKind::Venv,
                &spec,
                Action::Leave,
                format!(
                    "cannot be reproduced automatically: {}",
                    packages.unreproducible.join("; ")
                ),
            ),
            Err(error) => add(
                &mut plan,
                ItemKind::Venv,
                &spec,
                Action::Leave,
                format!("its packages could not be read ({error})"),
            ),
        }
    }

    // A classic checkout and anything else we did not make stays where it is.
    if classic {
        add(
            &mut plan,
            ItemKind::Other,
            "classic pyenv checkout",
            Action::Leave,
            "a git clone of classic pyenv (libexec, .git, ...) is not Enchi's, so it stays in the old root".to_string(),
        );
    }
    let first_component = |name: &str| name.split('/').next().unwrap_or(name).to_string();
    let known: Vec<String> = [
        "bin",
        "shims",
        "config.toml",
        "version",
        "venvs",
        "enchi.d",
        "pyenv.d",
        "plugins",
        "logs",
        ".migration",
        ".git",
        "libexec",
    ]
    .iter()
    .map(|name| name.to_string())
    .chain([
        first_component(&versions_name),
        first_component(&cache_name),
    ])
    .collect();
    let mut unknown: Vec<String> = fs::read_dir(from)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| {
            !known.contains(name) && !name.starts_with(".pyenv-") && !name.starts_with(".enchi-")
        })
        .collect();
    unknown.sort();
    if !classic && !unknown.is_empty() {
        plan.warnings.push(format!(
            "not Enchi's, so left in the old root: {}",
            summarize(&unknown)
        ));
    }

    if plan.leaves_items_behind() {
        plan.compat_link = false;
        plan.warnings.push(
            "some runtimes or venvs stay behind, so the old root is not moved aside and no compatibility link is made".to_string(),
        );
    }
    if from.join("venvs").is_dir() || versions_dir.is_dir() {
        plan.warnings.push(
            "project `.venv` folders you created yourself are not touched; one that points into the old root keeps working while the old root stays reachable".to_string(),
        );
    }

    plan.bytes_free = free_bytes(to.parent().unwrap_or(to));
    if let Some(free) = plan.bytes_free
        && plan.bytes_needed > free
    {
        plan.blockers.push(format!(
            "not enough free space: about {} needed, {} free",
            human_bytes(plan.bytes_needed),
            human_bytes(free)
        ));
    }
    plan
}

/// `path` relative to `root` with `/` separators, or `default` when it is not under `root`.
fn relative_name(root: &Path, path: &Path, default: &str) -> String {
    path.strip_prefix(root)
        .ok()
        .map(|relative| {
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn add(plan: &mut MigrationPlan, kind: ItemKind, name: &str, action: Action, reason: String) {
    plan.items.push(PlanItem {
        kind,
        name: name.to_string(),
        action,
        reason,
    });
}

fn summarize(names: &[String]) -> String {
    if names.len() <= 8 {
        names.join(", ")
    } else {
        format!("{} and {} more", names[..8].join(", "), names.len() - 8)
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string()
}

fn sorted_dirs(path: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn same_path(a: &Path, b: &Path) -> bool {
    let a = fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let b = fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    a == b
}

fn dir_is_empty(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(true)
}

/// A runtime Enchi installed or at least one that has an interpreter in it.
fn looks_like_runtime(path: &Path) -> bool {
    crate::install::install_receipt(path).is_some()
        || [
            "bin/python",
            "bin/python3",
            "python.exe",
            "Scripts/python.exe",
        ]
        .iter()
        .any(|relative| path.join(relative).exists())
}

pub(super) fn venv_python(venv: &Path) -> Option<PathBuf> {
    ["bin/python", "Scripts/python.exe", "bin/python3"]
        .iter()
        .map(|relative| venv.join(relative))
        .find(|candidate| candidate.exists())
}

pub(super) fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let file_type = entry.file_type();
            if file_type.as_ref().is_ok_and(|t| t.is_symlink()) {
                continue;
            }
            if metadata.is_dir() {
                stack.push(entry.path());
            } else {
                total += metadata.len();
            }
        }
    }
    total
}

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Free bytes on the filesystem holding `path`, where the platform tells us cheaply.
pub(super) fn free_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let probe = nearest_existing(path);
        let output = std::process::Command::new("df")
            .arg("-Pk")
            .arg(&probe)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text.lines().nth(1)?;
        let available: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
        Some(available * 1024)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(unix)]
fn nearest_existing(path: &Path) -> PathBuf {
    let mut candidate = path.to_path_buf();
    while !candidate.exists() {
        match candidate.parent() {
            Some(parent) => candidate = parent.to_path_buf(),
            None => break,
        }
    }
    candidate
}
