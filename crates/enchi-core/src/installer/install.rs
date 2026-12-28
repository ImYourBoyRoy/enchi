// ./crates/enchi-core/src/installer/install.rs
//! `enchi self-install`: install the binaries that sit next to the running executable (or at
//! explicit paths) into a portable root, wire up shells/PATH, refresh shims, and verify the result.
//!
//! This is the single install implementation. The network bootstrap scripts, the self-updater, the
//! Python bootstrap package, Homebrew, and the GUI all end up here.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::process::{EnchiCommandExt, command_on_path};

use super::binaries::{
    BinaryInstall, install_binary, retire_binary, sweep_replaced_binaries, windows_wrapper_files,
};
use super::layout::{CLI_BINARY, GUI_BINARY, InstallLayout, MCP_BINARY, executable_file_name};
use super::profile::{self, ProfileUpdate, ShellKind};
use super::report::{LineSink, Reporter, utc_stamp};
use super::user_path;
use crate::fs_util::process_exists;

/// Whether to install PowerShell 7 with winget when it is missing (Windows only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerShell7Mode {
    /// Install without asking when `yes` is set, ask when interactive, otherwise skip.
    Auto,
    Always,
    Never,
}

impl PowerShell7Mode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Some(Self::Auto),
            "true" | "yes" | "1" | "on" | "always" => Some(Self::Always),
            "false" | "no" | "0" | "off" | "never" => Some(Self::Never),
            _ => None,
        }
    }
}

/// Everything `enchi self-install` can be told.
#[derive(Debug, Clone)]
pub struct SelfInstallOptions {
    /// Directory holding the binaries to install (default: the running executable's directory).
    pub source_dir: Option<PathBuf>,
    pub source_cli: Option<PathBuf>,
    pub source_mcp: Option<PathBuf>,
    pub source_gui: Option<PathBuf>,
    pub install_root: PathBuf,
    pub shell: ShellKind,
    /// Windows: add `bin` and `shims` to the persistent user PATH.
    pub add_to_user_path: bool,
    pub update_shell_profile: bool,
    pub refresh_shims: bool,
    pub force: bool,
    pub yes: bool,
    pub log_path: Option<PathBuf>,
    pub install_powershell7: PowerShell7Mode,
    /// Wait for this process to exit first (used when the updater hands over from a running app).
    pub wait_for_pid: Option<u32>,
    /// Start the installed GUI once the install succeeds.
    pub relaunch_gui: bool,
    /// Describe what would be installed and change nothing.
    pub dry_run: bool,
    /// After installing, offer to migrate a previous pyenv-native or pyenv setup.
    pub offer_migration: bool,
}

impl SelfInstallOptions {
    pub fn new(install_root: impl Into<PathBuf>) -> Self {
        Self {
            source_dir: None,
            source_cli: None,
            source_mcp: None,
            source_gui: None,
            install_root: install_root.into(),
            shell: ShellKind::detect(),
            add_to_user_path: true,
            update_shell_profile: true,
            refresh_shims: true,
            force: false,
            yes: false,
            log_path: None,
            install_powershell7: PowerShell7Mode::Auto,
            wait_for_pid: None,
            relaunch_gui: false,
            dry_run: false,
            offer_migration: true,
        }
    }
}

/// Result of a successful install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfInstallOutcome {
    pub layout: InstallLayout,
    pub log_path: PathBuf,
    /// Profile files that were created or changed.
    pub profiles_changed: Vec<PathBuf>,
}

#[derive(Debug)]
struct Sources {
    cli: PathBuf,
    mcp: Option<PathBuf>,
    gui: Option<PathBuf>,
}

fn tr(key: &str, args: &[(&str, &str)]) -> String {
    let map: HashMap<String, String> = args
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    crate::i18n::format_message(key, &map)
}

/// Run the install, streaming progress lines to `sink`.
pub fn run_self_install(
    options: &SelfInstallOptions,
    sink: LineSink<'_>,
) -> Result<SelfInstallOutcome, String> {
    let mut reporter = Reporter::new(sink);
    install_with_reporter(options, &mut reporter)
}

