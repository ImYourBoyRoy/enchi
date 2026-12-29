// ./crates/enchi-core/src/installer/uninstall.rs
//! `enchi self-uninstall`: remove Enchi, its shell integration, and (only when asked) its data.
//!
//! Nothing is deleted that cannot be identified as Enchi's (see [`super::owned`]): Python runtimes
//! and environments stay unless `--remove-data` is given, hooks, plugins and unknown files always
//! stay, and the root folder goes only once it is empty. The root must look like an Enchi install
//! and may never be `/`, a home directory or one of its ancestors, or the prefix of a system
//! package. On Windows a running executable cannot delete itself, so removal is handed to a
//! temporary copy of the binary that waits for this process to exit.

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::fs_util::process_exists;
use crate::removal;

use super::layout::InstallLayout;
use super::owned::{self, Item};
use super::profile::{self, ShellKind};
use super::report::{LineSink, Reporter};
use super::user_path;

#[derive(Debug, Clone)]
pub struct SelfUninstallOptions {
    pub root: PathBuf,
    pub yes: bool,
    /// Also delete the installed Python versions, virtual environments, downloads and settings.
    /// Without it only the program files, shims and shell integration go.
    pub remove_data: bool,
    /// Leave shell profile blocks, user PATH entries, and desktop launchers in place.
    pub keep_shell_integration: bool,
    /// Remove the program files of a macOS `.pkg` install instead of the per-user root
    /// (`sudo enchi self-uninstall --system`).
    pub system: bool,
    /// Internal: this process is the detached helper finishing removal after its parent exited.
    pub finish_after_pid: Option<u32>,
    /// Describe what would be removed and change nothing.
    pub dry_run: bool,
}

impl SelfUninstallOptions {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            yes: false,
            remove_data: false,
            keep_shell_integration: false,
            system: false,
            finish_after_pid: None,
            dry_run: false,
        }
    }
}

/// Run the uninstall, streaming progress lines to `sink`.
pub fn run_self_uninstall(
    options: &SelfUninstallOptions,
    sink: LineSink<'_>,
) -> Result<(), String> {
    let mut reporter = Reporter::new(sink);
    if options.system {
        return super::system_pkg::remove_system_package(&mut reporter, options.dry_run);
    }
    let layout = InstallLayout::new(options.root.clone());
    assert_safe_root(&layout)?;
    if options.remove_data && crate::pyenv::is_pyenv_checkout(layout.root()) {
        return Err(format!(
            "enchi: `{}` also holds a pyenv checkout, whose Pythons would be deleted with Enchi's. Run `enchi self-uninstall` without --remove-data to remove only Enchi's programs.",
            layout.root().display()
        ));
    }

    if options.dry_run {
        preview_uninstall(&mut reporter, &layout, options);
        return Ok(());
    }

    if let Some(pid) = options.finish_after_pid {
        wait_for_exit(pid, Duration::from_secs(120));
        remove_files_patiently(&mut reporter, &layout, options.remove_data)?;
        schedule_helper_cleanup();
        return Ok(());
    }

    confirm(options, &layout)?;

    if !options.keep_shell_integration {
        remove_shell_integration(&mut reporter, &layout);
    }
    match super::arp::unregister(layout.root()) {
        Ok(true) => reporter.info("Removed Enchi from Apps & features."),
        Ok(false) => {}
        Err(error) => reporter.warn(&format!(
            "Could not remove the Apps & features entry: {error}"
        )),
    }
    remove_files_or_defer(&mut reporter, &layout, options)?;
    reporter.plain(&format!(
        "Uninstalled Enchi from {}.",
        layout.root().display()
    ));
    if let Some(source) = crate::current_exe()
        .ok()
        .and_then(|exe| super::source::package_source_for(&exe))
    {
        reporter.plain(&format!(
            "The enchi program itself was installed by a {source} package; remove it with: {}",
            super::source::remove_command(&source)
        ));
    }
    Ok(())
}

