// ./crates/enchi-core/src/removal.rs
//! Deleting from folders that can hold a person's files.
//!
//! The rule everywhere in Enchi: delete only what can be identified as Enchi's, or as a Python
//! runtime or environment it manages; never follow a link out of the folder; leave anything else
//! where it is. Recursive deletes of anything a person could have put files in go through
//! [`remove_tree`].

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::context::AppContext;
use crate::fs_util::{remove_dir_all_with_retry, remove_file_with_retry};

/// Whether `path` is a symlink, or on Windows a junction.
pub(crate) fn is_link(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            metadata.file_type().is_symlink() || (cfg!(windows) && fs::read_link(path).is_ok())
        }
        Err(_) => false,
    }
}

/// Remove `dir` if it is an empty folder. A link is never taken for one: Windows would remove a
/// junction here whatever it leads to.
pub(crate) fn remove_if_empty(dir: &Path) -> bool {
    !is_link(dir) && fs::remove_dir(dir).is_ok()
}

/// Remove a link itself. What it points at is not touched.
pub(crate) fn remove_link(link: &Path) -> io::Result<()> {
    // A Windows directory link or junction is removed as a directory, a file link as a file.
    if cfg!(windows) && fs::remove_dir(link).is_ok() {
        return Ok(());
    }
    remove_file_with_retry(link)
}

/// Whether Enchi (or pyenv-native) wrote its install receipt in this runtime.
pub(crate) fn has_receipt(dir: &Path) -> bool {
    crate::install::install_receipt(dir).is_some()
}

/// Written into a runtime's folder by the install that creates it, and removed once the runtime
/// is complete. Without it an unfinished folder is never taken for Enchi's to delete.
pub(crate) const INCOMPLETE_MARK: &str = ".enchi-incomplete";

pub(crate) fn mark_incomplete(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(dir.join(INCOMPLETE_MARK), "")
}

/// Whether `dir` is what a cut-off install left.
pub(crate) fn is_incomplete(dir: &Path) -> bool {
    dir.join(INCOMPLETE_MARK).is_file()
}

/// Whether `dir` is a Python runtime, whole or not: it has a receipt, a Python interpreter, or
/// the mark of a build that did not finish.
pub(crate) fn is_runtime(dir: &Path) -> bool {
    has_receipt(dir) || is_incomplete(dir) || crate::venv::interpreter_for_prefix(dir).is_some()
}

/// Whether `dir` is a virtual environment.
pub(crate) fn is_venv(dir: &Path) -> bool {
    dir.join("pyvenv.cfg").is_file()
}

/// Files an operating system drops into any folder that has been looked at.
const LITTER: [&str; 3] = [".DS_Store", "Thumbs.db", "desktop.ini"];

/// The names in an environment's folder that neither creating it nor installing packages puts
/// there: a project or a data file the person keeps in it, which no rebuild would bring back.
pub(crate) fn foreign_files(venv: &Path) -> io::Result<Vec<String>> {
    const PARTS: [&str; 17] = [
        "bin",
        "Scripts",
        "lib",
        "Lib",
        "lib64",
        "include",
        "Include",
        "share",
        "man",
        "etc",
        "pyvenv.cfg",
        ".gitignore",
        ".lock",
        "CACHEDIR.TAG",
        "pip-selfcheck.json",
        "__pycache__",
        // Left by an interrupted package restore.
        ".pyenv-migration-requirements.txt",
    ];
    let mut foreign = Vec::new();
    for entry in fs::read_dir(venv)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if !PARTS.contains(&name.as_str()) && !LITTER.contains(&name.as_str()) {
            foreign.push(name);
        }
    }
    foreign.sort();
    Ok(foreign)
}

/// Why `venv` must not be deleted, if it must not. A link can go: only the link is removed.
pub(crate) fn venv_blocker(venv: &Path) -> Option<String> {
    if is_link(venv) {
        return None;
    }
    if !is_venv(venv) {
        return Some(format!(
            "{} is not a virtual environment (no pyvenv.cfg)",
            venv.display()
        ));
    }
    match foreign_files(venv) {
        Ok(foreign) if foreign.is_empty() => None,
        Ok(foreign) => Some(format!(
            "{} holds files that are not part of the environment ({}); move them out first",
            venv.display(),
            foreign.join(", ")
        )),
        Err(error) => Some(format!("cannot look inside {}: {error}", venv.display())),
    }
}

/// Delete a virtual environment inside `venvs_root`. Anything else, and an environment that holds
/// files of the person's own, stays.
pub(crate) fn remove_venv(venvs_root: &Path, venv: &Path) -> io::Result<()> {
    if let Some(why) = venv_blocker(venv) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing to delete: {why}"),
        ));
    }
    remove_tree(venvs_root, venv)
}

/// Whether a runtime folder has environments inside it (`versions/<v>/envs`, as pyenv-virtualenv
/// lays them out). Deleting the runtime would take them with it.
pub(crate) fn has_nested_envs(runtime: &Path) -> bool {
    let envs = runtime.join("envs");
    !is_link(runtime)
        && !is_link(&envs)
        && fs::read_dir(envs).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| !LITTER.contains(&entry.file_name().to_string_lossy().as_ref()))
        })
}