fn install_with_reporter(
    options: &SelfInstallOptions,
    reporter: &mut Reporter<'_>,
) -> Result<SelfInstallOutcome, String> {
    if let Some(pid) = options.wait_for_pid {
        wait_for_exit(pid, Duration::from_secs(120));
    }

    let sources = resolve_sources(options)?;
    let layout = InstallLayout::new(normalize_root(&options.install_root)?);
    let installed_exe = layout.cli_exe();

    assert_root_state(options, &layout)?;
    assert_root_access(&layout)?;
    warn_about_other_enchi(reporter, &layout);

    let log_path = options.log_path.clone().unwrap_or_else(|| {
        layout
            .logs_dir()
            .join(format!("install-{}.log", utc_stamp()))
    });

    print_summary(reporter, options, &sources, &layout, &log_path);
    if options.dry_run {
        preview_install(reporter, options, &sources, &layout);
        return Ok(SelfInstallOutcome {
            layout,
            log_path,
            profiles_changed: Vec::new(),
        });
    }
    confirm(options)?;

    // Nothing is written to disk until the install is confirmed.
    reporter.attach_log(&log_path).map_err(|error| {
        format!(
            "enchi: cannot write install log {}: {error}",
            log_path.display()
        )
    })?;

    maybe_install_powershell7(reporter, options);

    reporter.info(&tr(
        "install-installing",
        &[("path", &layout.root().display().to_string())],
    ));
    for dir in layout.managed_dirs() {
        fs::create_dir_all(&dir)
            .map_err(|error| format!("enchi: cannot create {}: {error}", dir.display()))?;
    }
    sweep_replaced_binaries(&layout.bin_dir());

    copy_share_assets(reporter, &sources, &layout);
    install_binaries(reporter, &sources, &layout)?;
    if cfg!(windows) {
        write_windows_wrappers(reporter, &layout, sources.mcp.is_some())?;
    }

    #[cfg(target_os = "linux")]
    if sources.gui.is_some() {
        match super::desktop::install_desktop_entry(&layout) {
            Ok(lines) => {
                for line in lines {
                    reporter.info(&line);
                }
            }
            Err(error) => reporter.warn(&format!(
                "Could not install the GUI desktop launcher ({error}); the app menu entry may be missing."
            )),
        }
    }

    let mut profiles_changed = configure_shells(reporter, options, &layout);
    // A block fenced with the pyenv-native markers is ours: bring it up to date even when this run
    // was told not to touch profiles (the pyenv-native updater always says so).
    for path in migrate_legacy_profiles(reporter, &layout) {
        if !profiles_changed.contains(&path) {
            profiles_changed.push(path);
        }
    }

    if options.refresh_shims {
        run_checked(&installed_exe, layout.root(), &["rehash"])
            .map_err(|error| format!("enchi: rehash failed after install: {error}"))?;
        reporter.info("Refreshed shims.");
    }

    run_sanity_checks(reporter, &layout, &sources)?;
    // Only after profiles and shims point at `enchi`, and it has been seen to run.
    remove_native_aliases(reporter, &layout);
    rename_hook_folder(reporter, &layout);

    match super::arp::register(&layout, env!("CARGO_PKG_VERSION")) {
        Ok(true) => reporter.info("Registered Enchi in Apps & features."),
        Ok(false) => {}
        Err(error) => reporter.warn(&format!(
            "Could not register Enchi in Apps & features: {error}"
        )),
    }

    sweep_replaced_binaries(&layout.bin_dir());
    if !options.yes && !options.force {
        crate::preflight::offer_build_packages();
    }
    finish(reporter, options, &layout, &log_path, &profiles_changed);
    offer_migration(reporter, options, &layout);

    if options.relaunch_gui && layout.gui_exe().is_file() {
        relaunch_gui(reporter, &layout);
    }

    Ok(SelfInstallOutcome {
        layout,
        log_path,
        profiles_changed,
    })
}

/// `--dry-run`: list what the install would create, copy and edit. Reads only.
fn preview_install(
    reporter: &mut Reporter<'_>,
    options: &SelfInstallOptions,
    sources: &Sources,
    layout: &InstallLayout,
) {
    let missing: Vec<String> = layout
        .managed_dirs()
        .iter()
        .filter(|dir| !dir.exists())
        .map(|dir| dir.display().to_string())
        .collect();
    if missing.is_empty() {
        reporter.plain("Would reuse the existing directories under the install root.");
    } else {
        reporter.plain(&format!("Would create: {}", missing.join(", ")));
    }

    let mut binaries = vec![layout.cli_exe().display().to_string()];
    if sources.mcp.is_some() {
        binaries.push(layout.mcp_exe().display().to_string());
    }
    if sources.gui.is_some() {
        binaries.push(layout.gui_exe().display().to_string());
    }
    reporter.plain(&format!("Would install: {}", binaries.join(", ")));

    if !native_alias_files(layout).is_empty() {
        reporter.plain(
            "Would remove the pyenv, pyenv-mcp and pyenv-gui commands pyenv-native installed.",
        );
    }

    if options.update_shell_profile && options.shell.has_profile() {
        let target =
            profile::home_dir().and_then(|home| profile::profile_path(options.shell, &home));
        match target {
            Some(path) if profile::profile_has_block(&path) => reporter.plain(&format!(
                "Would update the Enchi block in {}",
                path.display()
            )),
            Some(path) => reporter.plain(&format!(
                "Would add the Enchi init block to {}",
                path.display()
            )),
            None => reporter.plain("Would add the Enchi init block to your shell profile."),
        }
    } else {
        reporter.plain("Would leave shell profiles alone.");
    }
    if cfg!(windows) && options.add_to_user_path {
        reporter.plain("Would add bin and shims to the user PATH.");
    }
    #[cfg(target_os = "linux")]
    if sources.gui.is_some() {
        reporter.plain("Would install the GUI desktop launcher and icons.");
    }
    if options.refresh_shims {
        reporter.plain("Would refresh shims and run sanity checks.");
    }
    reporter.plain("Dry run: nothing was changed.");
}

