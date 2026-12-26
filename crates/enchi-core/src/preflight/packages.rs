// ./crates/enchi-core/src/preflight/packages.rs
//! The system packages a Python build still needs here, and installing them once the user agrees.
//!
//! Used by `enchi install`, `enchi self-install`, `enchi doctor` and the build gate, so all of
//! them name the same packages and run the same command.

use std::env;
use std::io::{self, IsTerminal, Write};
use std::process::{Command, Stdio};

use super::android::{inspect_android_toolchain, is_termux_environment, termux_install_command};
use super::linux::{LinuxRequirement, PackageManager, missing_requirements, on_path};
use super::macos::{inspect_macos_toolchain, try_install_or_update_macos_clt};

pub(crate) const BREW_PACKAGES: &[&str] = &[
    "openssl@3",
    "pkg-config",
    "readline",
    "sqlite3",
    "xz",
    "zlib",
    "bzip2",
];

/// Lets a build go ahead although something essential was not found, for unusual setups.
pub(crate) const SKIP_CHECK_VARIABLE: &str = "ENCHI_SKIP_BUILD_CHECK";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MissingPackages {
    /// Python cannot be built, or could not run pip, without these.
    pub essential: Vec<String>,
    /// Each leaves out one standard module.
    pub optional: Vec<String>,
    /// What to run to get them; `None` when this system's package manager is unknown.
    pub command: Option<String>,
    /// Whether Enchi can run that command itself.
    pub can_install: bool,
}

impl MissingPackages {
    pub fn all(&self) -> String {
        let names: Vec<&str> = self
            .essential
            .iter()
            .chain(&self.optional)
            .map(String::as_str)
            .collect();
        names.join(", ")
    }
}

/// `None` when nothing is missing, or when Python is not compiled on this system.
pub(crate) fn missing_build_packages() -> Option<MissingPackages> {
    if is_termux_environment() {
        return missing_on_termux();
    }
    match env::consts::OS {
        "linux" => missing_on_linux(),
        "macos" => missing_on_macos(),
        _ => None,
    }
}

fn missing_on_termux() -> Option<MissingPackages> {
    let missing = inspect_android_toolchain().missing;
    (!missing.is_empty()).then(|| MissingPackages {
        essential: missing.iter().map(|name| (*name).to_string()).collect(),
        optional: Vec::new(),
        command: Some(termux_install_command(&missing)),
        can_install: true,
    })
}

fn missing_on_macos() -> Option<MissingPackages> {
    let state = inspect_macos_toolchain();
    let mut essential = Vec::new();
    let mut commands = Vec::new();
    if !state.clt_ok {
        essential.push("Xcode Command Line Tools".to_string());
        commands.push("xcode-select --install".to_string());
    }
    if state.openssl_prefix.is_none() {
        essential.push("OpenSSL".to_string());
        commands.push(format!("brew install {}", BREW_PACKAGES.join(" ")));
    }
    (!essential.is_empty()).then(|| MissingPackages {
        can_install: state.openssl_prefix.is_some() || state.brew_available,
        essential,
        optional: Vec::new(),
        command: Some(commands.join(" && ")),
    })
}

fn missing_on_linux() -> Option<MissingPackages> {
    let missing = missing_requirements();
    if missing.is_empty() {
        return None;
    }
    let names = |essential: bool| {
        missing
            .iter()
            .filter(|item| item.essential == essential)
            .map(|item| item.name.to_string())
            .collect::<Vec<_>>()
    };
    let manager = PackageManager::detect();
    let elevation = Elevation::detect();
    Some(MissingPackages {
        essential: names(true),
        optional: names(false),
        command: manager.map(|manager| {
            let words = manager.install_command(&package_names(&missing, manager));
            let prefix = if elevation == Some(Elevation::Root) {
                ""
            } else {
                "sudo "
            };
            format!("{prefix}{}", words.join(" "))
        }),
        can_install: manager.is_some() && elevation.is_some(),
    })
}

fn package_names(
    requirements: &[&'static LinuxRequirement],
    manager: PackageManager,
) -> Vec<&'static str> {
    let mut names = Vec::new();
    for requirement in requirements {
        let package = requirement.package(manager);
        if !names.contains(&package) {
            names.push(package);
        }
    }
    names
}