/// `--dry-run`: say what the uninstall would remove, without removing or changing anything.
fn preview_uninstall(
    reporter: &mut Reporter<'_>,
    layout: &InstallLayout,
    options: &SelfUninstallOptions,
) {
    reporter.plain(&format!(
        "Would uninstall Enchi from {}.",
        layout.root().display()
    ));

    if options.keep_shell_integration {
        reporter.plain("Would leave shell profiles, the user PATH, and desktop launchers alone.");
    } else {
        let mut touched_profile = false;
        if let Some(home) = profile::home_dir() {
            for (kind, path) in profile::known_profile_paths(&home) {
                if kind != ShellKind::None && profile::profile_has_block(&path) {
                    touched_profile = true;
                    reporter.plain(&format!(
                        "Would remove the Enchi block from {}",
                        path.display()
                    ));
                }
            }
        }
        if !touched_profile {
            reporter.plain("No shell profile contains an Enchi block.");
        }
        if cfg!(windows) {
            reporter.plain(
                "Would remove Enchi entries from the user PATH and clear ENCHI_ROOT / PYENV_ROOT when they point at this root.",
            );
            reporter.plain("Would remove Enchi from Apps & features.");
        }
        #[cfg(target_os = "linux")]
        if super::desktop::desktop_entry_present() {
            reporter.plain("Would remove the GUI desktop launcher and icons.");
        }
    }

    let items = planned_items(layout, options.remove_data);
    for item in &items {
        reporter.plain(&format!("Would remove {}", item.path().display()));
    }
    for path in owned::remaining(layout, &items) {
        reporter.plain(&format!("Would keep {}", path.display()));
    }
    let versions = count_versions(&layout.versions_dir());
    let venvs = count_venvs(&layout.root().join("venvs"));
    if options.remove_data {
        reporter.plain(&format!(
            "Would delete the Python versions and managed venvs listed above ({versions} version(s) and {venvs} venv(s) are under the root)."
        ));
    } else {
        reporter.plain(&format!(
            "Would keep {versions} installed Python version(s), {venvs} managed venv(s), caches, and configuration (add --remove-data to delete them)."
        ));
    }
    if let Some(source) = crate::current_exe()
        .ok()
        .and_then(|exe| super::source::package_source_for(&exe))
    {
        reporter.plain(&format!(
            "The enchi program itself was installed by a {source} package and would stay; remove it with: {}",
            super::source::remove_command(&source)
        ));
    }
    reporter.plain("Dry run: nothing was changed.");
}

fn count_entries(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0)
}

/// Leaves out an install's own working folders, which start with a dot.
fn count_versions(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                .count()
        })
        .unwrap_or(0)
}

/// Managed venvs live at `venvs/<runtime>/<name>`.
fn count_venvs(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|runtimes| {
            runtimes
                .flatten()
                .map(|runtime| count_entries(&runtime.path()))
                .sum()
        })
        .unwrap_or(0)
}

/// Refuse roots that are not plausibly a Enchi install.
fn assert_safe_root(layout: &InstallLayout) -> Result<(), String> {
    let root = layout.root();
    let depth = |path: &Path| {
        path.components()
            .filter(|component| matches!(component, Component::Normal(_)))
            .count()
    };
    let refuse = |why: &str| {
        Err(format!(
            "enchi: refusing to uninstall `{}`: {why}",
            root.display()
        ))
    };
    if !root.is_absolute() {
        return refuse("the install root must be an absolute path");
    }
    if root
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return refuse("the install root must not contain `..`");
    }
    let real = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if depth(root) < 2 || depth(&real) < 2 {
        return refuse("the path is too close to the filesystem root");
    }
    if removal::holds_home(root) {
        return refuse("it is, or contains, your home directory");
    }
    if super::source::is_package_prefix(root) {
        return refuse(
            "a system package installed Enchi there and other programs share the folder; remove the package with your package manager",
        );
    }
    if !layout.looks_like_install() {
        return refuse("it does not look like an Enchi install");
    }
    Ok(())
}