fn wait_for_exit(pid: u32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while process_exists(pid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(250));
    }
}

fn normalize_root(root: &Path) -> Result<PathBuf, String> {
    let text = root.to_string_lossy();
    let expanded = if text == "~" || text.starts_with("~/") || text.starts_with("~\\") {
        let home = profile::home_dir()
            .ok_or_else(|| "enchi: cannot expand `~` without a home directory".to_string())?;
        home.join(text[1..].trim_start_matches(['/', '\\']))
    } else {
        root.to_path_buf()
    };
    if expanded.as_os_str().is_empty() {
        return Err("enchi: the install root cannot be empty".to_string());
    }
    if expanded.is_absolute() {
        Ok(expanded)
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(expanded))
            .map_err(|error| format!("enchi: cannot resolve the install root: {error}"))
    }
}

fn resolve_sources(options: &SelfInstallOptions) -> Result<Sources, String> {
    let source_dir = match &options.source_dir {
        Some(dir) => dir.clone(),
        None => crate::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .ok_or_else(|| {
                "enchi: cannot determine where the installer binaries are".to_string()
            })?,
    };
    let pick = |explicit: &Option<PathBuf>, base: &str| -> Option<PathBuf> {
        let candidate = explicit
            .clone()
            .unwrap_or_else(|| source_dir.join(executable_file_name(base)));
        candidate.is_file().then_some(candidate)
    };

    let cli = pick(&options.source_cli, CLI_BINARY).ok_or_else(|| {
        format!(
            "enchi: source binary `{}` was not found in {}. Pass --source-dir or --source-path.",
            executable_file_name(CLI_BINARY),
            source_dir.display()
        )
    })?;
    Ok(Sources {
        cli,
        mcp: pick(&options.source_mcp, MCP_BINARY),
        gui: pick(&options.source_gui, GUI_BINARY),
    })
}

/// Releases before 1.0 read hooks from `pyenv.d`; keep a person's hooks running.
fn rename_hook_folder(reporter: &mut Reporter<'_>, layout: &InstallLayout) {
    let root = layout.root();
    let (old, new) = (root.join("pyenv.d"), root.join("enchi.d"));
    if !old.is_dir() || new.exists() || crate::pyenv::is_pyenv_checkout(root) {
        return;
    }
    match fs::rename(&old, &new) {
        Ok(()) => reporter.warn(&format!(
            "Hooks are read from `enchi.d` now, so `{}` was renamed to `{}`. Plugin commands are called `enchi-<name>`.",
            old.display(),
            new.display()
        )),
        Err(error) => reporter.warn(&format!(
            "Hooks are read from `enchi.d` now; rename `{}` yourself ({error}).",
            old.display()
        )),
    }
}

fn assert_root_state(options: &SelfInstallOptions, layout: &InstallLayout) -> Result<(), String> {
    // Another pyenv's folder is never installed into, whatever the flags say.
    let root = layout.root();
    if !crate::pyenv::is_enchi_root(root)
        && (crate::pyenv::is_pyenv_checkout(root) || root.join("pyenv-win").is_dir())
    {
        return Err(format!(
            "enchi: `{}` belongs to pyenv, so Enchi will not install into it. Install into ~/.enchi (the default), then run `enchi migrate` to bring your Pythons across.",
            root.display()
        ));
    }
    if layout.cli_exe().exists() || !layout.root().is_dir() || options.force || options.yes {
        return Ok(());
    }
    let has_foreign_content = fs::read_dir(layout.root())
        .map(|entries| entries.flatten().any(|entry| entry.file_name() != "logs"))
        .unwrap_or(false);
    if has_foreign_content {
        return Err(format!(
            "enchi: install root `{}` already exists and is not empty. Re-run with --force or choose a different --install-root.",
            layout.root().display()
        ));
    }
    Ok(())
}

