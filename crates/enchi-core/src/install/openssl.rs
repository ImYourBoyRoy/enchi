// ./crates/enchi-core/src/install/openssl.rs
//! Enchi's own OpenSSL, for Python releases that cannot use the system's.
//!
//! The system's OpenSSL comes first: the distribution keeps it patched. Only a release whose
//! `ssl` module cannot be built against it gets one that Enchi builds, under
//! `<root>/libraries`. A release that understands OpenSSL 1.1 or later gets the newest release of
//! the maintained 3.x line; an older one gets the last 1.0.2.
//!
//! The libraries are shared, so a newer patch release replaces the folder in place and every
//! runtime built against it picks it up.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::error::EnchiError;
use crate::http::build_blocking_client;
use crate::preflight::{is_termux_environment, on_path};
use crate::process::EnchiCommandExt;
use crate::removal;

use super::archive::extract_tar_root_archive;
use super::build_log::BuildLog;
use super::checksum::{DigestAlg, ExpectedDigest, verify_digest};
use super::report::io_error;

/// The newest OpenSSL 3.x line that is still maintained, supported until April 2030. Releases that
/// cannot use OpenSSL 4 use this one.
const MAINTAINED_LINE: &str = "3.5";
/// A release of that line and its published SHA-256, for when the list of releases cannot be read:
/// GitHub limits how often one network address may ask, which shared addresses run into.
pub(super) const FALLBACK_VERSION: &str = "3.5.10";
pub(super) const FALLBACK_SHA256: &str =
    "809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03";
/// The last OpenSSL 1.0.2. It gets no more public fixes, so its checksum can be written down here.
const LEGACY_VERSION: &str = "1.0.2u";
const LEGACY_SHA256: &str = "ecd0c6ffb493dd06707d38b14bb4d8c2288bb7033735606569d8f90f89669d16";

const RELEASES_API: &str = "https://api.github.com/repos/openssl/openssl/releases?per_page=100";
const DOWNLOADS: &str = "https://github.com/openssl/openssl/releases/download";

/// OpenSSL 1.0.2 predates Apple silicon. This is its ordinary 64-bit macOS target for `arm64`,
/// without assembly, which it has none of for that processor.
const APPLE_SILICON_TARGET: &str = r#""darwin64-arm64-cc","cc:-arch arm64 -O3 -DL_ENDIAN -Wall::-D_REENTRANT:MACOSX:-Wl,-search_paths_first%:SIXTY_FOUR_BIT_LONG RC4_CHAR RC4_CHUNK DES_INT DES_UNROLL BF_PTR:${no_asm}:dlfcn:darwin-shared:-fPIC -fno-common:-arch arm64 -dynamiclib:.\$(SHLIB_MAJOR).\$(SHLIB_MINOR).dylib","#;

/// Holds the version a library folder was built from. Its presence marks the folder as Enchi's.
pub(crate) const VERSION_FILE: &str = ".enchi-library";

/// Where a system keeps its certificate authorities: the file, and the folder of hashed files.
#[cfg(unix)]
const CA_FILES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];
#[cfg(unix)]
const CA_FOLDERS: &[&str] = &["/etc/ssl/certs", "/etc/pki/tls/certs"];

/// Which OpenSSL a source tree can be built with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Line {
    Maintained,
    Legacy,
}

impl Line {
    fn folder_name(self) -> String {
        match self {
            Line::Maintained => format!("openssl-{MAINTAINED_LINE}"),
            Line::Legacy => "openssl-1.0.2".to_string(),
        }
    }
}

/// A release from before OpenSSL 1.1 never mentions it in its `ssl` module: 2.7.12 and older,
/// 3.4 and older, and 3.5.2 and older.
pub(super) fn line_for(source_dir: &Path) -> Line {
    match fs::read_to_string(source_dir.join("Modules/_ssl.c")) {
        Ok(source) if !source.contains("0x1010") && !source.contains("OPENSSL_VERSION_1_1") => {
            Line::Legacy
        }
        _ => Line::Maintained,
    }
}

/// Windows installs prebuilt Pythons, and Termux keeps its certificates where nothing here looks.
pub(super) fn can_provide() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos")) && !is_termux_environment()
}

/// An OpenSSL Enchi built, ready to build Python against.
#[derive(Debug)]
pub(super) struct Library {
    pub prefix: PathBuf,
    pub version: String,
}

/// Where to get one version from, and what it has to hash to.
struct Release {
    version: String,
    url: String,
    sha256: Vec<u8>,
}

