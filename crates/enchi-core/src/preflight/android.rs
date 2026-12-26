// ./crates/enchi-core/src/preflight/android.rs
//! Termux/Android source-build readiness helpers for doctor, preflight, and CPython builds.
//!
//! `TERMUX_REQUIREMENTS` is the one list of what a build needs: readiness checks, `doctor`,
//! `doctor --fix` and the printed `pkg install` command are all derived from it.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The API level Termux compiles for when its compiler cannot be asked.
const TERMUX_DEFAULT_API_LEVEL: u32 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequirementKind {
    Tool,
    Library,
}

/// A Termux package and the files, relative to `$PREFIX`, any one of which proves it is there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TermuxRequirement {
    /// Stable name used in check ids (`termux-lib-openssl`).
    pub name: &'static str,
    /// Name in Termux's repository, which differs from Debian's for several libraries.
    pub package: &'static str,
    pub kind: RequirementKind,
    pub files: &'static [&'static str],
}

const fn tool(name: &'static str, files: &'static [&'static str]) -> TermuxRequirement {
    TermuxRequirement {
        name,
        package: name,
        kind: RequirementKind::Tool,
        files,
    }
}

const fn library(
    name: &'static str,
    package: &'static str,
    files: &'static [&'static str],
) -> TermuxRequirement {
    TermuxRequirement {
        name,
        package,
        kind: RequirementKind::Library,
        files,
    }
}

pub(crate) const TERMUX_REQUIREMENTS: &[TermuxRequirement] = &[
    tool("clang", &["bin/clang"]),
    tool("make", &["bin/make"]),
    tool("pkg-config", &["bin/pkg-config"]),
    library("libffi", "libffi", &["include/ffi.h", "include/ffi/ffi.h"]),
    library("openssl", "openssl", &["include/openssl/ssl.h"]),
    library("readline", "readline", &["include/readline/readline.h"]),
    library(
        "ncurses",
        "ncurses",
        &["include/ncurses.h", "include/ncursesw/ncurses.h"],
    ),
    library("sqlite", "libsqlite", &["include/sqlite3.h"]),
    library("zlib", "zlib", &["include/zlib.h"]),
    library("bzip2", "libbz2", &["include/bzlib.h"]),
    library("xz", "liblzma", &["include/lzma.h"]),
    library("zstd", "zstd", &["include/zstd.h"]),
    library("libcrypt", "libcrypt", &["include/crypt.h"]),
    // bionic has no working named semaphores; without this `multiprocessing` cannot make a Lock.
    library(
        "posix-semaphore",
        "libandroid-posix-semaphore",
        &["lib/libandroid-posix-semaphore.so"],
    ),
];

impl TermuxRequirement {
    pub fn is_met(&self, prefix: &Path) -> bool {
        self.files.iter().any(|file| prefix.join(file).is_file())
    }

    pub fn check_name(&self) -> String {
        match self.kind {
            RequirementKind::Tool => format!("termux-tool-{}", self.name),
            RequirementKind::Library => format!("termux-lib-{}", self.name),
        }
    }
}