fn confirm(options: &SelfUninstallOptions, layout: &InstallLayout) -> Result<(), String> {
    if options.yes {
        return Ok(());
    }
    if !io::stdin().is_terminal() {
        return Err(
            "enchi: self-uninstall requires confirmation; rerun with `enchi self-uninstall --yes` for non-interactive use"
                .to_string(),
        );
    }
    let (question, accepted): (String, &[&str]) = if options.remove_data {
        println!(
            "WARNING: This deletes Enchi AND the Python versions, virtual environments (with every package installed in them), downloads and settings under {}. It cannot be undone.",
            layout.root().display()
        );
        ("Type `delete` to continue: ".to_string(), &["delete"])
    } else {
        println!(
            "This removes Enchi's programs, shims, and shell integration. Installed Python versions and virtual environments under {} are kept.",
            layout.root().display()
        );
        ("Continue? [y/N] ".to_string(), &["y", "yes"])
    };
    print!("{question}");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|error| format!("enchi: failed to read confirmation: {error}"))?;
    if accepted.contains(&answer.trim().to_ascii_lowercase().as_str()) {
        Ok(())
    } else {
        Err("enchi: self-uninstall cancelled".to_string())
    }
}

fn wait_for_exit(pid: u32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while process_exists(pid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(250));
    }
}

/// Profile blocks, user PATH entries, `ENCHI_ROOT`/`PYENV_ROOT`, and the Linux desktop launcher.
fn remove_shell_integration(reporter: &mut Reporter<'_>, layout: &InstallLayout) {
    if let Some(home) = profile::home_dir() {
        for (kind, path) in profile::known_profile_paths(&home) {
            if kind == ShellKind::None {
                continue;
            }
            if fs::read_to_string(&path)
                .is_ok_and(|text| profile::starts_another_install(&text, &layout.bin_dir()))
            {
                reporter.info(&format!(
                    "Left {} alone: its Enchi block starts another install.",
                    path.display()
                ));
                continue;
            }
            match profile::remove_profile_block(&path) {
                Ok(true) => reporter.info(&format!("Removed Enchi block from {}", path.display())),
                Ok(false) => {}
                Err(error) => reporter.warn(&format!(
                    "Could not clean {}: {error}. Remove the Enchi init lines by hand.",
                    path.display()
                )),
            }
        }
    }

    if cfg!(windows) {
        match user_path::remove_user_path_entries(&[layout.bin_dir(), layout.shims_dir()]) {
            Ok(true) => reporter.info("Removed Enchi entries from the user PATH."),
            Ok(false) => {}
            Err(error) => reporter.warn(&format!("Could not update the user PATH: {error}")),
        }
        for variable in [crate::brand::ROOT_ENV, crate::pyenv::ROOT_ENV] {
            if let Err(error) = user_path::clear_user_env_var_if(variable, layout.root()) {
                reporter.warn(&format!(
                    "Could not clear the user {variable} variable: {error}"
                ));
            }
        }
    }

    #[cfg(target_os = "linux")]
    if super::desktop::remove_desktop_entry(layout.root()) {
        reporter.info("Removed the GUI desktop launcher and icons.");
    }
}

/// What this uninstall deletes. The dry run prints the same list.
fn planned_items(layout: &InstallLayout, remove_data: bool) -> Vec<Item> {
    let mut items = if remove_data {
        owned::data_items(layout)
    } else {
        Vec::new()
    };
    // Programs last, so an interrupted uninstall can be run again.
    items.extend(owned::program_items(layout));
    items
}

fn remove_files(
    reporter: &mut Reporter<'_>,
    layout: &InstallLayout,
    remove_data: bool,
) -> Result<(), String> {
    for item in planned_items(layout, remove_data) {
        item.remove().map_err(|error| {
            format!("enchi: failed to remove {}: {error}", item.path().display())
        })?;
        if matches!(item, Item::Tree { .. }) {
            reporter.info(&format!("Removed {}", item.path().display()));
        }
    }
    owned::prune_empty(layout);
    let kept = owned::remaining(layout, &[]);
    if !kept.is_empty() {
        reporter.plain(&format!(
            "Left in place under {} (delete these yourself if you no longer want them):",
            layout.root().display()
        ));
        for path in kept {
            reporter.plain(&format!("  {}", path.display()));
        }
    }
    Ok(())
}