/// The library of `line`, built first if it is missing or a newer patch release is out.
pub(super) fn provide(
    line: Line,
    root: &Path,
    cache_dir: &Path,
    log: &BuildLog,
    on_progress: &mut Option<&mut dyn FnMut(&str)>,
) -> Result<Library, EnchiError> {
    let libraries = root.join("libraries");
    fs::create_dir_all(&libraries).map_err(io_error)?;
    let folder = libraries.join(line.folder_name());
    // Held until the library is in place, so that two installs do not build it at once.
    let lock = fs::File::create(libraries.join(format!(".{}.lock", line.folder_name())))
        .map_err(io_error)?;
    lock.lock().map_err(io_error)?;

    let installed = installed_version(&folder);
    let have = |version: String| Library {
        prefix: folder.clone(),
        version,
    };
    let version = match wanted_version(line) {
        Ok(version) => version,
        // Without the list of releases, a copy that is already there still works, and so does
        // the release written down here.
        Err(error) => {
            let version = installed
                .clone()
                .unwrap_or_else(|| FALLBACK_VERSION.to_string());
            say(
                on_progress,
                &format!("warning: could not check for a newer OpenSSL ({error}); using {version}"),
            );
            if installed.is_some() {
                return Ok(have(version));
            }
            version
        }
    };
    if installed.as_deref() == Some(version.as_str()) {
        return Ok(have(version));
    }

    let release = release(line, &version)?;
    say(
        on_progress,
        &format!(
            "openssl: building OpenSSL {} into {} (once; this takes a few minutes)",
            release.version,
            folder.display()
        ),
    );
    build(line, &release, &libraries, &folder, cache_dir, log)?;
    Ok(have(release.version))
}

/// Brings the library Enchi built for releases that need OpenSSL 3 up to its newest patch
/// release. Does nothing when there is none.
pub(crate) fn refresh(
    root: &Path,
    cache_dir: &Path,
    log_dir: &Path,
    on_progress: &mut dyn FnMut(&str),
) -> Result<(), EnchiError> {
    let folder = root.join("libraries").join(Line::Maintained.folder_name());
    if installed_version(&folder).is_none() {
        return Ok(());
    }
    let log = BuildLog::create(log_dir, "openssl");
    provide(
        Line::Maintained,
        root,
        cache_dir,
        &log,
        &mut Some(on_progress),
    )
    .map(|_| ())
}

fn say(on_progress: &mut Option<&mut dyn FnMut(&str)>, step: &str) {
    if let Some(callback) = on_progress.as_mut() {
        callback(step);
    }
}

pub(super) fn installed_version(folder: &Path) -> Option<String> {
    if !folder.join("lib").is_dir() {
        return None;
    }
    let version = fs::read_to_string(folder.join(VERSION_FILE)).ok()?;
    Some(version.trim().to_string()).filter(|version| !version.is_empty())
}

fn wanted_version(line: Line) -> Result<String, EnchiError> {
    match line {
        Line::Legacy => Ok(LEGACY_VERSION.to_string()),
        Line::Maintained => {
            let releases = http_text(RELEASES_API)?;
            newest_in_line(&releases, MAINTAINED_LINE).ok_or_else(|| {
                EnchiError::Io(format!(
                    "enchi: {RELEASES_API} lists no OpenSSL {MAINTAINED_LINE} release"
                ))
            })
        }
    }
}

#[derive(Deserialize)]
struct PublishedRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// The highest `openssl-<line>.<patch>` tag in the publisher's release list.
pub(super) fn newest_in_line(releases: &str, line: &str) -> Option<String> {
    let releases: Vec<PublishedRelease> = serde_json::from_str(releases).ok()?;
    let prefix = format!("openssl-{line}.");
    releases
        .iter()
        .filter(|release| !release.draft && !release.prerelease)
        .filter_map(|release| release.tag_name.strip_prefix(&prefix)?.parse::<u32>().ok())
        .max()
        .map(|patch| format!("{line}.{patch}"))
}

