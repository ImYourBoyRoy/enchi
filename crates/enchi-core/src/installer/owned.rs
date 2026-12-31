// ./crates/enchi-core/src/installer/owned.rs
//! What Enchi owns inside an install root, and nothing else.
//!
//! An uninstall never deletes the root as a whole: the root may be a folder the person also keeps
//! other things in (`ENCHI_ROOT` can name any folder, and a program in `~/.local/bin` or
//! `/opt/tools/bin` makes its parent look like one). Each entry is listed here by what identifies
//! it; whatever is not listed stays. The dry run and the uninstall read the same list.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::config::{load_config, resolve_versions_dir};
use crate::fs_util::remove_file_with_retry;
use crate::removal;

use super::binaries::{is_replaced_binary, windows_wrapper_files};
#[cfg(target_os = "linux")]
use super::desktop;
use super::layout::{CLI_BINARY, GUI_BINARY, InstallLayout, MCP_BINARY, executable_file_name};

/// One thing to delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    /// A file, or a link (which is removed as a link).
    File(PathBuf),
    /// A folder and its contents. It has to be inside `boundary`.
    Tree { boundary: PathBuf, path: PathBuf },
}

impl Item {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Item::File(path) | Item::Tree { path, .. } => path,
        }
    }

    pub(crate) fn remove(&self) -> io::Result<()> {
        match self {
            Item::File(path) if removal::is_link(path) => removal::remove_link(path),
            Item::File(path) => remove_file_with_retry(path),
            Item::Tree { boundary, path } => removal::remove_tree(boundary, path),
        }
    }
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    paths.sort();
    paths
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A folder that is really there, not a link to one somewhere else.
fn is_plain_dir(path: &Path) -> bool {
    path.is_dir() && !removal::is_link(path)
}

fn is_file_or_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() || meta.file_type().is_symlink())
}

/// The files of `bin/` that Enchi (or pyenv-native before it) installed.
fn program_files(layout: &InstallLayout) -> Vec<PathBuf> {
    let mut names: Vec<String> = [CLI_BINARY, MCP_BINARY, GUI_BINARY]
        .iter()
        .map(|base| executable_file_name(base))
        .collect();
    names.extend(
        windows_wrapper_files(true)
            .into_iter()
            .map(|(name, _)| name),
    );
    // In a pyenv checkout `bin/pyenv` is pyenv's own program.
    if !crate::pyenv::is_pyenv_checkout(layout.root()) {
        for alias in crate::pyenv::NATIVE_ALIASES {
            names.push(executable_file_name(alias));
            if cfg!(windows) {
                names.push(format!("{alias}.cmd"));
                names.push(format!("{alias}.ps1"));
            }
        }
        if cfg!(windows) {
            names.push("pyenv-init.cmd".to_string());
        }
    }
    entries(&layout.bin_dir())
        .into_iter()
        .filter(|path| {
            let name = file_name(path);
            // The `pyenv` names are only ours when the file itself says so.
            let ours = (names.contains(&name)
                && (!name.starts_with("pyenv") || crate::pyenv::is_native_file(path)))
                || is_replaced_binary(path);
            ours && is_file_or_link(path)
        })
        .collect()
}

/// Program files, shims and bundled assets: everything that is not the person's data.
pub(crate) fn program_items(layout: &InstallLayout) -> Vec<Item> {
    let mut items: Vec<Item> = program_files(layout).into_iter().map(Item::File).collect();
    items.extend(
        crate::shim::owned_shim_files(&layout.shims_dir())
            .into_iter()
            .map(Item::File),
    );
    // The installer's own logs, only under the names it gives them.
    for path in entries(&layout.logs_dir()) {
        if is_installer_log(&file_name(&path)) && is_file_or_link(&path) {
            items.push(Item::File(path));
        }
    }
    let share = layout.share_dir();
    for name in ["enchi", "pyenv-native"] {
        let path = share.join(name);
        if is_plain_dir(&path) {
            items.push(Item::Tree {
                boundary: share.clone(),
                path,
            });
        }
    }
    // The launcher icons are only ever installed on Linux.
    #[cfg(target_os = "linux")]
    {
        let icon_names = [
            format!("{}.png", desktop::APP_ID),
            format!("{}.png", desktop::LEGACY_APP_ID),
        ];
        for size in entries(&share.join("icons").join("hicolor")) {
            for name in &icon_names {
                let icon = size.join("apps").join(name);
                if is_file_or_link(&icon) {
                    items.push(Item::File(icon));
                }
            }
        }
    }
    items
}

/// `install-<yyyymmdd>-<hhmmss>.log`, as `self-install` writes it.
fn is_installer_log(name: &str) -> bool {
    let digits =
        |text: &str, count| text.len() == count && text.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix("install-")
        .and_then(|rest| rest.strip_suffix(".log"))
        .and_then(|stamp| stamp.split_once('-'))
        .is_some_and(|(date, time)| digits(date, 8) && digits(time, 6))
}