/// How to get the rights a package manager needs. The password, if any, is asked for by `sudo` or
/// the desktop; Enchi never sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Elevation {
    Root,
    Sudo,
    Doas,
    /// A desktop dialog, for the app and other hosts without a terminal.
    Pkexec,
}

impl Elevation {
    fn detect() -> Option<Self> {
        if is_root() {
            return Some(Self::Root);
        }
        let desktop = env::var_os("DISPLAY").is_some() || env::var_os("WAYLAND_DISPLAY").is_some();
        if !has_terminal() && desktop && on_path("pkexec") {
            return Some(Self::Pkexec);
        }
        if on_path("sudo") {
            return Some(Self::Sudo);
        }
        on_path("doas").then_some(Self::Doas)
    }

    /// Whether a failure means the user or the system did not grant the rights, as opposed to the
    /// package manager failing.
    fn was_refused(self, code: Option<i32>) -> bool {
        // Both exit with 1 themselves; if they now let a command through, that was not the cause.
        let still_locked = |program: &str| {
            code == Some(1)
                && !Command::new(program)
                    .args(["-n", "true"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
        };
        match self {
            Self::Root => false,
            Self::Pkexec => matches!(code, Some(126 | 127)),
            Self::Sudo => still_locked("sudo"),
            Self::Doas => still_locked("doas"),
        }
    }

    fn command(self, words: &[String]) -> Command {
        let mut full: Vec<&str> = match self {
            Self::Root => Vec::new(),
            // Without a terminal there is nobody to type a password: fail instead of waiting.
            Self::Sudo if !has_terminal() => vec!["sudo", "-n"],
            Self::Sudo => vec!["sudo"],
            Self::Doas if !has_terminal() => vec!["doas", "-n"],
            Self::Doas => vec!["doas"],
            Self::Pkexec => vec!["pkexec"],
        };
        // `sudo` drops the environment. Without this, a package such as tzdata stops to ask for a
        // time zone in the middle of the install.
        if words.first().is_some_and(|word| word == "apt-get") {
            full.extend(["env", "DEBIAN_FRONTEND=noninteractive"]);
        }
        full.extend(words.iter().map(String::as_str));
        let mut command = Command::new(full[0]);
        command.args(&full[1..]);
        command
    }
}

fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|output| output.stdout.trim_ascii() == b"0")
}

fn has_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Install everything [`missing_build_packages`] reports. In a terminal the package manager's
/// own output is shown; elsewhere (the app, an MCP client) it is captured, because the standard
/// streams there may belong to a protocol.
pub(crate) fn install_build_packages() -> Result<String, String> {
    let Some(before) = missing_build_packages() else {
        return Ok("Everything needed to build Python is already installed.".to_string());
    };
    if is_termux_environment() {
        let mut command = Command::new("pkg");
        command
            .args(["install", "-y"])
            .args(inspect_android_toolchain().missing);
        run(command, "pkg install")?;
    } else if env::consts::OS == "macos" {
        install_on_macos()?;
    } else {
        install_on_linux()?;
    }

    match missing_build_packages() {
        None => Ok(format!("Installed: {}.", before.all())),
        Some(rest) if rest.essential.is_empty() => Ok(format!(
            "Installed what Python needs. Still not available: {}.",
            rest.optional.join(", ")
        )),
        Some(rest) => Err(format!(
            "the packages were installed but these are still missing: {}",
            rest.essential.join(", ")
        )),
    }
}

fn install_on_macos() -> Result<(), String> {
    let state = inspect_macos_toolchain();
    if !state.clt_ok {
        try_install_or_update_macos_clt()?;
    }
    if state.openssl_prefix.is_none() {
        if !state.brew_available {
            return Err(
                "Homebrew is needed to install OpenSSL; get it from https://brew.sh".into(),
            );
        }
        let mut command = Command::new("brew");
        command.arg("install").args(BREW_PACKAGES);
        run(command, "brew install")?;
    }
    Ok(())
}