fn release(line: Line, version: &str) -> Result<Release, EnchiError> {
    let url = match line {
        Line::Maintained => format!("{DOWNLOADS}/openssl-{version}/openssl-{version}.tar.gz"),
        Line::Legacy => format!(
            "{DOWNLOADS}/OpenSSL_{}/openssl-{version}.tar.gz",
            version.replace('.', "_")
        ),
    };
    let sha256 = match line {
        Line::Legacy => parse_sha256(LEGACY_SHA256),
        Line::Maintained if version == FALLBACK_VERSION => parse_sha256(FALLBACK_SHA256),
        Line::Maintained => parse_sha256(&http_text(&format!("{url}.sha256"))?),
    }
    .ok_or_else(|| {
        EnchiError::Io(format!(
            "enchi: the publisher checksum for {url} is not a SHA-256"
        ))
    })?;
    Ok(Release {
        version: version.to_string(),
        url,
        sha256,
    })
}

/// The first word of a checksum file, when it is 64 hexadecimal digits.
pub(super) fn parse_sha256(text: &str) -> Option<Vec<u8>> {
    let word = text.split_whitespace().next()?;
    if word.len() != 64 || !word.is_ascii() {
        return None;
    }
    (0..64)
        .step_by(2)
        .map(|at| u8::from_str_radix(&word[at..at + 2], 16).ok())
        .collect()
}

fn http_text(url: &str) -> Result<String, EnchiError> {
    build_blocking_client()
        .map_err(|error| EnchiError::Io(format!("enchi: failed to build HTTP client: {error}")))?
        .get(url)
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.text())
        .map_err(|error| EnchiError::Io(format!("enchi: failed to query {url}: {error}")))
}

/// Downloads the source, or uses the copy in the cache, and checks it either way.
fn download(release: &Release, cache_dir: &Path) -> Result<PathBuf, EnchiError> {
    let packages = cache_dir.join("packages");
    fs::create_dir_all(&packages).map_err(io_error)?;
    let archive = packages.join(format!("openssl-{}.tar.gz", release.version));
    let expected = ExpectedDigest {
        alg: DigestAlg::Sha256,
        bytes: release.sha256.clone(),
        source: "openssl release".to_string(),
    };
    if archive.is_file() && verify_digest(&release.url, &archive, &expected).is_ok() {
        return Ok(archive);
    }

    let failed = |error: reqwest::Error| {
        EnchiError::Io(format!(
            "enchi: failed to download {}: {error}",
            release.url
        ))
    };
    let partial = packages.join(format!(".partial-openssl-{}.tar.gz", release.version));
    let mut response = build_blocking_client()
        .map_err(|error| EnchiError::Io(format!("enchi: failed to build HTTP client: {error}")))?
        .get(&release.url)
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(failed)?;
    let mut file = fs::File::create(&partial).map_err(io_error)?;
    response.copy_to(&mut file).map_err(failed)?;
    drop(file);
    fs::rename(&partial, &archive).map_err(io_error)?;
    if let Err(error) = verify_digest(&release.url, &archive, &expected) {
        let _ = fs::remove_file(&archive);
        return Err(error);
    }
    Ok(archive)
}

/// Builds into a working folder and moves the finished library into place, so that a build that
/// fails or is cut off leaves any earlier copy as it was.
fn build(
    line: Line,
    release: &Release,
    libraries: &Path,
    folder: &Path,
    cache_dir: &Path,
    log: &BuildLog,
) -> Result<(), EnchiError> {
    if !on_path("perl") {
        return Err(EnchiError::Io(
            "enchi: building OpenSSL needs `perl`; install it and try again".to_string(),
        ));
    }
    let archive = download(release, cache_dir)?;
    let work = libraries.join(format!(".building-{}", line.folder_name()));
    removal::remove_tree(libraries, &work).map_err(io_error)?;
    let outcome = build_in(line, release, &archive, &work, folder, log);
    let outcome = outcome.and_then(|staged| {
        let replaced = if folder.exists() {
            let parked = libraries.join(format!(".replaced-{}", line.folder_name()));
            removal::remove_tree(libraries, &parked).map_err(io_error)?;
            removal::SetAside::park(folder, parked).map_err(io_error)?
        } else {
            removal::SetAside::nothing(folder)
        };
        fs::rename(&staged, folder).map_err(io_error)?;
        replaced.discard();
        Ok(())
    });
    let _ = removal::remove_tree(libraries, &work);
    outcome
}