/// Fail early, before asking for confirmation, when the root cannot be written. Probes the root
/// (or its nearest existing ancestor) without creating anything.
fn assert_root_access(layout: &InstallLayout) -> Result<(), String> {
    let mut anchor = layout.root();
    while !anchor.exists() {
        match anchor.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => anchor = parent,
            _ => break,
        }
    }
    let probe = anchor.join(format!(".enchi-write-test-{}", std::process::id()));
    match fs::write(&probe, b"") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Err(format!(
            "enchi: install root `{}` requires elevated permissions. Choose a user-writable --install-root.",
            layout.root().display()
        )),
        Err(error) => Err(format!(
            "enchi: cannot use install root `{}`: {error}",
            layout.root().display()
        )),
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    let file = executable_file_name(name);
    env::split_paths(&paths)
        .map(|dir| dir.join(&file))
        .find(|candidate| candidate.is_file())
}

fn warn_about_other_enchi(reporter: &mut Reporter<'_>, layout: &InstallLayout) {
    let Some(existing) = find_on_path(CLI_BINARY) else {
        return;
    };
    if !existing.starts_with(layout.bin_dir()) {
        reporter.warn(&format!(
            "A different enchi command is already discoverable at `{}`. Restart your shell after install and verify PATH ordering.",
            existing.display()
        ));
    }
}

fn print_summary(
    reporter: &mut Reporter<'_>,
    options: &SelfInstallOptions,
    sources: &Sources,
    layout: &InstallLayout,
    log_path: &Path,
) {
    let optional = |path: &Option<PathBuf>| {
        path.as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<not found>".to_string())
    };
    let profile_effective = options.update_shell_profile && options.shell.has_profile();
    reporter.plain("");
    reporter.plain(&tr("install-summary-title", &[]));
    reporter.plain("============================");
    reporter.plain(&format!("source binary : {}", sources.cli.display()));
    reporter.plain(&format!("source mcp    : {}", optional(&sources.mcp)));
    reporter.plain(&format!("source gui    : {}", optional(&sources.gui)));
    reporter.plain(&format!("install root  : {}", layout.root().display()));
    reporter.plain(&format!("installed exe : {}", layout.cli_exe().display()));
    reporter.plain(&format!("shell         : {}", options.shell.as_str()));
    reporter.plain(&format!("profile update: {profile_effective}"));
    if cfg!(windows) {
        reporter.plain(&format!("user PATH     : {}", options.add_to_user_path));
    }
    reporter.plain(&format!("refresh shims : {}", options.refresh_shims));
    reporter.plain(&format!("force         : {}", options.force));
    reporter.plain(&format!("log path      : {}", log_path.display()));
    reporter.plain("");
    reporter.plain(&tr("install-summary-blurb", &[]));
    reporter.plain(&tr("install-summary-blurb-detail", &[]));
    reporter.plain(&tr(
        if profile_effective {
            "install-profile-yes"
        } else {
            "install-profile-no"
        },
        &[],
    ));
    reporter.plain("");
}

fn confirm(options: &SelfInstallOptions) -> Result<(), String> {
    if options.yes || options.force {
        return Ok(());
    }
    if !io::stdin().is_terminal() {
        return Err(tr("install-need-yes", &[]));
    }
    print!("{} ", tr("install-continue", &[]));
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|error| format!("enchi: failed to read confirmation: {error}"))?;
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => Err(tr("install-cancelled", &[])),
    }
}

fn maybe_install_powershell7(reporter: &mut Reporter<'_>, options: &SelfInstallOptions) {
    if !cfg!(windows) || command_on_path("pwsh") {
        return;
    }
    if !command_on_path("winget") {
        reporter.warn(
            "PowerShell 7 (pwsh) is not installed and winget was not found. Install later with: winget install --id Microsoft.PowerShell",
        );
        return;
    }
    let install = match options.install_powershell7 {
        PowerShell7Mode::Always => true,
        PowerShell7Mode::Never => false,
        PowerShell7Mode::Auto if options.yes || options.force => true,
        PowerShell7Mode::Auto => ask_to_install_powershell7(),
    };
    if !install {
        reporter.warn(
            "Skipping PowerShell 7 install. You can run: winget install --id Microsoft.PowerShell",
        );
        return;
    }
    reporter.info("Installing PowerShell 7 via winget (Microsoft.PowerShell)...");
    let status = Command::new("winget")
        .headless()
        .args([
            "install",
            "--id",
            "Microsoft.PowerShell",
            "-e",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ])
        .status();
    match status {
        Ok(status) if status.success() => reporter.info("Installed PowerShell 7."),
        Ok(status) => reporter.warn(&format!(
            "winget could not install PowerShell 7 (exit {:?}); continuing without it.",
            status.code()
        )),
        Err(error) => reporter.warn(&format!(
            "Could not run winget ({error}); continuing without PowerShell 7."
        )),
    }
}