/// Used by the detached helper: the parent has just exited and antivirus or the indexer may
/// still hold files, so keep trying for up to a minute before giving up.
fn remove_files_patiently(
    reporter: &mut Reporter<'_>,
    layout: &InstallLayout,
    remove_data: bool,
) -> Result<(), String> {
    const ATTEMPTS: u32 = 30;
    let mut attempt = 1;
    loop {
        match remove_files(reporter, layout, remove_data) {
            Ok(()) => return Ok(()),
            Err(error) if attempt >= ATTEMPTS => return Err(error),
            Err(error) => {
                reporter.warn(&format!("{error} (attempt {attempt}/{ATTEMPTS}; retrying)"));
                thread::sleep(Duration::from_secs(2));
                attempt += 1;
            }
        }
    }
}

#[cfg(unix)]
fn remove_files_or_defer(
    reporter: &mut Reporter<'_>,
    layout: &InstallLayout,
    options: &SelfUninstallOptions,
) -> Result<(), String> {
    // Unlinking a running executable is fine on POSIX.
    remove_files(reporter, layout, options.remove_data)
}

#[cfg(not(unix))]
fn remove_files_or_defer(
    reporter: &mut Reporter<'_>,
    layout: &InstallLayout,
    options: &SelfUninstallOptions,
) -> Result<(), String> {
    use std::process::{Command, Stdio};

    use crate::process::EnchiCommandExt;

    let current = crate::current_exe()
        .map_err(|error| format!("enchi: cannot locate this executable: {error}"))?;
    let helper_dir = std::env::temp_dir().join(format!("enchi-uninstall-{}", std::process::id()));
    fs::create_dir_all(&helper_dir)
        .map_err(|error| format!("enchi: failed to create uninstall helper directory: {error}"))?;
    let helper = helper_dir.join(
        current
            .file_name()
            .map(|name| name.to_os_string())
            .unwrap_or_else(|| crate::brand::exe_name(crate::brand::CLI).into()),
    );
    fs::copy(&current, &helper)
        .map_err(|error| format!("enchi: failed to stage the uninstall helper: {error}"))?;

    // The helper outlives this process, so its output goes to a log next to it. The directory is
    // deleted when the removal succeeds; if it fails, the log is left behind to explain why.
    let log_path = helper_dir.join("uninstall.log");
    let log = fs::File::create(&log_path)
        .map_err(|error| format!("enchi: cannot create the uninstall log: {error}"))?;
    let log_err = log
        .try_clone()
        .map_err(|error| format!("enchi: cannot open the uninstall log: {error}"))?;

    let mut command = Command::new(&helper);
    command
        .headless()
        .arg("self-uninstall")
        .arg("--yes")
        .arg("--finish-after-pid")
        .arg(std::process::id().to_string())
        .env("ENCHI_ROOT", layout.root())
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    if options.remove_data {
        command.arg("--remove-data");
    }
    command
        .spawn()
        .map_err(|error| format!("enchi: failed to launch the uninstall helper: {error}"))?;
    reporter.info("Program files will be removed as soon as this process exits.");
    reporter.plain(&format!(
        "Started Enchi uninstallation for install root {}.",
        layout.root().display()
    ));
    Ok(())
}

/// Windows only: once removal is finished, delete the helper's own temporary copy.
fn schedule_helper_cleanup() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        use crate::process::EnchiCommandExt;

        let Ok(current) = crate::current_exe() else {
            return;
        };
        let Some(dir) = current.parent() else {
            return;
        };
        let is_helper_dir = dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("enchi-uninstall-"));
        if !is_helper_dir {
            return;
        }
        let _ = Command::new("cmd")
            .headless()
            .raw_arg(format!(
                "/C ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"",
                dir.display()
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

#[cfg(test)]
mod tests;
