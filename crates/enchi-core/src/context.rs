// ./crates/enchi-core/src/context.rs
//! Runtime context built from process environment and persisted configuration.

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::brand;
use crate::config::{AppConfig, load_config, resolve_cache_dir, resolve_versions_dir};
use crate::error::EnchiError;
use crate::installer::package_source_for;

#[derive(Debug, Clone)]
pub struct AppContext {
    pub root: PathBuf,
    pub dir: PathBuf,
    pub exe_path: PathBuf,
    pub env_version: Option<String>,
    pub env_shell: Option<String>,
    pub path_env: Option<OsString>,
    pub path_ext: Option<OsString>,
    pub config: AppConfig,
}

impl AppContext {
    pub fn from_system() -> Result<Self, EnchiError> {
        let exe_path = crate::current_exe().unwrap_or_else(|_| PathBuf::from(brand::CLI));
        let root = resolve_root(
            brand::root_from_env(),
            env::var_os("USERPROFILE"),
            env::var_os("HOME"),
            Some(&exe_path),
        )?;
        let dir = resolve_dir(env::var_os("ENCHI_DIR"))?;
        let env_version = env::var("ENCHI_VERSION")
            .ok()
            .map(crate::text::trim_env_value)
            .filter(|value| !value.is_empty());
        let env_shell = env::var("ENCHI_SHELL")
            .ok()
            .map(crate::text::trim_env_value)
            .filter(|value| !value.is_empty());
        let path_env = env::var_os("PATH");
        let path_ext = env::var_os("PATHEXT");
        let config = load_config(&root)?;
        crate::i18n::apply(&config);
        Ok(Self {
            root,
            dir,
            exe_path,
            env_version,
            env_shell,
            path_env,
            path_ext,
            config,
        })
    }

    pub fn versions_dir(&self) -> PathBuf {
        resolve_versions_dir(&self.root, &self.config)
    }

    pub fn cache_dir(&self) -> PathBuf {
        resolve_cache_dir(&self.root, &self.config)
    }

    pub fn shims_dir(&self) -> PathBuf {
        self.root.join("shims")
    }

    /// Resolve the pyenv CLI binary used to generate shims and shell init snippets.
    ///
    /// Companion binaries such as `enchi-gui` and `enchi-mcp` must never be copied into
    /// `shims/` because they do not implement shim dispatch (`exec <command>`).
    pub fn cli_exe_path(&self) -> PathBuf {
        resolve_cli_exe_path(&self.root, &self.exe_path)
    }

    /// Directory containing the pyenv CLI binary (`ENCHI_ROOT/bin` in managed installs).
    pub fn bin_dir(&self) -> PathBuf {
        self.cli_exe_path()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.root.join("bin"))
    }
}

static LAUNCH_PATH: OnceLock<OsString> = OnceLock::new();

/// PATH as it was when this process started, before managed entries were prepended.
///
/// Desktop launches (dock, Start Menu, `.desktop`) do not inherit interactive shell PATH.
/// The GUI still prepends `bin`/`shims` onto the *process* PATH so doctor and runtime
/// lookups work; shell-integration cards should keep using this snapshot so they describe
/// terminals rather than the synthesized GUI PATH.
pub fn launch_path() -> OsString {
    LAUNCH_PATH
        .get()
        .cloned()
        .unwrap_or_else(|| env::var_os("PATH").unwrap_or_default())
}

/// Prepend `extra` directories that are not already on `current`.
pub fn path_with_managed_entries(current: &OsStr, extra: &[PathBuf]) -> OsString {
    let existing: Vec<PathBuf> = env::split_paths(current).collect();
    let mut prefix = Vec::new();
    for path in extra {
        if !existing.iter().any(|entry| paths_equivalent(entry, path)) {
            prefix.push(path.clone());
        }
    }
    if prefix.is_empty() {
        return current.to_os_string();
    }
    prefix.extend(existing);
    env::join_paths(&prefix).unwrap_or_else(|_| current.to_os_string())
}