fn ask_to_install_powershell7() -> bool {
    if !io::stdin().is_terminal() {
        return false;
    }
    print!("PowerShell 7 is recommended for Enchi. Install with winget now? [Y/n] ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    !matches!(answer.trim().to_ascii_lowercase().as_str(), "n" | "no")
}

fn copy_share_assets(reporter: &mut Reporter<'_>, sources: &Sources, layout: &InstallLayout) {
    let Some(source_share) = sources.cli.parent().map(|dir| dir.join("share")) else {
        return;
    };
    if !source_share.is_dir() || source_share == layout.share_dir() {
        return;
    }
    match copy_dir_recursive(&source_share, &layout.share_dir()) {
        Ok(()) => reporter.info(&format!(
            "Installed desktop integration assets into {}",
            layout.share_dir().display()
        )),
        Err(error) => reporter.warn(&format!("Could not copy desktop assets: {error}")),
    }
}

fn copy_dir_recursive(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn install_one(
    reporter: &mut Reporter<'_>,
    label: &str,
    source: &Path,
    destination: PathBuf,
) -> Result<(), String> {
    match install_binary(source, &destination) {
        Ok(BinaryInstall::Installed) => {
            reporter.info(&format!("Installed {label} into {}", destination.display()));
            Ok(())
        }
        Ok(BinaryInstall::AlreadyInPlace) => {
            reporter.info(&format!(
                "{label} is already in place at {}",
                destination.display()
            ));
            Ok(())
        }
        Err(error) => Err(format!(
            "enchi: failed to install {label} to {}: {error}",
            destination.display()
        )),
    }
}

fn install_binaries(
    reporter: &mut Reporter<'_>,
    sources: &Sources,
    layout: &InstallLayout,
) -> Result<(), String> {
    install_one(reporter, "enchi", &sources.cli, layout.cli_exe())?;
    match &sources.mcp {
        Some(mcp) => install_one(
            reporter,
            "the MCP server (enchi-mcp)",
            mcp,
            layout.mcp_exe(),
        )?,
        None => {
            reporter.warn("enchi-mcp source binary was not found; installing the enchi CLI only.")
        }
    }
    if let Some(gui) = &sources.gui {
        install_one(
            reporter,
            "the GUI companion (enchi-gui)",
            gui,
            layout.gui_exe(),
        )?;
    }
    Ok(())
}

/// The `pyenv`, `pyenv-mcp` and `pyenv-gui` files pyenv-native put in this root's `bin`. A symlink
/// is left alone: in a pyenv checkout `bin/pyenv` is that project's own.
fn native_alias_files(layout: &InstallLayout) -> Vec<PathBuf> {
    let mut names: Vec<String> = crate::pyenv::NATIVE_ALIASES
        .iter()
        .map(|name| executable_file_name(name))
        .collect();
    if cfg!(windows) {
        for name in crate::pyenv::NATIVE_ALIASES {
            names.push(format!("{name}.cmd"));
            names.push(format!("{name}.ps1"));
        }
        names.push("pyenv-init.cmd".to_string());
    }
    names
        .into_iter()
        .map(|name| layout.bin_dir().join(name))
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))
        .collect()
}

fn remove_native_aliases(reporter: &mut Reporter<'_>, layout: &InstallLayout) {
    let mut removed = Vec::new();
    for path in native_alias_files(layout) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        match retire_binary(&path) {
            Ok(()) => removed.push(name),
            Err(error) => reporter.warn(&format!("Could not remove `{name}`: {error}")),
        }
    }
    if !removed.is_empty() {
        reporter.warn(&format!(
            "Removed the old pyenv-native commands ({}). Use `enchi` from now on. MCP client settings that start `pyenv-mcp` must be changed: `enchi-mcp print-config` shows the new entry.",
            removed.join(", ")
        ));
    }
}

