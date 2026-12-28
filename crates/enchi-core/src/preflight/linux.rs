// ./crates/enchi-core/src/preflight/linux.rs
//! What a CPython build needs on desktop and server Linux, and which packages provide it.
//!
//! Headers are looked for by asking the compiler, not by path: distributions put them in
//! different places, and `CPPFLAGS` or a compiler wrapper (Nix) may add more.

use std::collections::HashSet;
use std::env;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::process::EnchiCommandExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackageManager {
    Apt,
    Dnf,
    Yum,
    Pacman,
    Zypper,
    Apk,
}

const MANAGERS: &[(PackageManager, &str)] = &[
    (PackageManager::Apt, "apt-get"),
    (PackageManager::Dnf, "dnf"),
    (PackageManager::Yum, "yum"),
    (PackageManager::Pacman, "pacman"),
    (PackageManager::Zypper, "zypper"),
    (PackageManager::Apk, "apk"),
];

impl PackageManager {
    pub fn detect() -> Option<Self> {
        MANAGERS
            .iter()
            .find(|(_, program)| on_path(program))
            .map(|(manager, _)| *manager)
    }

    /// The command, without `sudo`, that installs `packages` without asking again.
    pub fn install_command(self, packages: &[&str]) -> Vec<String> {
        let words: &[&str] = match self {
            // Automatic updates often hold the lock for the first minutes after a boot.
            Self::Apt => &["apt-get", "-o", "DPkg::Lock::Timeout=300", "install", "-y"],
            // Carry on when one optional package is not in the enabled repositories.
            Self::Dnf => &["dnf", "install", "-y", "--setopt=strict=0"],
            Self::Yum => &["yum", "install", "-y"],
            Self::Pacman => &["pacman", "-S", "--needed", "--noconfirm"],
            Self::Zypper => &["zypper", "--non-interactive", "install"],
            Self::Apk => &["apk", "add"],
        };
        words
            .iter()
            .chain(packages)
            .map(|word| (*word).to_string())
            .collect()
    }

    /// Fresh containers and images ship without package lists, so installs fail until this ran.
    /// Not offered for pacman, where refreshing alone risks a partial upgrade.
    pub fn refresh_command(self) -> Option<Vec<String>> {
        let words: &[&str] = match self {
            Self::Apt => &["apt-get", "update"],
            Self::Apk => &["apk", "update"],
            _ => return None,
        };
        Some(words.iter().map(|word| (*word).to_string()).collect())
    }
}

#[derive(Debug, Clone, Copy)]
enum Probe {
    /// Any of these programs on `PATH`.
    Program(&'static [&'static str]),
    /// Any of these headers, as the compiler finds them.
    Header(&'static [&'static str]),
    /// Any of these files.
    File(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LinuxRequirement {
    pub name: &'static str,
    /// Without it the build fails or the result cannot run pip. The rest leave out one module.
    pub essential: bool,
    probe: Probe,
    apt: &'static str,
    dnf: &'static str,
    pacman: &'static str,
    zypper: &'static str,
    apk: &'static str,
}

impl LinuxRequirement {
    pub fn package(&self, manager: PackageManager) -> &'static str {
        match manager {
            PackageManager::Apt => self.apt,
            PackageManager::Dnf | PackageManager::Yum => self.dnf,
            PackageManager::Pacman => self.pacman,
            PackageManager::Zypper => self.zypper,
            PackageManager::Apk => self.apk,
        }
    }
}

