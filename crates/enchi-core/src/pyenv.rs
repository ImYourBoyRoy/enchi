// ./crates/enchi-core/src/pyenv.rs
//! Everything Enchi still knows about pyenv. It is used to find an older install, migrate it and
//! clean up after it; nothing here makes Enchi run as, or install into, pyenv.
//!
//! Two different things live under the pyenv name:
//! - **pyenv-native**, what Enchi was called before. Its root (usually `~/.pyenv`) is Enchi's own
//!   data, so it keeps being used until `enchi migrate` moves it.
//! - **pyenv** (and pyenv-win), another project. Enchi never installs into its folder; it can only
//!   read it to reinstall the same runtimes and virtual environments in Enchi's root.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// Where pyenv and pyenv-native put their root.
pub const DEFAULT_ROOT_DIR: &str = ".pyenv";
/// The variable both used to move it.
pub const ROOT_ENV: &str = "PYENV_ROOT";

/// Command names pyenv-native installed. Removed from a root Enchi upgrades.
pub const NATIVE_ALIASES: [&str; 3] = ["pyenv", "pyenv-mcp", "pyenv-gui"];

fn exe(dir: &Path, name: &str) -> PathBuf {
    dir.join(crate::brand::exe_name(name))
}

fn has_children_with(dir: &Path, marker: &str) -> bool {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.path().join(marker).is_file())
}

/// A git clone or package of the original (shell script) pyenv.
pub fn is_pyenv_checkout(root: &Path) -> bool {
    root.join("libexec").is_dir()
}

/// Whether the file at `path` is one pyenv-native installed. A `bin/pyenv` in a shared folder such
/// as `~/.local` can be anyone's, so the name is not enough: the program says "pyenv-native"
/// somewhere inside, and a Windows wrapper starts the `pyenv*.exe` beside it. A link never counts.
pub(crate) fn is_native_file(path: &Path) -> bool {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    ["pyenv-native", "%~dp0pyenv", "$PSScriptRoot\\pyenv"]
        .iter()
        .any(|mark| {
            bytes
                .windows(mark.len())
                .any(|window| window == mark.as_bytes())
        })
}

/// Whether `root` holds an install made by Enchi or pyenv-native. Their files show it: the
/// programs, the receipts written next to each runtime, or the shim manifest. A `bin/pyenv` alone
/// counts only outside a pyenv checkout, whose own `bin/pyenv` is a different program.
pub fn is_enchi_root(root: &Path) -> bool {
    let bin = root.join("bin");
    exe(&bin, crate::brand::CLI).is_file()
        || has_children_with(&root.join("versions"), ".enchi-install.json")
        || has_children_with(&root.join("versions"), ".pyenv-install.json")
        || root.join("shims").join(".enchi-shims.json").is_file()
        || root.join("shims").join(".pyenv-shims.json").is_file()
        || (!is_pyenv_checkout(root) && exe(&bin, "pyenv").is_file())
}

/// The install-root variable pyenv-native honoured, when it names a root Enchi manages. A value
/// left over from pyenv or pyenv-win is ignored.
pub fn managed_root_from_env(value: Option<OsString>) -> Option<OsString> {
    value.filter(|root| !root.is_empty() && is_enchi_root(Path::new(root)))
}

/// Which pyenv a directory belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Flavor {
    Pyenv,
    PyenvWin,
}

/// A virtual environment found in a pyenv install.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub struct FoundVenv {
    pub runtime: String,
    pub name: String,
    pub path: PathBuf,
}

/// A pyenv install that Enchi can import from. It is only ever read.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PyenvInstall {
    pub root: PathBuf,
    pub flavor: Flavor,
    /// Installed runtimes (directory names under `versions`), sorted.
    pub runtimes: Vec<String>,
    /// Where those runtimes are.
    pub versions_dir: PathBuf,
    /// pyenv-virtualenv (or pyenv-native) environments, sorted.
    pub venvs: Vec<FoundVenv>,
    /// The global version file's entries.
    pub global: Vec<String>,
}

/// Whether `dir` is another pyenv's `shims` folder: running from it would go through pyenv.
pub(crate) fn is_pyenv_shims_dir(dir: &Path) -> bool {
    if dir.file_name().is_none_or(|name| name != "shims") {
        return false;
    }
    dir.parent().is_some_and(|root| {
        is_pyenv_checkout(root)
            || root
                .file_name()
                .is_some_and(|name| name == DEFAULT_ROOT_DIR || name == "pyenv-win")
    })
}

/// Another project's pyenv in `root`, if there is one with something to import. Returns `None`
/// for a root Enchi manages: that is migrated instead.
pub fn inspect(root: &Path) -> Option<PyenvInstall> {
    if is_enchi_root(root) {
        return None;
    }
    read(root)
}