/// Put `ENCHI_ROOT/shims` and `ENCHI_ROOT/bin` at the front of this process PATH.
///
/// Snapshots the launch PATH on first call. Updates `ctx.path_env` to the live value so
/// doctor checks in this context see the synthesized PATH.
pub fn ensure_managed_path(ctx: &mut AppContext) {
    let current = env::var_os("PATH").unwrap_or_default();
    let _ = LAUNCH_PATH.set(current.clone());
    let extra = [ctx.shims_dir(), ctx.bin_dir()];
    let joined = path_with_managed_entries(&current, &extra);
    if joined != current {
        // SAFETY: called from the GUI/MCP process to expose managed bin+shims to this
        // session. First call snapshots launch PATH; later calls are idempotent.
        unsafe {
            env::set_var("PATH", &joined);
        }
    }
    ctx.path_env = env::var_os("PATH");
}

fn is_cli_executable(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(brand::is_cli_name)
}

fn is_companion_executable(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(brand::is_companion_name)
}

fn resolve_cli_exe_path(root: &Path, current_exe: &Path) -> PathBuf {
    // `ENCHI` points at a specific binary.
    if let Ok(value) = env::var("ENCHI") {
        let explicit = PathBuf::from(value);
        if explicit.is_file() && is_cli_executable(&explicit) {
            return explicit;
        }
    }

    let name = brand::exe_name(brand::CLI);
    let candidate = root.join("bin").join(&name);
    if candidate.is_file() {
        return candidate;
    }

    if let Some(parent) = current_exe.parent() {
        let sibling = parent.join(&name);
        if sibling.is_file() {
            return sibling;
        }
    }

    if is_cli_executable(current_exe) {
        return current_exe.to_path_buf();
    }

    if is_companion_executable(current_exe) {
        // The macOS package's app holds only the GUI; its command line is in /usr/local/bin.
        if let Some(system) = package_app_cli(current_exe).filter(|path| path.is_file()) {
            return system;
        }
        return root.join("bin").join(name);
    }

    current_exe.to_path_buf()
}

/// The command line that belongs to the GUI inside the macOS package's app bundle.
fn package_app_cli(exe: &Path) -> Option<PathBuf> {
    let in_app = exe
        .ancestors()
        .any(|part| part.extension().is_some_and(|ext| ext == "app"));
    (in_app && package_source_for(exe).as_deref() == Some("pkg"))
        .then(|| Path::new("/usr/local/bin").join(brand::CLI))
}

pub fn resolve_root(
    explicit_root: Option<OsString>,
    user_profile: Option<OsString>,
    home: Option<OsString>,
    exe_path: Option<&PathBuf>,
) -> Result<PathBuf, EnchiError> {
    if let Some(root) = explicit_root.filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(root));
    }

    if let Some(inferred) = exe_path.and_then(infer_root_from_exe) {
        return Ok(inferred);
    }

    if let Some(home_dir) = user_profile.or(home) {
        return Ok(default_root(Path::new(&home_dir)));
    }

    Err(EnchiError::MissingHome)
}

/// Where the root lives when nothing says otherwise: `~/.enchi`. A pyenv-native install keeps its
/// `~/.pyenv` until `enchi migrate` moves it, because venvs contain absolute paths. The folder of
/// any other pyenv is never used.
pub fn default_root(home: &Path) -> PathBuf {
    let current = home.join(brand::ROOT_DIR);
    let previous = home.join(crate::pyenv::DEFAULT_ROOT_DIR);
    if !current.is_dir() && crate::pyenv::is_enchi_root(&previous) {
        previous
    } else {
        current
    }
}

fn paths_equivalent(lhs: &std::path::Path, rhs: &std::path::Path) -> bool {
    if cfg!(windows) {
        lhs.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(
                rhs.to_string_lossy()
                    .replace('/', "\\")
                    .trim_end_matches('\\'),
            )
    } else {
        lhs == rhs
    }
}

pub fn resolve_dir(explicit_dir: Option<OsString>) -> Result<PathBuf, EnchiError> {
    let dir = explicit_dir
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    if !dir.exists() || !dir.is_dir() {
        return Err(EnchiError::InvalidDirectory(dir.display().to_string()));
    }

    Ok(dir)
}