fn install_on_linux() -> Result<(), String> {
    let manager = PackageManager::detect().ok_or("no supported package manager was found")?;
    let elevation =
        Elevation::detect().ok_or("installing system packages needs root, sudo or doas")?;
    let missing = missing_requirements();
    let install = |requirements: &[&'static LinuxRequirement]| {
        let words = manager.install_command(&package_names(requirements, manager));
        run_coded(elevation.command(&words), &words.join(" "))
    };

    let mut result = install(&missing);
    // Do not ask again for a password the user just declined to give.
    if let Err(failure) = &result
        && elevation.was_refused(failure.code)
    {
        return Err("administrator rights were not given, so nothing was installed".to_string());
    }
    if result.is_err()
        && let Some(refresh) = manager.refresh_command()
    {
        // One broken repository fails the refresh although the others were updated.
        let _ = run_coded(elevation.command(&refresh), &refresh.join(" "));
        result = install(&missing);
    }
    // One optional package this release does not have must not cost the essential ones.
    let essential: Vec<_> = missing
        .iter()
        .copied()
        .filter(|item| item.essential)
        .collect();
    if result.is_err() && !essential.is_empty() && essential.len() < missing.len() {
        result = install(&essential);
    }
    result.map_err(|failure| failure.message)
}

struct RunFailure {
    message: String,
    code: Option<i32>,
}

fn run(command: Command, label: &str) -> Result<(), String> {
    run_coded(command, label).map_err(|failure| failure.message)
}

fn run_coded(mut command: Command, label: &str) -> Result<(), RunFailure> {
    let not_started = |error: io::Error| RunFailure {
        message: format!("could not run `{label}`: {error}"),
        code: None,
    };
    let (status, detail) = if has_terminal() {
        (command.status().map_err(not_started)?, String::new())
    } else {
        let output = command.stdin(Stdio::null()).output().map_err(not_started)?;
        let detail = String::from_utf8_lossy(&output.stderr);
        (output.status, format!(": {}", detail.trim()))
    };
    if status.success() {
        return Ok(());
    }
    Err(RunFailure {
        message: format!("`{label}` did not succeed ({status}){detail}"),
        code: status.code(),
    })
}

/// Before a build, or right after Enchi itself was installed: say what is missing and offer to
/// install it. Without a terminal this does nothing; the build gate then reports the same list.
pub(crate) fn offer_build_packages() {
    if cfg!(test) || !has_terminal() {
        return;
    }
    let Some(missing) = missing_build_packages() else {
        return;
    };
    println!("\nPython is compiled on this system, and that needs some software that is missing:");
    if !missing.essential.is_empty() {
        println!("  required:    {}", missing.essential.join(", "));
    }
    if !missing.optional.is_empty() {
        println!(
            "  recommended: {} (each enables a standard Python module)",
            missing.optional.join(", ")
        );
    }
    let Some(command) = &missing.command else {
        println!("Install these with your system's package manager.\n");
        return;
    };
    println!("  command:     {command}");
    if !missing.can_install {
        println!("Run that command as an administrator.\n");
        return;
    }
    print!("Install it now? [Y/n] ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    let answered = io::stdin()
        .read_line(&mut answer)
        .is_ok_and(|read| read > 0);
    if !answered
        || !matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "" | "y" | "yes"
        )
    {
        println!("Skipped. You can run it later, or use `enchi doctor --fix`.\n");
        return;
    }
    match install_build_packages() {
        Ok(message) => println!("{message}\n"),
        Err(error) => println!("enchi: {error}\n"),
    }
}

/// Stop before a build that cannot succeed.
pub(crate) fn ensure_build_packages() -> Result<(), String> {
    if env::var_os(SKIP_CHECK_VARIABLE).is_some() {
        return Ok(());
    }
    let Some(missing) = missing_build_packages().filter(|missing| !missing.essential.is_empty())
    else {
        return Ok(());
    };
    let how = match &missing.command {
        Some(command) => format!("Run `enchi doctor --fix`, or: {command}"),
        None => "Install them with your system's package manager".to_string(),
    };
    Err(format!(
        "enchi: building Python here needs software that is not installed: {}. {how}. \
         If it is installed in an unusual place, set {SKIP_CHECK_VARIABLE}=1",
        missing.essential.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_desktop_dialog_is_not_mistaken_for_a_failed_install() {
        assert!(Elevation::Pkexec.was_refused(Some(126)));
        assert!(!Elevation::Pkexec.was_refused(Some(100)));
        assert!(!Elevation::Root.was_refused(Some(1)));
        assert!(!Elevation::Sudo.was_refused(Some(100)));
    }
}