const fn need(
    name: &'static str,
    essential: bool,
    probe: Probe,
    [apt, dnf, pacman, zypper, apk]: [&'static str; 5],
) -> LinuxRequirement {
    LinuxRequirement {
        name,
        essential,
        probe,
        apt,
        dnf,
        pacman,
        zypper,
        apk,
    }
}

/// Columns: apt, dnf/yum, pacman, zypper, apk.
#[rustfmt::skip]
const REQUIREMENTS: &[LinuxRequirement] = &[
    need("C compiler", true, Probe::Program(&["cc", "gcc", "clang"]),
        ["build-essential", "gcc", "gcc", "gcc", "build-base"]),
    need("make", true, Probe::Program(&["make"]),
        ["make", "make", "make", "make", "make"]),
    need("C library headers", true, Probe::Header(&["stdlib.h"]),
        ["libc6-dev", "glibc-devel", "glibc", "glibc-devel", "musl-dev"]),
    need("OpenSSL", true, Probe::Header(&["openssl/ssl.h"]),
        ["libssl-dev", "openssl-devel", "openssl", "libopenssl-devel", "openssl-dev"]),
    need("zlib", true, Probe::Header(&["zlib.h"]),
        ["zlib1g-dev", "zlib-devel", "zlib", "zlib-devel", "zlib-dev"]),
    need("libffi", true, Probe::Header(&["ffi.h"]),
        ["libffi-dev", "libffi-devel", "libffi", "libffi-devel", "libffi-dev"]),
    need("pkg-config", false, Probe::Program(&["pkg-config", "pkgconf"]),
        ["pkg-config", "pkgconf-pkg-config", "pkgconf", "pkg-config", "pkgconf"]),
    need("CA certificates", false,
        Probe::File(&["/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt",
            "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem", "/etc/ssl/ca-bundle.pem",
            "/etc/ssl/cert.pem", "/etc/ssl/certs/ca-bundle.crt"]),
        ["ca-certificates"; 5]),
    need("bzip2", false, Probe::Header(&["bzlib.h"]),
        ["libbz2-dev", "bzip2-devel", "bzip2", "libbz2-devel", "bzip2-dev"]),
    need("xz (lzma)", false, Probe::Header(&["lzma.h"]),
        ["liblzma-dev", "xz-devel", "xz", "xz-devel", "xz-dev"]),
    need("zstd", false, Probe::Header(&["zstd.h"]),
        ["libzstd-dev", "libzstd-devel", "zstd", "libzstd-devel", "zstd-dev"]),
    need("SQLite", false, Probe::Header(&["sqlite3.h"]),
        ["libsqlite3-dev", "sqlite-devel", "sqlite", "sqlite3-devel", "sqlite-dev"]),
    need("readline", false, Probe::Header(&["readline/readline.h"]),
        ["libreadline-dev", "readline-devel", "readline", "readline-devel", "readline-dev"]),
    need("ncurses", false, Probe::Header(&["ncurses.h", "ncursesw/ncurses.h"]),
        ["libncurses-dev", "ncurses-devel", "ncurses", "ncurses-devel", "ncurses-dev"]),
    need("uuid", false, Probe::Header(&["uuid/uuid.h"]),
        ["uuid-dev", "libuuid-devel", "util-linux-libs", "libuuid-devel", "util-linux-dev"]),
    need("Tk (tkinter)", false,
        Probe::Header(&["tk.h", "tcl/tk.h", "tcl9.0/tk.h", "tcl8.6/tk.h", "tcl9.0/tk/tk.h",
            "tcl8.6/tk/tk.h", "tk/tk.h"]),
        ["tk-dev", "tk-devel", "tk", "tk-devel", "tk-dev"]),
];

/// What is not installed yet, in the order of the table.
pub(crate) fn missing_requirements() -> Vec<&'static LinuxRequirement> {
    let headers = available_headers();
    REQUIREMENTS
        .iter()
        .filter(|requirement| match requirement.probe {
            Probe::Program(names) => !names.iter().any(|name| on_path(name)),
            Probe::Header(names) => {
                !names.iter().any(|name| headers.contains(name))
                    && !pkg_config_finds(requirement.name)
            }
            Probe::File(paths) => !paths.iter().any(|path| Path::new(path).exists()),
        })
        .collect()
}