/// `pkg install -y ...` for `packages`.
pub(crate) fn termux_install_command(packages: &[&str]) -> String {
    format!("pkg install -y {}", packages.join(" "))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AndroidToolchainState {
    pub is_termux: bool,
    pub prefix: Option<PathBuf>,
    pub api_level: Option<u32>,
    pub ready: bool,
    /// Termux packages still to install.
    pub missing: Vec<&'static str>,
    pub detail: String,
}

pub(crate) fn is_termux_environment() -> bool {
    env::var_os("TERMUX_VERSION").is_some()
        || env::var_os("PREFIX")
            .map(|value| value.to_string_lossy().contains("/data/data/com.termux"))
            .unwrap_or(false)
        || Path::new("/data/data/com.termux/files/usr").is_dir()
}

pub(crate) fn resolve_termux_prefix() -> Option<PathBuf> {
    if let Some(prefix) = env::var_os("PREFIX").map(PathBuf::from)
        && prefix.is_dir()
    {
        return Some(prefix);
    }
    let fallback = PathBuf::from("/data/data/com.termux/files/usr");
    fallback.is_dir().then_some(fallback)
}

/// Android version of the device, for display. Builds use `compiler_api_level` instead.
pub(crate) fn detect_android_api_level() -> Option<u32> {
    let output = Command::new("getprop")
        .arg("ro.build.version.sdk")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

/// The API level Termux's compiler targets. bionic's headers hide everything newer, whatever the
/// phone runs: `configure` would find such a function in the phone's libc and the compiler would
/// then reject the call as undeclared.
pub(crate) fn compiler_api_level(prefix: &Path) -> u32 {
    Command::new(prefix.join("bin/clang"))
        .args(["-dM", "-E", "-x", "c", "/dev/null"])
        .output()
        .ok()
        .and_then(|output| parse_api_level(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or(TERMUX_DEFAULT_API_LEVEL)
}

fn parse_api_level(defines: &str) -> Option<u32> {
    // `__ANDROID_API__` is defined as `__ANDROID_MIN_SDK_VERSION__` by recent clang.
    ["__ANDROID_API__", "__ANDROID_MIN_SDK_VERSION__"]
        .iter()
        .find_map(|name| {
            defines.lines().find_map(|line| {
                line.strip_prefix("#define ")?
                    .strip_prefix(name)?
                    .trim()
                    .parse()
                    .ok()
            })
        })
}

pub(crate) fn inspect_android_toolchain() -> AndroidToolchainState {
    let is_termux = is_termux_environment();
    if !is_termux && cfg!(not(target_os = "android")) {
        return AndroidToolchainState {
            is_termux: false,
            prefix: None,
            api_level: None,
            ready: true,
            missing: Vec::new(),
            detail: "not running under Termux/Android".to_string(),
        };
    }

    let api_level = detect_android_api_level();
    let Some(prefix) = resolve_termux_prefix() else {
        return AndroidToolchainState {
            is_termux,
            prefix: None,
            api_level,
            ready: false,
            missing: Vec::new(),
            detail: "Termux PREFIX was not found; open Termux and ensure $PREFIX points at /data/data/com.termux/files/usr".to_string(),
        };
    };

    let missing = missing_packages(&prefix);
    let ready = missing.is_empty();
    let detail = if ready {
        format!(
            "Termux source-build prefix ready at {}{}",
            prefix.display(),
            api_level
                .map(|level| format!(" (API {level})"))
                .unwrap_or_default()
        )
    } else {
        format!(
            "Termux is missing {}. Run `{}`",
            missing.join(", "),
            termux_install_command(&missing)
        )
    };

    AndroidToolchainState {
        is_termux: true,
        prefix: Some(prefix),
        api_level,
        ready,
        missing,
        detail,
    }
}

fn missing_packages(prefix: &Path) -> Vec<&'static str> {
    TERMUX_REQUIREMENTS
        .iter()
        .filter(|requirement| !requirement.is_met(prefix))
        .map(|requirement| requirement.package)
        .collect()
}

/// Environment for `configure`, `make` and `make install`. The `ac_cv_*` entries answer
/// `configure` checks that come out wrong on Android; they follow Termux's own Python recipe.
pub(crate) fn android_source_build_env(prefix: &Path, api_level: u32) -> Vec<(String, String)> {
    let include_dir = prefix.join("include");
    let lib_dir = prefix.join("lib");
    let mut env_pairs = vec![
        (
            "CPPFLAGS".to_string(),
            append_shell_flag(
                env::var("CPPFLAGS").ok().as_deref(),
                &format!("-I{}", include_dir.display()),
            ),
        ),
        (
            "LDFLAGS".to_string(),
            append_shell_flag(
                env::var("LDFLAGS").ok().as_deref(),
                &format!(
                    "-L{lib} -Wl,-rpath,{lib} -landroid-posix-semaphore",
                    lib = lib_dir.display()
                ),
            ),
        ),
        ("LIBCRYPT_LIBS".to_string(), "-lcrypt".to_string()),
        // Android refuses hard links to apps, and CPython's Makefile uses `ln` for its aliases.
        ("LN".to_string(), "ln -s".to_string()),
        // `configure` runs its helpers with /bin/sh, which older Android versions do not have.
        (
            "CONFIG_SHELL".to_string(),
            prefix.join("bin/sh").display().to_string(),
        ),
    ];
    let pkg = lib_dir.join("pkgconfig");
    if pkg.is_dir() {
        env_pairs.push((
            "PKG_CONFIG_PATH".to_string(),
            append_path_entry(
                env::var("PKG_CONFIG_PATH").ok().as_deref(),
                &pkg.display().to_string(),
            ),
        ));
    }

    let mut answer = |name: &str, value: &str| {
        env_pairs.push((format!("ac_cv_{name}"), value.to_string()));
    };
    for name in [
        "posix_semaphores_enabled",
        "func_sem_open",
        "func_sem_timedwait",
        "func_sem_getvalue",
        "func_sem_unlink",
        // Supplied by `add_posix_shm`.
        "func_shm_open",
        "func_shm_unlink",
        "working_tzset",
        "file__dev_ptmx",
    ] {
        answer(name, "yes");
    }
    for name in [
        "buggy_getaddrinfo",
        "file__dev_ptc",
        "func_link",
        "func_linkat",
        // Returns garbage for some formats, so `time.strftime` raises.
        "func_wcsftime",
        "header_sys_xattr_h",
    ] {
        answer(name, "no");
    }
    // An unprivileged process that calls one of these is killed instead of getting an error.
    for name in [
        "chroot",
        "initgroups",
        "setegid",
        "seteuid",
        "setgid",
        "sethostname",
        "setregid",
        "setresgid",
        "setresuid",
        "setreuid",
        "setuid",
    ] {
        answer(&format!("func_{name}"), "no");
    }
    for (name, introduced) in API_GATED_FUNCTIONS {
        if api_level < *introduced {
            answer(&format!("func_{name}"), "no");
        }
    }
    if api_level < 28 {
        // On x86, hashlib's SIMD code calls `aligned_alloc`, declared from API 28.
        for flags in ["_msse__msse2__msse3__msse4_1__msse4_2", "_mavx2"] {
            env_pairs.push((
                format!("ax_cv_check_cflags__Werror_{flags}"),
                "no".to_string(),
            ));
        }
    }
    env_pairs
}

/// Give CPython's `_posixshmem` module the `shm_open` and `shm_unlink` that bionic lacks, as files
/// in Termux's temporary directory. Without that module even `multiprocessing.Lock()` fails.
pub(crate) fn add_posix_shm(source_dir: &Path, prefix: &Path) -> io::Result<()> {
    let path = source_dir.join("Modules/_multiprocessing/posixshmem.c");
    let source = match fs::read_to_string(&path) {
        Ok(source) => source,
        // Before Python 3.8 there is no such module.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if source.contains("enchi_shm_path") {
        return Ok(());
    }
    let directory = prefix.join("tmp").display().to_string();
    let shim = POSIX_SHM.replace("@TMP@", &directory.replace('\\', "/").replace('"', ""));
    fs::write(&path, shim + &source)
}

const POSIX_SHM: &str = r#"/* Added by Enchi: Android's libc has no shm_open. */
#include "pyconfig.h"
#if defined(__ANDROID__)
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
static int enchi_shm_path(char *path, size_t size, const char *name) {
    while (*name == '/') name++;
    if (*name == '\0' || strchr(name, '/') || !strcmp(name, ".") || !strcmp(name, "..")) {
        errno = EINVAL;
        return -1;
    }
    if (snprintf(path, size, "%s/shm.%s", "@TMP@", name) >= (int)size) {
        errno = ENAMETOOLONG;
        return -1;
    }
    return 0;
}
static int enchi_shm_open(const char *name, int flags, mode_t mode) {
    char path[4096];
    if (enchi_shm_path(path, sizeof path, name) < 0) return -1;
    return open(path, flags | O_CLOEXEC | O_NOFOLLOW, mode);
}
static int enchi_shm_unlink(const char *name) {
    char path[4096];
    if (enchi_shm_path(path, sizeof path, name) < 0) return -1;
    return unlink(path);
}
#define shm_open enchi_shm_open
#define shm_unlink enchi_shm_unlink
#endif

"#;

/// Functions CPython's `configure` looks for, with the API level whose headers first declare them
/// (read from the NDK's `__INTRODUCED_IN` annotations).
const API_GATED_FUNCTIONS: &[(&str, u32)] = &[
    ("ctermid", 26),
    ("futimes", 26),
    ("futimesat", 26),
    ("getgrent", 26),
    ("getpwent", 26),
    ("lutimes", 26),
    ("pthread_getname_np", 26),
    ("sigrelse", 26),
    ("fexecve", 28),
    ("getentropy", 28),
    ("getlogin_r", 28),
    ("getrandom", 28),
    ("posix_spawn", 28),
    ("posix_spawnp", 28),
    ("getloadavg", 29),
    ("memfd_create", 30),
    ("sem_clockwait", 30),
    ("preadv2", 33),
    ("pwritev2", 33),
    ("close_range", 34),
    ("copy_file_range", 34),
    ("lchmod", 36),
];

fn append_shell_flag(existing: Option<&str>, addition: &str) -> String {
    match existing.map(str::trim).filter(|value| !value.is_empty()) {
        Some(existing) => format!("{existing} {addition}"),
        None => addition.to_string(),
    }
}

fn append_path_entry(existing: Option<&str>, addition: &str) -> String {
    match existing.map(str::trim).filter(|value| !value.is_empty()) {
        Some(existing) if existing.split(':').any(|part| part == addition) => existing.to_string(),
        Some(existing) => format!("{addition}:{existing}"),
        None => addition.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(pairs: &[(String, String)], key: &str) -> Option<String> {
        pairs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.replace('\\', "/"))
    }

    #[test]
    fn build_env_points_at_the_termux_prefix() {
        let env = android_source_build_env(Path::new("/data/data/com.termux/files/usr"), 24);
        assert!(
            value(&env, "CPPFLAGS")
                .unwrap()
                .contains("-I/data/data/com.termux/files/usr/include")
        );
        let ldflags = value(&env, "LDFLAGS").unwrap();
        assert!(ldflags.contains("-L/data/data/com.termux/files/usr/lib"));
        assert!(ldflags.contains("-landroid-posix-semaphore"));
        assert_eq!(value(&env, "LN").as_deref(), Some("ln -s"));
        assert_eq!(value(&env, "ac_cv_func_setuid").as_deref(), Some("no"));
    }

    #[test]
    fn functions_newer_than_the_compiler_target_are_disabled() {
        let old = android_source_build_env(Path::new("/usr"), 24);
        assert_eq!(value(&old, "ac_cv_func_getrandom").as_deref(), Some("no"));
        assert_eq!(value(&old, "ac_cv_func_close_range").as_deref(), Some("no"));
        let new = android_source_build_env(Path::new("/usr"), 33);
        assert_eq!(value(&new, "ac_cv_func_getrandom"), None);
        assert_eq!(value(&new, "ac_cv_func_preadv2"), None);
        assert_eq!(value(&new, "ac_cv_func_close_range").as_deref(), Some("no"));
    }

    #[test]
    fn posix_shm_is_added_once_and_only_where_the_module_exists() {
        let source = tempfile::tempdir().unwrap();
        let prefix = Path::new("/data/data/com.termux/files/usr");
        add_posix_shm(source.path(), prefix).unwrap();

        let module = source.path().join("Modules/_multiprocessing/posixshmem.c");
        fs::create_dir_all(module.parent().unwrap()).unwrap();
        fs::write(&module, "/* original */\n").unwrap();
        add_posix_shm(source.path(), prefix).unwrap();
        let once = fs::read_to_string(&module).unwrap();
        assert!(once.contains("\"/data/data/com.termux/files/usr/tmp\""));
        assert!(once.ends_with("/* original */\n"));
        add_posix_shm(source.path(), prefix).unwrap();
        assert_eq!(fs::read_to_string(&module).unwrap(), once);
    }

    #[test]
    fn api_level_is_read_from_either_compiler_define() {
        assert_eq!(parse_api_level("#define __ANDROID_API__ 24\n"), Some(24));
        assert_eq!(
            parse_api_level(
                "#define __ANDROID_API__ __ANDROID_MIN_SDK_VERSION__\n#define __ANDROID_MIN_SDK_VERSION__ 28\n"
            ),
            Some(28)
        );
        assert_eq!(parse_api_level("#define __linux__ 1\n"), None);
    }

    #[test]
    fn missing_packages_use_termux_names() {
        let prefix = tempfile::tempdir().unwrap();
        let all = missing_packages(prefix.path());
        assert_eq!(all.len(), TERMUX_REQUIREMENTS.len());
        // Debian-style names that Termux's repository does not have.
        assert!(!all.contains(&"xz"));
        assert!(all.contains(&"liblzma"));

        fs::create_dir_all(prefix.path().join("include")).unwrap();
        fs::write(prefix.path().join("include/lzma.h"), "").unwrap();
        assert!(!missing_packages(prefix.path()).contains(&"liblzma"));
    }
}