/// The runtimes, environments, downloads and settings. Only a full uninstall removes these.
///
/// A runtime has to carry Enchi's install receipt and an environment its `pyvenv.cfg`. Hooks and
/// plugins are the person's own code and are never listed.
pub(crate) fn data_items(layout: &InstallLayout) -> Vec<Item> {
    let root = layout.root();
    let mut items = Vec::new();
    let tree = |boundary: &Path, path: PathBuf| Item::Tree {
        boundary: boundary.to_path_buf(),
        path,
    };

    // A versions folder moved elsewhere by `storage.versions_dir` is followed only inside the root.
    let config = load_config(root).unwrap_or_default();
    let configured = resolve_versions_dir(root, &config);
    let versions = if configured.starts_with(root) && configured != root {
        configured
    } else {
        layout.versions_dir()
    };
    for path in entries(&versions) {
        let name = file_name(&path);
        let working_folder = name.starts_with(".building-") || name.starts_with(".installing-");
        if is_plain_dir(&path)
            && (working_folder || removal::has_receipt(&path) || removal::is_incomplete(&path))
            && !removal::has_nested_envs(&path)
        {
            items.push(tree(&versions, path.clone()));
        }
        // The record and lock of an install that was cut off.
        let record = name.starts_with(".install-")
            && [".json", ".lock", ".tmp"]
                .iter()
                .any(|end| name.ends_with(end));
        if record && is_file_or_link(&path) {
            items.push(Item::File(path));
        }
    }

    // The libraries Enchi built, each marked with its version, and what a build left behind.
    let libraries = root.join("libraries");
    for path in entries(&libraries) {
        let name = file_name(&path);
        let ours = path.join(crate::install::LIBRARY_VERSION_FILE).is_file()
            || name.starts_with(".building-openssl-")
            || name.starts_with(".replaced-openssl-");
        if is_plain_dir(&path) && ours {
            items.push(tree(&libraries, path.clone()));
        }
        if name.starts_with(".openssl-") && name.ends_with(".lock") && is_file_or_link(&path) {
            items.push(Item::File(path));
        }
    }

    let venvs = root.join("venvs");
    for runtime in entries(&venvs)
        .into_iter()
        .filter(|path| is_plain_dir(path))
    {
        for path in entries(&runtime) {
            if is_plain_dir(&path) && removal::venv_blocker(&path).is_none() {
                items.push(tree(&venvs, path));
            }
        }
    }

    let cache = layout.cache_dir();
    for name in removal::CACHE_PARTS {
        let path = cache.join(name);
        if is_plain_dir(&path) {
            items.push(tree(&cache, path));
        }
    }

    for path in entries(&layout.logs_dir()) {
        let name = file_name(&path);
        let ours = (name.starts_with("install-")
            && (name.ends_with(".log") || name.ends_with(".jsonl")))
            || (name.starts_with("build-") && name.ends_with(".log"));
        if ours && is_file_or_link(&path) {
            items.push(Item::File(path));
        }
    }

    for name in ["version", "config.toml"] {
        let path = root.join(name);
        if is_file_or_link(&path) {
            items.push(Item::File(path));
        }
    }
    let journal = root.join(".migration");
    if is_plain_dir(&journal) {
        items.push(tree(root, journal));
    }
    items
}

/// The folders Enchi creates to hold the items above. Removed only once they are empty.
fn containers(layout: &InstallLayout) -> Vec<PathBuf> {
    let root = layout.root();
    let share = layout.share_dir();
    let hicolor = share.join("icons").join("hicolor");
    let mut dirs = Vec::new();
    for size in entries(&hicolor) {
        dirs.push(size.join("apps"));
        dirs.push(size);
    }
    dirs.extend([hicolor, share.join("icons"), share]);
    let venvs = root.join("venvs");
    dirs.extend(entries(&venvs));
    dirs.extend([
        venvs,
        root.join("libraries"),
        layout.versions_dir(),
        layout.cache_dir(),
        layout.logs_dir(),
        layout.shims_dir(),
        layout.bin_dir(),
    ]);
    dirs
}

/// Remove the containers that are now empty, and the root itself if nothing is left in it.
pub(crate) fn prune_empty(layout: &InstallLayout) {
    for dir in containers(layout) {
        if is_plain_dir(&dir) {
            let _ = fs::remove_dir(&dir);
        }
    }
    if is_plain_dir(layout.root()) {
        let _ = fs::remove_dir(layout.root());
    }
}

/// What would still be in the root after removing `items`: the things the person should know
/// were left alone. Folders that would end up empty are not reported.
pub(crate) fn remaining(layout: &InstallLayout, items: &[Item]) -> Vec<PathBuf> {
    let containers = containers(layout);
    let mut kept = Vec::new();
    collect_remaining(layout.root(), items, &containers, &mut kept);
    kept
}

fn collect_remaining(dir: &Path, items: &[Item], containers: &[PathBuf], kept: &mut Vec<PathBuf>) {
    for path in entries(dir) {
        if items.iter().any(|item| item.path() == path) {
            continue;
        }
        if containers.contains(&path) && is_plain_dir(&path) {
            collect_remaining(&path, items, containers, kept);
        } else {
            kept.push(path);
        }
    }
}