/// CPython's configure also asks `pkg-config`, so a library in an unusual place that only
/// `PKG_CONFIG_PATH` points at is not missing.
fn pkg_config_finds(requirement: &str) -> bool {
    let modules: &[&str] = match requirement {
        "OpenSSL" => &["openssl"],
        "zlib" => &["zlib"],
        "libffi" => &["libffi"],
        "bzip2" => &["bzip2"],
        "xz (lzma)" => &["liblzma"],
        "zstd" => &["libzstd"],
        "SQLite" => &["sqlite3"],
        "readline" => &["readline"],
        "ncurses" => &["ncursesw", "ncurses"],
        "uuid" => &["uuid"],
        "Tk (tkinter)" => &["tk"],
        _ => return false,
    };
    let program = env::var("PKG_CONFIG").unwrap_or_else(|_| "pkg-config".to_string());
    modules.iter().any(|module| {
        Command::new(&program)
            .headless()
            .args(["--exists", module])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// The headers from the table that a compile would find.
fn available_headers() -> HashSet<&'static str> {
    let wanted = REQUIREMENTS.iter().flat_map(|item| match item.probe {
        Probe::Header(names) => names,
        Probe::Program(_) | Probe::File(_) => &[],
    });
    let wanted: Vec<&'static str> = wanted.copied().collect();
    ask_compiler(&wanted).unwrap_or_else(|| {
        wanted
            .iter()
            .copied()
            .filter(|header| Path::new("/usr/include").join(header).is_file())
            .collect()
    })
}

/// One preprocessor run that answers for every header. `None` when no compiler could answer.
fn ask_compiler(headers: &[&'static str]) -> Option<HashSet<&'static str>> {
    let compiler = env::var("CC")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            ["cc", "gcc", "clang"]
                .iter()
                .find(|name| on_path(name))
                .map(|name| (*name).to_string())
        })?;
    let source: String = headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            format!("#if __has_include(<{header}>)\nenchi_found_{index}\n#endif\n")
        })
        .collect();

    let mut words = compiler.split_whitespace();
    let mut child = Command::new(words.next()?)
        .headless()
        .args(words)
        .args(
            ["CPPFLAGS", "CFLAGS"]
                .iter()
                .filter_map(|name| env::var(name).ok())
                .flat_map(|flags| {
                    flags
                        .split_whitespace()
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                }),
        )
        .args(["-E", "-P", "-x", "c", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(source.as_bytes()).ok()?;
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let found: HashSet<&str> = text.split_whitespace().collect();
    Some(
        headers
            .iter()
            .enumerate()
            .filter(|(index, _)| found.contains(format!("enchi_found_{index}").as_str()))
            .map(|(_, header)| *header)
            .collect(),
    )
}

pub(crate) fn on_path(program: &str) -> bool {
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_requirement_names_a_package_for_every_manager() {
        for requirement in REQUIREMENTS {
            for (manager, _) in MANAGERS {
                let package = requirement.package(*manager);
                assert!(
                    !package.is_empty() && !package.contains(' '),
                    "{} on {manager:?}: {package:?}",
                    requirement.name
                );
            }
        }
    }

    #[test]
    fn install_commands_never_ask_a_second_time() {
        assert_eq!(
            PackageManager::Apt
                .install_command(&["libssl-dev", "make"])
                .join(" "),
            "apt-get -o DPkg::Lock::Timeout=300 install -y libssl-dev make"
        );
        assert_eq!(
            PackageManager::Pacman.install_command(&["zlib"]).join(" "),
            "pacman -S --needed --noconfirm zlib"
        );
        assert!(PackageManager::Pacman.refresh_command().is_none());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_compiler_reports_only_headers_that_exist() {
        if let Some(found) = ask_compiler(&["stddef.h", "enchi/no-such-header.h"]) {
            assert_eq!(found, HashSet::from(["stddef.h"]));
        }
    }
}