/// The name of the entry in `parent` that `requested` refers to, as it is spelled on disk. `None`
/// for anything that is not one plain name: `3.13/` and `./3.13` reach the same folder as `3.13`
/// without comparing equal to it, and so does another capitalisation on some file systems.
pub(crate) fn entry_name(parent: &Path, requested: &str) -> Option<String> {
    if requested.is_empty() || requested == "." || requested == ".." {
        return None;
    }
    if requested.contains(['/', '\\']) || !parent.join(requested).exists() {
        return None;
    }
    let names: Vec<String> = fs::read_dir(parent)
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names
        .iter()
        .find(|name| *name == requested)
        .or_else(|| {
            names
                .iter()
                .find(|name| name.eq_ignore_ascii_case(requested))
        })
        .cloned()
}

/// A folder being replaced. It is only moved out of the way until its replacement is finished:
/// dropping this without [`SetAside::discard`] puts it back.
pub(crate) struct SetAside {
    original: PathBuf,
    parked: Option<PathBuf>,
}

impl SetAside {
    /// Nothing is being replaced at `original`.
    pub(crate) fn nothing(original: &Path) -> Self {
        Self {
            original: original.to_path_buf(),
            parked: None,
        }
    }

    /// Move `original` to `parked`, which has to be on the same file system.
    pub(crate) fn park(original: &Path, parked: PathBuf) -> io::Result<Self> {
        fs::rename(original, &parked)?;
        Ok(Self {
            original: original.to_path_buf(),
            parked: Some(parked),
        })
    }

    /// The replacement is in place; the old folder can go.
    pub(crate) fn discard(mut self) {
        if let Some(parked) = self.parked.take()
            && let Some(parent) = parked.parent()
        {
            let _ = remove_tree(parent, &parked);
        }
    }
}

impl Drop for SetAside {
    fn drop(&mut self) {
        let Some(parked) = self.parked.take() else {
            return;
        };
        // What the failed attempt left, if anything, makes way for the old folder. Should either
        // step fail, the old one is still on disk under its parked name.
        if let Some(parent) = self.original.parent() {
            let _ = remove_tree(parent, &self.original);
        }
        let _ = fs::rename(parked, &self.original);
    }
}

/// The download and catalog caches. Only these are cleared, wherever `storage.cache_dir` points.
pub(crate) const CACHE_PARTS: [&str; 3] = ["indexes", "metadata", "packages"];

/// Clear `target` (`all`, or one of the caches) under the configured cache folder.
pub fn purge_cache(ctx: &AppContext, target: &str) -> io::Result<()> {
    let cache = ctx.cache_dir();
    let parts: Vec<&str> = CACHE_PARTS
        .into_iter()
        .filter(|part| target == "all" || target == *part)
        .collect();
    if parts.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("unknown cache target `{target}`"),
        ));
    }
    // A cache folder the person pointed somewhere else may have other things in it, among them a
    // `packages` folder of their own.
    if cache != ctx.root.join("cache") && shares_its_folder(&cache) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "refusing to clear {}: it holds other files besides Enchi's cache; clear it yourself",
                cache.display()
            ),
        ));
    }
    for part in parts {
        remove_tree(&cache, &cache.join(part))?;
    }
    Ok(())
}

fn shares_its_folder(cache: &Path) -> bool {
    fs::read_dir(cache).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            !CACHE_PARTS.contains(&name.as_str()) && !LITTER.contains(&name.as_str())
        })
    })
}

/// Delete the folder `target`, which has to be inside `boundary`.
///
/// A link is removed as a link. Anything that resolves outside `boundary` (through a link on the
/// way), that is or holds the home directory, or that sits at the top of a file system is refused.
pub(crate) fn remove_tree(boundary: &Path, target: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let refuse = |why: &str| {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing to delete {}: {why}", target.display()),
        ))
    };
    if target
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return refuse("the path contains `..`");
    }
    if is_link(target) {
        return match target.parent() {
            Some(parent) if is_inside_or_same(boundary, parent) => remove_link(target),
            _ => refuse("it is outside the folder Enchi manages"),
        };
    }
    if !metadata.is_dir() {
        return refuse("it is not a folder");
    }
    let real = fs::canonicalize(target)?;
    let fence = fs::canonicalize(boundary)?;
    if real == fence || !real.starts_with(&fence) {
        return refuse("it is outside the folder Enchi manages");
    }
    let depth = real
        .components()
        .filter(|component| matches!(component, Component::Normal(_)))
        .count();
    if depth < 2 {
        return refuse("it is too close to the top of the file system");
    }
    if holds_home(&real) {
        return refuse("it is, or contains, your home directory");
    }
    remove_dir_all_with_retry(target)
}

/// Whether `path` is the home directory or one of its ancestors.
pub(crate) fn holds_home(path: &Path) -> bool {
    let Some(home) = crate::installer::home_dir() else {
        return false;
    };
    let real_home = fs::canonicalize(&home).unwrap_or(home);
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    real_home.starts_with(&real)
}