/// Offer to bring a previous setup across: a pyenv-native root (moved) or a pyenv install
/// (imported). Asks only at a terminal and never does it on its own.
fn offer_migration(
    reporter: &mut Reporter<'_>,
    options: &SelfInstallOptions,
    layout: &InstallLayout,
) {
    if !options.offer_migration {
        return;
    }
    let root = layout.root();
    let moving = root
        .file_name()
        .is_some_and(|name| name == crate::pyenv::DEFAULT_ROOT_DIR);
    let found = if moving {
        None
    } else {
        crate::pyenv::detect(
            root,
            profile::home_dir().as_deref(),
            env::var_os(crate::pyenv::ROOT_ENV),
        )
    };
    let question = match &found {
        Some(found) => {
            reporter.plain("");
            reporter.info(&format!(
                "pyenv found at {} with {} Python version(s) and {} virtual environment(s).",
                found.root.display(),
                found.runtimes.len(),
                found.venvs.len()
            ));
            "Install the same Pythons and environments in Enchi? pyenv itself is not changed."
        }
        None if moving => {
            reporter.plain("");
            reporter.info(&format!(
                "This install still lives in {}, from before the rename.",
                root.display()
            ));
            "Move it to ~/.enchi now? Pythons are reinstalled and environments rebuilt."
        }
        None => return,
    };
    // `--yes` confirms the install, not this: it is offered again as a command to run.
    if options.yes || options.force || !io::stdin().is_terminal() {
        reporter
            .info("Run `enchi migrate` to see the plan. Nothing changes until you add --apply.");
        return;
    }
    let exe = layout.cli_exe();
    let run = |args: &[&str]| {
        Command::new(&exe)
            .env("ENCHI_ROOT", root)
            .args(args)
            .status()
            .is_ok_and(|status| status.success())
    };
    if !run(&["migrate"]) {
        return;
    }
    print!("{question} [y/N] ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer).is_err()
        || !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    {
        reporter.info("Skipped. `enchi migrate` shows the plan again whenever you want it.");
        return;
    }
    if !run(&["migrate", "--apply"]) {
        reporter
            .warn("The migration did not finish. Run `enchi migrate --apply` again to continue.");
    }
}

/// Rewrite profile blocks that still carry the pyenv-native markers. Only existing blocks are
/// touched; nothing is added to a profile that did not have one.
fn migrate_legacy_profiles(reporter: &mut Reporter<'_>, layout: &InstallLayout) -> Vec<PathBuf> {
    let Some(home) = profile::home_dir() else {
        return Vec::new();
    };
    let mut changed = Vec::new();
    for (kind, path) in profile::known_profile_paths(&home) {
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        if !profile::has_legacy_block(&content) {
            continue;
        }
        match profile::apply_profile_block(kind, &path, &layout.cli_exe(), &layout.bin_dir()) {
            Ok(ProfileUpdate::Unchanged | ProfileUpdate::AlreadyConfigured) => {}
            Ok(_) => {
                reporter.info(&format!(
                    "Moved the shell profile block in {} to the Enchi markers.",
                    path.display()
                ));
                changed.push(path);
            }
            Err(error) => reporter.warn(&format!(
                "Could not update the pyenv-native block in {}: {error}",
                path.display()
            )),
        }
    }
    changed
}

fn write_windows_wrappers(
    reporter: &mut Reporter<'_>,
    layout: &InstallLayout,
    include_mcp: bool,
) -> Result<(), String> {
    for (name, contents) in windows_wrapper_files(include_mcp) {
        let path = layout.bin_dir().join(name);
        fs::write(&path, contents)
            .map_err(|error| format!("enchi: cannot write {}: {error}", path.display()))?;
    }
    reporter.info(&format!(
        "Installed command wrappers into {}",
        layout.bin_dir().display()
    ));
    Ok(())
}

/// PATH and shell-profile integration. Failures here are warnings: the binaries are installed
/// and usable, and the user can finish integration with `enchi self-install` or by hand.
fn configure_shells(
    reporter: &mut Reporter<'_>,
    options: &SelfInstallOptions,
    layout: &InstallLayout,
) -> Vec<PathBuf> {
    let mut changed = Vec::new();

    if cfg!(windows) && options.add_to_user_path {
        match user_path::add_user_path_entries(&[layout.bin_dir(), layout.shims_dir()]) {
            Ok(true) => {
                reporter.info("Updated user PATH to include the install bin and shims directories.")
            }
            Ok(false) => {
                reporter.info("User PATH already includes the install bin and shims directories.")
            }
            Err(error) => reporter.warn(&format!("Could not update the user PATH: {error}")),
        }
    }

    if !options.update_shell_profile || !options.shell.has_profile() {
        if options.add_to_user_path && !cfg!(windows) {
            reporter.warn(
                "Persistent PATH integration on POSIX systems happens through your shell profile. Add the install bin directory to PATH manually if needed.",
            );
        }
        return changed;
    }

    let Some(home) = profile::home_dir() else {
        reporter.warn("Could not resolve the home directory; skipping shell profile update.");
        return changed;
    };

    let mut targets = Vec::new();
    if let Some(path) = profile::profile_path(options.shell, &home) {
        targets.push((options.shell, path));
    }
    if cfg!(windows) && options.shell == ShellKind::Pwsh {
        targets.push((
            ShellKind::Pwsh,
            profile::powershell_profile_path(&home, false),
        ));
    }

    for (kind, path) in targets {
        match profile::apply_profile_block(kind, &path, &layout.cli_exe(), &layout.bin_dir()) {
            Ok(ProfileUpdate::Unchanged) => {
                reporter.info(&format!(
                    "Shell profile already current: {}",
                    path.display()
                ));
            }
            Ok(ProfileUpdate::AlreadyConfigured) => reporter.info(&format!(
                "Shell profile {} already initialises Enchi; left unchanged.",
                path.display()
            )),
            Ok(_) => {
                reporter.info(&format!("Updated shell profile at {}", path.display()));
                changed.push(path);
            }
            Err(error) => reporter.warn(&format!(
                "Could not update the shell profile {}: {error}",
                path.display()
            )),
        }
    }
    changed
}

fn run_checked(exe: &Path, root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(exe)
        .headless()
        .env("ENCHI_ROOT", root)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run {}: {error}", exe.display()))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    if output.status.success() {
        Ok(text(&output.stdout))
    } else {
        let stderr = text(&output.stderr);
        let stdout = text(&output.stdout);
        Err(format!(
            "exit {:?}: {}",
            output.status.code(),
            [stderr, stdout]
                .into_iter()
                .find(|part| !part.is_empty())
                .unwrap_or_default()
        ))
    }
}