#[allow(clippy::ptr_arg)]
fn infer_root_from_exe(exe_path: &PathBuf) -> Option<PathBuf> {
    // A system package puts `enchi` in a shared prefix such as /usr/local, which is not a root.
    if package_source_for(exe_path).is_some() {
        return None;
    }
    let bin_dir = exe_path.parent()?;
    let bin_name = bin_dir.file_name()?.to_string_lossy().to_ascii_lowercase();
    if bin_name != "bin" {
        return None;
    }
    let prefix = bin_dir.parent()?;
    (!is_shared_prefix(prefix)).then(|| prefix.to_path_buf())
}

/// Folders whose `bin` holds many programs (`cargo install`, pipx-style and Homebrew installs):
/// keeping Python versions and shims there would mix them into the person's other software.
fn is_shared_prefix(prefix: &std::path::Path) -> bool {
    let name = prefix.file_name().and_then(|name| name.to_str());
    matches!(name, Some(".cargo" | ".local"))
        || prefix.components().any(|part| part.as_os_str() == "Cellar")
        || ["/usr", "/usr/local", "/opt/homebrew", "/opt/local"]
            .iter()
            .any(|shared| prefix == std::path::Path::new(shared))
        || crate::installer::home_dir().is_some_and(|home| prefix == home)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::resolve_root;

    #[test]
    fn resolve_root_prefers_explicit_root() {
        let sample_home = if cfg!(windows) {
            OsString::from("C:\\Users\\Roy")
        } else {
            OsString::from("/home/roy")
        };
        let sample_exe = if cfg!(windows) {
            PathBuf::from("C:\\portable\\.pyenv\\bin\\pyenv.exe")
        } else {
            PathBuf::from("/portable/.pyenv/bin/pyenv")
        };
        let root = resolve_root(
            Some(OsString::from("C:\\custom-root")),
            Some(sample_home),
            None,
            Some(&sample_exe),
        )
        .expect("root");
        assert_eq!(root, PathBuf::from("C:\\custom-root"));
    }

    #[test]
    fn resolve_root_can_infer_portable_root_from_exe_path() {
        let sample_home = if cfg!(windows) {
            OsString::from("C:\\Users\\Roy")
        } else {
            OsString::from("/home/roy")
        };
        let sample_exe = if cfg!(windows) {
            PathBuf::from("C:\\portable\\.pyenv\\bin\\pyenv.exe")
        } else {
            PathBuf::from("/portable/.pyenv/bin/pyenv")
        };
        let expected_root = if cfg!(windows) {
            PathBuf::from("C:\\portable\\.pyenv")
        } else {
            PathBuf::from("/portable/.pyenv")
        };
        let root = resolve_root(None, Some(sample_home), None, Some(&sample_exe)).expect("root");
        assert_eq!(root, expected_root);
    }

    #[test]
    fn a_packaged_install_never_uses_its_prefix_as_the_root() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let home = temp.path().join("home");
        let prefix = temp.path().join("usr/local");
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::create_dir_all(prefix.join("share/enchi")).unwrap();
        let exe = prefix.join("bin/enchi");
        std::fs::write(&exe, "cli").unwrap();
        for source in ["pkg", "deb", "rpm", "termux"] {
            std::fs::write(prefix.join("share/enchi/install-source"), source).unwrap();
            let root = resolve_root(None, None, Some(home.clone().into()), Some(&exe)).unwrap();
            assert_eq!(root, home.join(".enchi"), "{source}");
        }
    }

    #[test]
    fn a_shared_folder_is_never_taken_for_the_root() {
        let home = if cfg!(windows) {
            "C:\\Users\\Roy"
        } else {
            "/home/roy"
        };
        let mut shared = vec![
            PathBuf::from(home).join(".cargo"),
            PathBuf::from(home).join(".local"),
        ];
        if !cfg!(windows) {
            shared.extend(
                [
                    "/usr/local",
                    "/opt/homebrew",
                    "/opt/homebrew/Cellar/enchi/1.0.0",
                ]
                .map(PathBuf::from),
            );
        }
        for prefix in shared {
            let exe = prefix.join("bin").join("enchi");
            let root = resolve_root(None, None, Some(home.into()), Some(&exe)).unwrap();
            assert_eq!(
                root,
                PathBuf::from(home).join(".enchi"),
                "{}",
                prefix.display()
            );
        }
    }

    #[test]
    fn the_app_from_the_macos_package_uses_the_packaged_command_line() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let contents = temp.path().join("Enchi.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::create_dir_all(contents.join("Resources")).unwrap();
        let gui = contents.join("MacOS/enchi-gui");
        std::fs::write(&gui, "gui").unwrap();
        assert_eq!(super::package_app_cli(&gui), None);
        std::fs::write(contents.join("Resources/install-source"), "pkg").unwrap();
        assert_eq!(
            super::package_app_cli(&gui),
            Some(std::path::Path::new("/usr/local/bin").join("enchi"))
        );
    }

    #[test]
    fn cli_exe_path_prefers_managed_bin_cli_over_gui_current_exe() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let root = temp.path().join(".pyenv");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("bin dir");
        let cli = bin.join(if cfg!(windows) { "enchi.exe" } else { "enchi" });
        let gui = bin.join(if cfg!(windows) {
            "enchi-gui.exe"
        } else {
            "enchi-gui"
        });
        std::fs::write(&cli, "cli").expect("cli");
        std::fs::write(&gui, "gui").expect("gui");

        let ctx = super::AppContext {
            root: root.clone(),
            dir: temp.path().join("work"),
            exe_path: gui,
            env_version: None,
            env_shell: None,
            path_env: None,
            path_ext: None,
            config: crate::config::AppConfig::default(),
        };

        assert_eq!(ctx.cli_exe_path(), cli);
    }

    #[test]
    fn cli_exe_path_never_returns_companion_when_cli_missing() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let root = temp.path().join(".pyenv");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("bin dir");
        let gui = bin.join(if cfg!(windows) {
            "enchi-gui.exe"
        } else {
            "enchi-gui"
        });
        std::fs::write(&gui, "gui").expect("gui");

        let ctx = super::AppContext {
            root: root.clone(),
            dir: temp.path().join("work"),
            exe_path: gui,
            env_version: None,
            env_shell: None,
            path_env: None,
            path_ext: None,
            config: crate::config::AppConfig::default(),
        };

        assert_eq!(
            ctx.cli_exe_path(),
            root.join("bin")
                .join(if cfg!(windows) { "enchi.exe" } else { "enchi" })
        );
    }

    #[test]
    fn default_root_is_enchi_unless_a_pyenv_native_install_is_there() {
        let home = tempfile::TempDir::new().expect("tempdir");
        assert_eq!(super::default_root(home.path()), home.path().join(".enchi"));

        // Another pyenv's folder is never used.
        std::fs::create_dir_all(home.path().join(".pyenv/libexec")).unwrap();
        assert_eq!(super::default_root(home.path()), home.path().join(".enchi"));

        let receipt = home.path().join(".pyenv/versions/3.12.1");
        std::fs::create_dir_all(&receipt).unwrap();
        std::fs::write(receipt.join(".pyenv-install.json"), "{}").unwrap();
        assert_eq!(super::default_root(home.path()), home.path().join(".pyenv"));

        std::fs::create_dir_all(home.path().join(".enchi")).unwrap();
        assert_eq!(super::default_root(home.path()), home.path().join(".enchi"));
    }

    #[test]
    fn path_with_managed_entries_prepends_missing_dirs() {
        let current = if cfg!(windows) {
            OsString::from(r"C:\Windows\System32")
        } else {
            OsString::from("/usr/bin")
        };
        let shims = PathBuf::from("/tmp/pyenv-shims");
        let bin = PathBuf::from("/tmp/pyenv-bin");
        let joined = super::path_with_managed_entries(&current, &[shims.clone(), bin.clone()]);
        let parts: Vec<_> = std::env::split_paths(&joined).collect();
        assert_eq!(parts.first(), Some(&shims));
        assert_eq!(parts.get(1), Some(&bin));
        let again = super::path_with_managed_entries(&joined, &[shims, bin]);
        assert_eq!(again, joined);
    }
}