fn is_inside_or_same(boundary: &Path, path: &Path) -> bool {
    match (fs::canonicalize(boundary), fs::canonicalize(path)) {
        (Ok(fence), Ok(real)) => real.starts_with(fence),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn tree(at: &Path) {
        fs::create_dir_all(at.join("sub")).unwrap();
        fs::write(at.join("sub/file"), "x").unwrap();
    }

    #[test]
    fn removes_a_folder_inside_the_boundary() {
        let temp = TempDir::new().unwrap();
        let target = temp.path().join("fence/target");
        tree(&target);
        remove_tree(&temp.path().join("fence"), &target).unwrap();
        assert!(!target.exists());
        remove_tree(&temp.path().join("fence"), &target).unwrap();
    }

    #[test]
    fn refuses_the_boundary_itself_and_anything_outside_it() {
        let temp = TempDir::new().unwrap();
        let fence = temp.path().join("fence");
        let outside = temp.path().join("outside");
        tree(&fence.join("a"));
        tree(&outside);
        for target in [
            fence.clone(),
            outside.clone(),
            fence.join("a/../../outside"),
            temp.path().to_path_buf(),
        ] {
            assert!(remove_tree(&fence, &target).is_err(), "{target:?}");
        }
        assert!(outside.join("sub/file").is_file());
        assert!(fence.join("a/sub/file").is_file());
    }

    #[test]
    fn a_set_aside_folder_comes_back_unless_it_is_discarded() {
        let temp = TempDir::new().unwrap();
        let original = temp.path().join("fence/runtime");
        tree(&original);
        {
            let _aside = SetAside::park(&original, temp.path().join("fence/.old")).unwrap();
            fs::create_dir_all(original.join("half")).unwrap();
        }
        assert!(original.join("sub/file").is_file(), "the old one is back");
        assert!(!original.join("half").exists());

        let aside = SetAside::park(&original, temp.path().join("fence/.old")).unwrap();
        tree(&original);
        aside.discard();
        assert!(!temp.path().join("fence/.old").exists());
        assert!(original.join("sub/file").is_file());
    }

    #[test]
    fn purging_the_cache_leaves_everything_that_is_not_cache() {
        let temp = TempDir::new().unwrap();
        // `storage.cache_dir` pointed at a folder with other things in it.
        let shared = temp.path().join("shared");
        tree(&shared.join("packages"));
        tree(&shared.join("holiday-photos"));
        let ctx = AppContext {
            root: temp.path().join("root"),
            dir: temp.path().to_path_buf(),
            exe_path: temp.path().join("enchi"),
            env_version: None,
            env_shell: None,
            path_env: None,
            path_ext: None,
            config: {
                let mut config = crate::config::AppConfig::default();
                config.storage.cache_dir = Some(shared.clone());
                config
            },
        };
        assert!(purge_cache(&ctx, "all").is_err());
        assert!(shared.join("packages/sub/file").is_file());

        fs::remove_dir_all(shared.join("holiday-photos")).unwrap();
        purge_cache(&ctx, "all").unwrap();
        assert!(!shared.join("packages").exists());
        assert!(purge_cache(&ctx, "holiday-photos").is_err());
        assert!(purge_cache(&ctx, "..").is_err());
    }

    #[test]
    fn only_a_virtual_environment_is_deleted_as_one() {
        let temp = TempDir::new().unwrap();
        let venvs = temp.path().join("venvs");
        let project = venvs.join("3.12/project");
        tree(&project);
        assert!(remove_venv(&venvs, &project).is_err());
        assert!(project.join("sub/file").is_file());
        // Even a real environment stays while something else is kept in it.
        fs::write(project.join("pyvenv.cfg"), "").unwrap();
        let refused = remove_venv(&venvs, &project).unwrap_err().to_string();
        assert!(refused.contains("sub"), "{refused}");
        fs::remove_dir_all(project.join("sub")).unwrap();
        tree(&project.join("lib"));
        fs::write(project.join(".DS_Store"), "").unwrap();
        remove_venv(&venvs, &project).unwrap();
        assert!(!project.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_unlinked_and_never_followed() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new().unwrap();
        let fence = temp.path().join("fence");
        let precious = temp.path().join("precious");
        fs::create_dir_all(&fence).unwrap();
        tree(&precious);

        symlink(&precious, fence.join("direct")).unwrap();
        remove_tree(&fence, &fence.join("direct")).unwrap();
        assert!(!is_link(&fence.join("direct")));
        assert!(precious.join("sub/file").is_file());

        // Reaching outside through a link on the way is refused.
        symlink(temp.path(), fence.join("hop")).unwrap();
        assert!(remove_tree(&fence, &fence.join("hop/precious")).is_err());
        assert!(precious.join("sub/file").is_file());

        // A link inside a tree that is deleted is not followed either.
        tree(&fence.join("doomed"));
        symlink(&precious, fence.join("doomed/out")).unwrap();
        remove_tree(&fence, &fence.join("doomed")).unwrap();
        assert!(precious.join("sub/file").is_file());
    }
}