fn sanity_check(
    reporter: &mut Reporter<'_>,
    root: &Path,
    name: &str,
    exe: &Path,
    args: &[&str],
) -> Result<(), String> {
    match run_checked(exe, root, args) {
        Ok(output) => {
            match output.lines().next().filter(|line| !line.is_empty()) {
                Some(first) => reporter.info(&format!("Sanity check passed: {name} -> {first}")),
                None => reporter.info(&format!("Sanity check passed: {name}")),
            }
            Ok(())
        }
        Err(error) => {
            reporter.error(&format!("Sanity check failed: {name}"));
            reporter.plain(&error);
            Err(format!("Sanity check failed: {name}: {error}"))
        }
    }
}

fn run_sanity_checks(
    reporter: &mut Reporter<'_>,
    layout: &InstallLayout,
    sources: &Sources,
) -> Result<(), String> {
    let root = layout.root();
    let exe = layout.cli_exe();
    sanity_check(reporter, root, "enchi --version", &exe, &["--version"])?;
    sanity_check(reporter, root, "enchi root", &exe, &["root"])?;
    sanity_check(reporter, root, "enchi commands", &exe, &["commands"])?;
    if sources.mcp.is_some() {
        sanity_check(
            reporter,
            root,
            "enchi-mcp guide",
            &layout.mcp_exe(),
            &["guide"],
        )?;
    }
    if sources.gui.is_some() {
        if layout.gui_exe().is_file() {
            reporter.info(&format!(
                "Sanity check passed: enchi-gui exists at {}",
                layout.gui_exe().display()
            ));
        } else {
            reporter.error("Sanity check failed: enchi-gui was not installed");
            return Err("Sanity check failed: enchi-gui was not installed".to_string());
        }
    } else {
        reporter.warn(
            "enchi-gui was not installed; GUI features stay unavailable until a GUI bundle is installed.",
        );
    }
    Ok(())
}