/// The runtimes and environments under `root`, whoever made them. Only reads.
pub fn read(root: &Path) -> Option<PyenvInstall> {
    if !root.is_dir() {
        return None;
    }
    let win = root.join("pyenv-win");
    let (data, flavor) = if win.join("versions").is_dir() {
        (win, Flavor::PyenvWin)
    } else if root.file_name().is_some_and(|name| name == "pyenv-win")
        && root.join("versions").is_dir()
    {
        (root.to_path_buf(), Flavor::PyenvWin)
    } else {
        (root.to_path_buf(), Flavor::Pyenv)
    };

    let mut runtimes = Vec::new();
    let mut venvs = Vec::new();
    for entry in fs::read_dir(data.join("versions"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        // pyenv-virtualenv links `versions/<name>` to `versions/<runtime>/envs/<name>`.
        let is_link = fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink());
        if is_link || !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        for env in fs::read_dir(path.join("envs"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if env.path().join("pyvenv.cfg").is_file()
                && let Some(env_name) = env.file_name().to_str()
            {
                venvs.push(FoundVenv {
                    runtime: name.clone(),
                    name: env_name.to_string(),
                    path: env.path(),
                });
            }
        }
        runtimes.push(name);
    }
    // pyenv-native kept its environments beside `versions`.
    for runtime in fs::read_dir(data.join("venvs"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Some(runtime_name) = runtime.file_name().to_str().map(str::to_string) else {
            continue;
        };
        for env in fs::read_dir(runtime.path()).into_iter().flatten().flatten() {
            if env.path().join("pyvenv.cfg").is_file()
                && let Some(env_name) = env.file_name().to_str()
            {
                venvs.push(FoundVenv {
                    runtime: runtime_name.clone(),
                    name: env_name.to_string(),
                    path: env.path(),
                });
            }
        }
    }
    runtimes.sort();
    venvs.sort();
    if runtimes.is_empty() {
        return None;
    }
    let global = fs::read_to_string(data.join("version"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    Some(PyenvInstall {
        versions_dir: data.join("versions"),
        root: data,
        flavor,
        runtimes,
        venvs,
        global,
    })
}

/// The pyenv install on this machine, if any, other than `current_root`: `PYENV_ROOT` first, then
/// `~/.pyenv`.
pub fn detect(
    current_root: &Path,
    home: Option<&Path>,
    env_root: Option<OsString>,
) -> Option<PyenvInstall> {
    let candidates = env_root
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .chain(home.map(|home| home.join(DEFAULT_ROOT_DIR)));
    candidates
        .filter_map(|root| inspect(&root))
        .find(|found| !found.root.starts_with(current_root))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: PathBuf) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    #[test]
    fn a_pyenv_checkout_is_not_ours_even_with_bin_pyenv() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join(".pyenv");
        fs::create_dir_all(root.join("libexec")).unwrap();
        touch(exe(&root.join("bin"), "pyenv"));
        touch(root.join("versions/3.12.1/bin/python"));
        touch(root.join("versions/3.12.1/envs/api/pyvenv.cfg"));
        fs::write(root.join("version"), "3.12.1\n").unwrap();

        assert!(!is_enchi_root(&root));
        let found = detect(Path::new("/nowhere"), Some(home.path()), None).unwrap();
        assert_eq!(found.flavor, Flavor::Pyenv);
        assert_eq!(found.runtimes, ["3.12.1"]);
        assert_eq!(found.venvs.len(), 1);
        assert_eq!(found.venvs[0].runtime, "3.12.1");
        assert_eq!(found.venvs[0].name, "api");
        assert_eq!(found.global, ["3.12.1"]);
    }

    #[test]
    fn pyenv_native_roots_are_ours_and_are_not_imported() {
        for marker in [
            "versions/3.12.1/.pyenv-install.json",
            "shims/.pyenv-shims.json",
        ] {
            let root = tempfile::tempdir().unwrap();
            touch(root.path().join(marker));
            assert!(is_enchi_root(root.path()), "{marker}");
            assert!(inspect(root.path()).is_none(), "{marker}");
        }
        let root = tempfile::tempdir().unwrap();
        touch(exe(&root.path().join("bin"), "pyenv"));
        assert!(is_enchi_root(root.path()));
    }

    #[test]
    fn pyenv_win_is_found_below_the_root_and_its_variable_is_ignored() {
        let home = tempfile::tempdir().unwrap();
        let win = home.path().join(".pyenv/pyenv-win");
        touch(win.join("versions/3.11.4/python.exe"));

        assert_eq!(managed_root_from_env(Some(win.clone().into())), None);
        for env_root in [None, Some(OsString::from(&win))] {
            let found = detect(Path::new("/nowhere"), Some(home.path()), env_root).unwrap();
            assert_eq!(found.flavor, Flavor::PyenvWin);
            assert_eq!(found.root, win);
            assert_eq!(found.runtimes, ["3.11.4"]);
        }
    }
}