/// Returns the finished library inside `work`.
fn build_in(
    line: Line,
    release: &Release,
    archive: &Path,
    work: &Path,
    folder: &Path,
    log: &BuildLog,
) -> Result<PathBuf, EnchiError> {
    let source = work.join("source");
    let staging = work.join("staging");
    extract_tar_root_archive(archive, &source)?;
    let what = format!("build OpenSSL {}", release.version);

    let prefix = folder.display();
    // 3.x configures with a Perl script. 1.0.2 also has a shell script that guesses the target,
    // but on macOS it guesses a 32-bit one, which no current SDK can link, so it is named there.
    let mac_target = match line {
        Line::Legacy if cfg!(target_os = "macos") => Some(if cfg!(target_arch = "aarch64") {
            add_apple_silicon_target(&source)?;
            "darwin64-arm64-cc"
        } else {
            "darwin64-x86_64-cc"
        }),
        _ => None,
    };
    let (interpreter, script) = match (line, mac_target) {
        (Line::Legacy, None) => ("sh", "config"),
        _ => ("perl", "Configure"),
    };
    let mut configure = Command::new(interpreter);
    configure.arg(script);
    configure.args(mac_target);
    configure
        .arg(format!("--prefix={prefix}"))
        // Its own folder, so that nothing outside the library is written or read.
        .arg(format!("--openssldir={prefix}/ssl"))
        .arg("shared")
        .arg(format!("-Wl,-rpath,{prefix}/lib"));
    if line == Line::Maintained {
        configure.args(["--libdir=lib", "no-tests"]);
    }
    run_step(configure, &source, log, &what)?;

    let jobs = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1);
    let mut install = Command::new("make");
    install.arg("install_sw");
    match line {
        Line::Maintained => {
            let mut make = Command::new("make");
            make.arg(format!("-j{jobs}"));
            run_step(make, &source, log, &what)?;
            install.arg(format!("DESTDIR={}", staging.display()));
        }
        // 1.0.2 does not build reliably in parallel.
        Line::Legacy => {
            let mut depend = Command::new("make");
            depend.arg("depend");
            run_step(depend, &source, log, &what)?;
            run_step(Command::new("make"), &source, log, &what)?;
            install.arg(format!("INSTALL_PREFIX={}", staging.display()));
        }
    }
    run_step(install, &source, log, &what)?;

    let staged = staging.join(folder.strip_prefix("/").unwrap_or(folder));
    link_certificates(&staged.join("ssl"))?;
    fs::write(staged.join(VERSION_FILE), format!("{}\n", release.version)).map_err(io_error)?;
    Ok(staged)
}

fn add_apple_silicon_target(source: &Path) -> Result<(), EnchiError> {
    let path = source.join("Configure");
    let script = fs::read_to_string(&path).map_err(io_error)?;
    let script = with_apple_silicon_target(&script).ok_or_else(|| {
        EnchiError::Io("enchi: OpenSSL's Configure has no macOS target to add to".to_string())
    })?;
    fs::write(&path, script).map_err(io_error)
}

/// `Configure` with the Apple silicon target listed ahead of the Intel one.
pub(super) fn with_apple_silicon_target(script: &str) -> Option<String> {
    let at = script.find("\n\"darwin64-x86_64-cc\",")? + 1;
    let (before, after) = script.split_at(at);
    Some(format!("{before}{APPLE_SILICON_TARGET}\n{after}"))
}

fn run_step(
    mut command: Command,
    source: &Path,
    log: &BuildLog,
    what: &str,
) -> Result<(), EnchiError> {
    command.headless().current_dir(source);
    // Settings meant for Python's build, or for another OpenSSL, would break this one.
    for name in [
        "CFLAGS",
        "CPPFLAGS",
        "LDFLAGS",
        "PKG_CONFIG_PATH",
        "OPENSSL_CONF",
        "CROSS_COMPILE",
    ] {
        command.env_remove(name);
    }
    log.run(command, what).map(|_| ()).map_err(EnchiError::from)
}

/// Points the library at the system's certificate authorities, which the system keeps current.
fn link_certificates(openssl_dir: &Path) -> Result<(), EnchiError> {
    #[cfg(unix)]
    {
        fs::create_dir_all(openssl_dir).map_err(io_error)?;
        let links = [
            (
                "cert.pem",
                CA_FILES.iter().find(|path| Path::new(path).is_file()),
            ),
            (
                "certs",
                CA_FOLDERS.iter().find(|path| Path::new(path).is_dir()),
            ),
        ];
        for (name, target) in links {
            let link = openssl_dir.join(name);
            let Some(target) = target else { continue };
            // 1.0.2 creates an empty `certs` folder of its own.
            let _ = fs::remove_dir(&link);
            let _ = fs::remove_file(&link);
            std::os::unix::fs::symlink(target, &link).map_err(io_error)?;
        }
    }
    #[cfg(not(unix))]
    let _ = openssl_dir;
    Ok(())
}