fn finish(
    reporter: &mut Reporter<'_>,
    options: &SelfInstallOptions,
    layout: &InstallLayout,
    log_path: &Path,
    profiles_changed: &[PathBuf],
) {
    reporter.info("Install completed successfully.");
    reporter.plain(&tr("install-done", &[]));
    reporter.plain("");
    reporter.plain(&tr(
        "install-installed-to",
        &[("path", &layout.root().display().to_string())],
    ));
    reporter.plain(&tr(
        "install-installed-command",
        &[("path", &layout.cli_exe().display().to_string())],
    ));
    if layout.mcp_exe().is_file() {
        let mcp = layout.mcp_exe().display().to_string();
        reporter.plain(&tr("install-installed-mcp", &[("path", &mcp)]));
        reporter.plain(&tr(
            "install-mcp-helper",
            &[("command", &format!("{mcp} print-config"))],
        ));
    }
    if layout.gui_exe().is_file() {
        reporter.plain(&tr(
            "install-installed-gui",
            &[("path", &layout.gui_exe().display().to_string())],
        ));
    }
    reporter.plain(&tr(
        "install-log-file",
        &[("path", &log_path.display().to_string())],
    ));

    if options.shell == ShellKind::Cmd {
        reporter.plain(&format!(
            "CMD note: run '{}\\enchi-init.cmd' in each interactive CMD session, or wire it into your preferred startup flow.",
            layout.bin_dir().display()
        ));
    }
    if cfg!(windows) && options.add_to_user_path {
        reporter.plain("PATH note: restart your shell to pick up the updated user PATH.");
    }
    if let Some(hint) =
        profile::current_shell_hint(options.shell, &layout.cli_exe(), &layout.bin_dir())
    {
        reporter.plain("");
        reporter
            .warn("This installer ran in its own process and cannot modify an already-open shell.");
        reporter.info("To use Enchi in your current shell right now, run:");
        reporter.plain(&hint);
    }
    if let Some(profile_path) = profiles_changed.first() {
        let reload = if options.shell == ShellKind::Fish {
            "source"
        } else {
            "."
        };
        reporter.info(&format!(
            "Or reload your profile instead: {reload} {}",
            profile_path.display()
        ));
    }
}

fn relaunch_gui(reporter: &mut Reporter<'_>, layout: &InstallLayout) {
    match Command::new(layout.gui_exe())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => reporter.info("Relaunched the GUI."),
        Err(error) => reporter.warn(&format!("Could not relaunch the GUI: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_powershell7_modes() {
        assert_eq!(PowerShell7Mode::parse("auto"), Some(PowerShell7Mode::Auto));
        assert_eq!(
            PowerShell7Mode::parse("TRUE"),
            Some(PowerShell7Mode::Always)
        );
        assert_eq!(PowerShell7Mode::parse("off"), Some(PowerShell7Mode::Never));
        assert_eq!(PowerShell7Mode::parse("maybe"), None);
    }

    #[test]
    fn expands_tilde_and_rejects_empty_roots() {
        assert!(normalize_root(Path::new("")).is_err());
        let absolute = if cfg!(windows) {
            "C:\\pyenv"
        } else {
            "/opt/pyenv"
        };
        assert_eq!(
            normalize_root(Path::new(absolute)).unwrap(),
            Path::new(absolute)
        );
        if let Some(home) = profile::home_dir() {
            assert_eq!(normalize_root(Path::new("~/x")).unwrap(), home.join("x"));
        }
    }

    #[test]
    fn missing_primary_binary_is_a_clear_error() {
        let temp = TempDir::new().expect("tempdir");
        let mut options = SelfInstallOptions::new(temp.path().join("root"));
        options.source_dir = Some(temp.path().join("empty"));
        let error = resolve_sources(&options).unwrap_err();
        assert!(error.contains("was not found"), "{error}");
    }

    #[test]
    fn optional_binaries_are_discovered_beside_the_primary() {
        let temp = TempDir::new().expect("tempdir");
        for base in ["enchi", "enchi-mcp"] {
            fs::write(temp.path().join(executable_file_name(base)), "x").unwrap();
        }
        let mut options = SelfInstallOptions::new(temp.path().join("root"));
        options.source_dir = Some(temp.path().to_path_buf());
        let sources = resolve_sources(&options).unwrap();
        assert!(sources.mcp.is_some());
        assert!(sources.gui.is_none());
    }

    #[test]
    fn non_empty_foreign_roots_need_force() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("notes.txt"), "mine").unwrap();
        let layout = InstallLayout::new(&root);

        let mut options = SelfInstallOptions::new(&root);
        assert!(assert_root_state(&options, &layout).is_err());
        options.force = true;
        assert!(assert_root_state(&options, &layout).is_ok());

        let logs_only = temp.path().join("logs-only");
        fs::create_dir_all(logs_only.join("logs")).unwrap();
        let options = SelfInstallOptions::new(&logs_only);
        assert!(assert_root_state(&options, &InstallLayout::new(&logs_only)).is_ok());
    }

    #[test]
    fn noninteractive_runs_without_confirmation_flags_fail_cleanly() {
        let mut options = SelfInstallOptions::new("/tmp/never-used");
        options.yes = false;
        options.force = false;
        // Test runners have no terminal on stdin, so the prompt must refuse rather than block.
        if !io::stdin().is_terminal() {
            assert!(confirm(&options).is_err());
        }
    }
}
