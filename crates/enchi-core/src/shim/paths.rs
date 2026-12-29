// ./crates/enchi-core/src/shim/paths.rs
//! PATH shaping and shim artifact path helpers.

use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::context::AppContext;

pub(super) fn adjusted_path(ctx: &AppContext, prefix_dirs: &[PathBuf]) -> Option<OsString> {
    let mut combined = Vec::new();
    let mut seen = HashSet::new();

    for path in prefix_dirs {
        if !path.as_os_str().is_empty()
            && !paths_equal(path, &ctx.shims_dir())
            && seen.insert(path_key(path))
        {
            combined.push(path.clone());
        }
    }

    for path in ctx
        .path_env
        .clone()
        .or_else(|| env::var_os("PATH"))
        .as_ref()
        .map(env::split_paths)
        .into_iter()
        .flatten()
    {
        if !path.as_os_str().is_empty()
            && !is_same_dir(&path, &ctx.shims_dir())
            && seen.insert(path_key(&path))
        {
            combined.push(path);
        }
    }

    env::join_paths(combined).ok()
}

/// Whether running `command` from `dir` would only start Enchi again. That is so for this root's
/// shims under another name (`enchi migrate` leaves `~/.pyenv` as a link to `~/.enchi`) and for
/// another root's shims; taking either for the system's own command would never end.
pub(crate) fn holds_enchi_shim(dir: &Path, command: &str) -> bool {
    dir.join(super::types::SHIM_MANIFEST_FILE).is_file()
        || dir
            .join(super::types::PREVIOUS_SHIM_MANIFEST_FILE)
            .is_file()
        || super::render::generated_shim_command(&dir.join(command)).is_some()
}

/// Like [`paths_equal`], also when one path leads to the other through a link.
fn is_same_dir(lhs: &Path, rhs: &Path) -> bool {
    paths_equal(lhs, rhs)
        || matches!((fs::canonicalize(lhs), fs::canonicalize(rhs)), (Ok(lhs), Ok(rhs)) if lhs == rhs)
}

const LEFTOVER_PREFIX: &str = ".enchi-shim-";

/// A name in `shims_dir` for a file on its way in or out.
pub(super) fn leftover_path(target: &Path) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    target.with_file_name(format!(
        "{LEFTOVER_PREFIX}{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

pub(super) fn is_leftover(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(LEFTOVER_PREFIX))
}

/// Windows refuses to delete a program that is running but lets it be renamed, so such a shim is
/// moved aside and deleted by a later refresh.
pub(super) fn remove_shim_file(path: &Path) -> bool {
    if fs::remove_file(path).is_ok() {
        return true;
    }
    cfg!(windows) && path.exists() && fs::rename(path, leftover_path(path)).is_ok()
}

pub(super) fn shim_artifact_paths(shims_dir: &Path, command: &str) -> [PathBuf; 5] {
    [
        shim_native_path(shims_dir, command),
        shim_cmd_path(shims_dir, command),
        shim_bat_path(shims_dir, command),
        shim_ps1_path(shims_dir, command),
        shim_posix_path(shims_dir, command),
    ]
}

pub(super) fn remove_shim_artifacts(shims_dir: &Path, command: &str) -> bool {
    let mut removed = false;
    for path in shim_artifact_paths(shims_dir, command) {
        removed |= remove_shim_file(&path);
    }
    removed
}

pub(super) fn shim_native_path(shims_dir: &Path, command: &str) -> PathBuf {
    if cfg!(windows) {
        shims_dir.join(format!("{command}.exe"))
    } else {
        shims_dir.join(command)
    }
}

pub(super) fn shim_cmd_path(shims_dir: &Path, command: &str) -> PathBuf {
    shims_dir.join(format!("{command}.cmd"))
}

pub(super) fn shim_ps1_path(shims_dir: &Path, command: &str) -> PathBuf {
    shims_dir.join(format!("{command}.ps1"))
}

pub(super) fn shim_bat_path(shims_dir: &Path, command: &str) -> PathBuf {
    shims_dir.join(format!("{command}.bat"))
}

pub(super) fn shim_posix_path(shims_dir: &Path, command: &str) -> PathBuf {
    shims_dir.join(command)
}

fn paths_equal(lhs: &Path, rhs: &Path) -> bool {
    if cfg!(windows) {
        lhs.to_string_lossy()
            .replace('/', "\\")
            .eq_ignore_ascii_case(&rhs.to_string_lossy().replace('/', "\\"))
    } else {
        lhs == rhs
    }
}

fn path_key(path: &Path) -> String {
    if cfg!(windows) {
        path.to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase()
    } else {
        path.to_string_lossy().to_string()
    }
}
