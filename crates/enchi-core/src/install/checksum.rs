// ./crates/enchi-core/src/install/checksum.rs
//! Publisher-sourced digest lookup and SHA-256/SHA-512 verification for runtime downloads.
//!
//! Purpose: verify every fetched interpreter archive against the publisher's current
//! checksum metadata instead of baking version-specific hashes into the repo.
//! How to use: `resolve_expected_digest(ctx, plan)` before downloading, then
//! `verify_digest(url, path, &expected)` on the download or cached file.
//! Inputs: install plan URL/provider, optional cached sidecar, live HTTP metadata.
//! Outputs: Ok when the file matches; ChecksumMismatch / MissingChecksum otherwise.
//! Notes: NuGet SHA-512 comes from the registration catalog; PyPy SHA-256 from
//! pypy.org/checksums.html. CPython source SHA-256 comes from python.org's release-file API,
//! or, for the many releases where that field is blank, from the release's Sigstore bundle
//! (its recorded digest; the signature itself is not verified). The oldest releases have
//! neither, only an MD5, and for many up to 3.3 that MD5 is of the unpacked tar, so the
//! download is rejected.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::context::AppContext;
use crate::error::EnchiError;
use crate::http::build_blocking_client;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use md5::Md5;
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha512};

use super::report::io_error;
use super::types::{InstallPlan, PYPY_INDEX_TTL_SECS};

pub(super) const PYPY_CHECKSUMS_URL: &str = "https://www.pypy.org/checksums.html";
const PYTHON_ORG_RELEASE_API: &str = "https://www.python.org/api/v2/downloads/release/";
const PYTHON_ORG_RELEASE_FILE_API: &str = "https://www.python.org/api/v2/downloads/release_file/";
const NUGET_REGISTRATION_BASE: &str = "https://api.nuget.org/v3/registration5-semver1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DigestAlg {
    Sha256,
    Sha512,
    Md5,
}

impl DigestAlg {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::Sha512 => "sha512",
            Self::Md5 => "md5",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "sha256" | "sha-256" => Some(Self::Sha256),
            "sha512" | "sha-512" => Some(Self::Sha512),
            "md5" => Some(Self::Md5),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExpectedDigest {
    pub alg: DigestAlg,
    pub bytes: Vec<u8>,
    pub source: String,
}

/// Checks `path` against `expected` and records the digest beside it.
pub(super) fn verify_digest(
    url: &str,
    path: &Path,
    expected: &ExpectedDigest,
) -> Result<DigestAlg, EnchiError> {
    let actual = hash_file(path, expected.alg)?;
    if actual != expected.bytes {
        return Err(EnchiError::ChecksumMismatch {
            url: url.to_string(),
            algorithm: expected.alg.as_str().to_string(),
            expected: hex::encode(&expected.bytes),
            actual: hex::encode(&actual),
        });
    }

    write_digest_sidecar(path, expected)?;
    Ok(expected.alg)
}

pub(super) fn resolve_expected_digest(
    ctx: &AppContext,
    plan: &InstallPlan,
) -> Result<ExpectedDigest, EnchiError> {
    match resolve_publisher_digest(ctx, plan) {
        Ok(digest) => Ok(digest),
        Err(error) => {
            if let Some(cached) = read_digest_sidecar(&plan.cache_path) {
                return Ok(cached);
            }
            Err(error)
        }
    }
}

fn resolve_publisher_digest(
    ctx: &AppContext,
    plan: &InstallPlan,
) -> Result<ExpectedDigest, EnchiError> {
    if plan.provider == "windows-cpython-nuget" {
        return fetch_nuget_digest(plan);
    }
    if plan.provider.ends_with("-cpython-source") {
        return fetch_python_org_source_digest(plan);
    }
    if plan.provider.contains("pypy") {
        return fetch_pypy_digest(ctx, plan);
    }

    fetch_generic_sidecar_digest(&plan.download_url)
}

pub(super) fn hash_file(path: &Path, alg: DigestAlg) -> Result<Vec<u8>, EnchiError> {
    let mut file = fs::File::open(path).map_err(io_error)?;
    let mut buffer = [0u8; 64 * 1024];
    match alg {
        DigestAlg::Sha256 => {
            let mut hasher = Sha256::new();
            loop {
                let read = file.read(&mut buffer).map_err(io_error)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
            Ok(hasher.finalize().to_vec())
        }
        DigestAlg::Sha512 => {
            let mut hasher = Sha512::new();
            loop {
                let read = file.read(&mut buffer).map_err(io_error)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
            Ok(hasher.finalize().to_vec())
        }
        DigestAlg::Md5 => {
            let mut hasher = Md5::new();
            loop {
                let read = file.read(&mut buffer).map_err(io_error)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
            Ok(hasher.finalize().to_vec())
        }
    }
}

fn digest_sidecar_path(path: &Path) -> PathBuf {
    let mut sidecar = path.as_os_str().to_os_string();
    sidecar.push(".digest");
    PathBuf::from(sidecar)
}

pub(super) fn write_digest_sidecar(
    path: &Path,
    expected: &ExpectedDigest,
) -> Result<(), EnchiError> {
    let body = format!(
        "{} {}\n# source {}\n",
        expected.alg.as_str(),
        hex::encode(&expected.bytes),
        expected.source
    );
    fs::write(digest_sidecar_path(path), body).map_err(io_error)
}

pub(super) fn read_digest_sidecar(path: &Path) -> Option<ExpectedDigest> {
    let text = fs::read_to_string(digest_sidecar_path(path)).ok()?;
    let mut alg = None;
    let mut hex_digest = None;
    let mut source = String::from("local digest sidecar");
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("# source ") {
            source = rest.trim().to_string();
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        alg = parts.next().and_then(DigestAlg::parse);
        hex_digest = parts.next().map(ToOwned::to_owned);
    }
    let bytes = hex::decode(hex_digest?).ok()?;
    Some(ExpectedDigest {
        alg: alg?,
        bytes,
        source,
    })
}

fn fetch_nuget_digest(plan: &InstallPlan) -> Result<ExpectedDigest, EnchiError> {
    match fetch_nuget_catalog_digest(plan) {
        Ok(digest) => Ok(digest),
        Err(catalog_error) => {
            // Sidecars next to the nupkg are only trusted for nuget.org hosts.
            // A hostile install.source_base_url must not supply both the package
            // and its checksum.
            if nuget_download_host_is_official(&plan.download_url)
                && let Ok(digest) = fetch_generic_sidecar_digest(&plan.download_url)
            {
                return Ok(digest);
            }
            Err(catalog_error)
        }
    }
}

fn nuget_download_host_is_official(download_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(download_url) else {
        return false;
    };
    if url.scheme() != "https" {
        return false;
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    host == "nuget.org" || host.ends_with(".nuget.org")
}

fn fetch_nuget_catalog_digest(plan: &InstallPlan) -> Result<ExpectedDigest, EnchiError> {
    let package = plan.package_name.to_ascii_lowercase();
    let version = plan.package_version.to_ascii_lowercase();
    let url = format!("{NUGET_REGISTRATION_BASE}/{package}/{version}.json");
    let body = http_get_text(&url)?;
    let registration = serde_json::from_str::<NugetRegistration>(&body).map_err(|error| {
        EnchiError::Io(format!(
            "enchi: failed to parse NuGet registration {url}: {error}"
        ))
    })?;

    let catalog_url = match registration.catalog_entry {
        NugetCatalogRef::Url(value) => value,
        NugetCatalogRef::Object(entry) => {
            return nuget_entry_to_digest(&entry, &url);
        }
    };
    let catalog_body = http_get_text(&catalog_url)?;
    let entry = serde_json::from_str::<NugetCatalogEntry>(&catalog_body).map_err(|error| {
        EnchiError::Io(format!(
            "enchi: failed to parse NuGet catalog {catalog_url}: {error}"
        ))
    })?;
    nuget_entry_to_digest(&entry, &catalog_url)
}

fn nuget_entry_to_digest(
    entry: &NugetCatalogEntry,
    source: &str,
) -> Result<ExpectedDigest, EnchiError> {
    let alg = DigestAlg::parse(entry.package_hash_algorithm.as_deref().unwrap_or("SHA512"))
        .ok_or_else(|| {
            EnchiError::MissingChecksum(format!("{} (unknown NuGet hash algorithm)", source))
        })?;
    let hash = entry.package_hash.as_deref().ok_or_else(|| {
        EnchiError::MissingChecksum(format!("{source} (NuGet catalog missing packageHash)"))
    })?;
    let bytes = BASE64.decode(hash.trim()).map_err(|error| {
        EnchiError::Io(format!(
            "enchi: invalid NuGet packageHash at {source}: {error}"
        ))
    })?;
    Ok(ExpectedDigest {
        alg,
        bytes,
        source: source.to_string(),
    })
}

fn fetch_python_org_source_digest(plan: &InstallPlan) -> Result<ExpectedDigest, EnchiError> {
    let compact = plan.package_version.replace('.', "");
    let slug = format!("python-{compact}");
    let release_url = format!("{PYTHON_ORG_RELEASE_API}?slug={slug}");
    let release_body = http_get_text(&release_url)?;
    let releases = serde_json::from_str::<Vec<PythonRelease>>(&release_body).map_err(|error| {
        EnchiError::Io(format!(
            "enchi: failed to parse python.org release metadata {release_url}: {error}"
        ))
    })?;
    let release = releases.first().ok_or_else(|| {
        EnchiError::MissingChecksum(format!(
            "{} (python.org has no release slug {slug})",
            plan.download_url
        ))
    })?;
    let release_id = release
        .resource_uri
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .ok_or_else(|| {
            EnchiError::Io(format!(
                "enchi: python.org release URI missing id: {}",
                release.resource_uri
            ))
        })?;
    let files_url = format!("{PYTHON_ORG_RELEASE_FILE_API}?release={release_id}");
    let files_body = http_get_text(&files_url)?;
    let files = serde_json::from_str::<Vec<PythonReleaseFile>>(&files_body).map_err(|error| {
        EnchiError::Io(format!(
            "enchi: failed to parse python.org release files {files_url}: {error}"
        ))
    })?;
    let wanted = plan.package_name.as_str();
    let file = files
        .iter()
        .find(|item| {
            item.url.ends_with(wanted)
                || item
                    .url
                    .rsplit('/')
                    .next()
                    .is_some_and(|name| name == wanted)
        })
        .ok_or_else(|| {
            EnchiError::MissingChecksum(format!(
                "{} (python.org release files did not include {wanted})",
                plan.download_url
            ))
        })?;
    python_org_file_digest(file, &plan.download_url, &files_url, http_get_text)
}

/// The strongest digest python.org publishes for one release file.
fn python_org_file_digest(
    file: &PythonReleaseFile,
    download_url: &str,
    files_url: &str,
    fetch: impl Fn(&str) -> Result<String, EnchiError>,
) -> Result<ExpectedDigest, EnchiError> {
    let missing = |why: &str| EnchiError::MissingChecksum(format!("{download_url} ({why})"));

    if let Some(bytes) = hex_digest(file.sha256_sum.as_deref(), 32) {
        return Ok(ExpectedDigest {
            alg: DigestAlg::Sha256,
            bytes,
            source: files_url.to_string(),
        });
    }

    // A listed bundle that cannot be used is an error: never drop to MD5 because of it.
    let bundle_url = file.sigstore_bundle_file.as_deref().unwrap_or("").trim();
    if !bundle_url.is_empty() {
        if !is_python_org_https(bundle_url) {
            return Err(missing("its Sigstore bundle is not on python.org"));
        }
        let bytes = sigstore_bundle_sha256(&fetch(bundle_url)?)
            .ok_or_else(|| missing("its Sigstore bundle holds no SHA-256"))?;
        return Ok(ExpectedDigest {
            alg: DigestAlg::Sha256,
            bytes,
            source: bundle_url.to_string(),
        });
    }

    let bytes = hex_digest(file.md5_sum.as_deref(), 16)
        .ok_or_else(|| missing("python.org publishes no checksum for it"))?;
    Ok(ExpectedDigest {
        alg: DigestAlg::Md5,
        bytes,
        source: files_url.to_string(),
    })
}

fn hex_digest(value: Option<&str>, length: usize) -> Option<Vec<u8>> {
    hex::decode(value?.trim())
        .ok()
        .filter(|bytes| bytes.len() == length)
}

fn is_python_org_https(url: &str) -> bool {
    reqwest::Url::parse(url)
        .is_ok_and(|url| url.scheme() == "https" && url.host_str() == Some("www.python.org"))
}

fn sigstore_bundle_sha256(body: &str) -> Option<Vec<u8>> {
    let bundle = serde_json::from_str::<SigstoreBundle>(body).ok()?;
    let digest = bundle.message_signature?.message_digest;
    if digest.algorithm != "SHA2_256" {
        return None;
    }
    BASE64
        .decode(digest.digest)
        .ok()
        .filter(|bytes| bytes.len() == 32)
}

fn fetch_pypy_digest(ctx: &AppContext, plan: &InstallPlan) -> Result<ExpectedDigest, EnchiError> {
    let cache_path = ctx.cache_dir().join("indexes").join("pypy-checksums.html");
    let html = load_or_fetch_text(&cache_path, PYPY_CHECKSUMS_URL)?;
    parse_pypy_checksums(&html, &plan.package_name).ok_or_else(|| {
        EnchiError::MissingChecksum(format!(
            "{} (no SHA-256 for {} on pypy.org/checksums.html)",
            plan.download_url, plan.package_name
        ))
    })
}

pub(super) fn parse_pypy_checksums(html: &str, filename: &str) -> Option<ExpectedDigest> {
    for line in html.lines() {
        let line = html_to_text(line);
        let mut parts = line.split_whitespace();
        let Some(hex_digest) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        if name == filename
            && hex_digest.len() == 64
            && hex_digest.chars().all(|ch| ch.is_ascii_hexdigit())
        {
            return Some(ExpectedDigest {
                alg: DigestAlg::Sha256,
                bytes: hex::decode(hex_digest).ok()?,
                source: PYPY_CHECKSUMS_URL.to_string(),
            });
        }
    }
    None
}

fn html_to_text(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_tag = false;
    for ch in line.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    html_unescape(&out)
}

fn html_unescape(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
}

fn fetch_generic_sidecar_digest(download_url: &str) -> Result<ExpectedDigest, EnchiError> {
    for (suffix, alg) in [
        (".sha256", DigestAlg::Sha256),
        (".sha512", DigestAlg::Sha512),
    ] {
        let url = format!("{download_url}{suffix}");
        if let Ok(body) = http_get_text(&url)
            && let Some(digest) = parse_sum_file(&body, alg, &url)
        {
            return Ok(digest);
        }
    }
    Err(EnchiError::MissingChecksum(download_url.to_string()))
}

fn parse_sum_file(body: &str, alg: DigestAlg, source: &str) -> Option<ExpectedDigest> {
    let token = body
        .split_whitespace()
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let bytes = if token.chars().all(|ch| ch.is_ascii_hexdigit())
        && (token.len() == 64 || token.len() == 128)
    {
        hex::decode(token).ok()?
    } else {
        BASE64.decode(token).ok()?
    };
    Some(ExpectedDigest {
        alg,
        bytes,
        source: source.to_string(),
    })
}

fn load_or_fetch_text(cache_path: &Path, url: &str) -> Result<String, EnchiError> {
    if cache_path.is_file()
        && super::fetch::cache_is_fresh_with_ttl(cache_path, PYPY_INDEX_TTL_SECS)
    {
        return fs::read_to_string(cache_path).map_err(io_error);
    }
    let body = http_get_text(url)?;
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    fs::write(cache_path, &body).map_err(io_error)?;
    Ok(body)
}

fn http_get_text(url: &str) -> Result<String, EnchiError> {
    let client = build_blocking_client()
        .map_err(|error| EnchiError::Io(format!("enchi: failed to build HTTP client: {error}")))?;
    client
        .get(url)
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|error| EnchiError::Io(format!("enchi: failed to query {url}: {error}")))?
        .text()
        .map_err(|error| EnchiError::Io(format!("enchi: failed to read {url}: {error}")))
}

#[derive(Debug, Deserialize)]
struct NugetRegistration {
    #[serde(rename = "catalogEntry")]
    catalog_entry: NugetCatalogRef,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum NugetCatalogRef {
    Url(String),
    Object(NugetCatalogEntry),
}

#[derive(Debug, Deserialize)]
struct NugetCatalogEntry {
    #[serde(rename = "packageHash")]
    package_hash: Option<String>,
    #[serde(rename = "packageHashAlgorithm")]
    package_hash_algorithm: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PythonRelease {
    resource_uri: String,
}

#[derive(Debug, Deserialize)]
struct PythonReleaseFile {
    url: String,
    #[serde(default)]
    sha256_sum: Option<String>,
    #[serde(default)]
    sigstore_bundle_file: Option<String>,
    #[serde(default)]
    md5_sum: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SigstoreBundle {
    #[serde(rename = "messageSignature")]
    message_signature: Option<SigstoreMessageSignature>,
}

#[derive(Debug, Deserialize)]
struct SigstoreMessageSignature {
    #[serde(rename = "messageDigest")]
    message_digest: SigstoreMessageDigest,
}

#[derive(Debug, Deserialize)]
struct SigstoreMessageDigest {
    algorithm: String,
    digest: String,
}

#[cfg(test)]
mod tests {
    use super::{DigestAlg, hash_file, parse_pypy_checksums, parse_sum_file};
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn hashes_known_sha256_vector() {
        let mut file = NamedTempFile::new().expect("temp");
        file.write_all(b"abc").expect("write");
        let digest = hash_file(file.path(), DigestAlg::Sha256).expect("hash");
        assert_eq!(
            hex::encode(digest),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_pypy_checksum_listing() {
        let html = r#"
<p>pypy3.11-v7.3.23 sha256:</p>
<pre>
2bcab031cef7a37fe1930b51f7091e78a191ae63f80eca00a265d3378c3a645b  pypy3.11-v7.3.23-linux64.tar.bz2
</pre>
"#;
        let digest = parse_pypy_checksums(html, "pypy3.11-v7.3.23-linux64.tar.bz2").expect("row");
        assert_eq!(digest.alg, DigestAlg::Sha256);
        assert_eq!(
            hex::encode(digest.bytes),
            "2bcab031cef7a37fe1930b51f7091e78a191ae63f80eca00a265d3378c3a645b"
        );
    }

    #[test]
    fn parses_sha256sum_sidecar() {
        let digest = parse_sum_file(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  file.bin\n",
            DigestAlg::Sha256,
            "https://example.invalid/file.bin.sha256",
        )
        .expect("sidecar");
        assert_eq!(
            hex::encode(digest.bytes),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn sample_plan(cache_path: &std::path::Path, url: &str) -> super::super::types::InstallPlan {
        super::super::types::InstallPlan {
            requested_version: "3.14.0".to_string(),
            resolved_version: "3.14.0".to_string(),
            family: "CPython".to_string(),
            provider: "test-mirror".to_string(),
            architecture: "x64".to_string(),
            runtime_version: "3.14.0".to_string(),
            free_threaded: false,
            package_name: "Python-3.14.0.tgz".to_string(),
            package_version: "3.14.0".to_string(),
            download_url: url.to_string(),
            cache_path: cache_path.to_path_buf(),
            install_dir: cache_path.parent().unwrap().join("versions"),
            python_executable: cache_path.parent().unwrap().join("python"),
            bootstrap_pip: false,
            create_base_venv: false,
            base_venv_path: None,
        }
    }

    #[test]
    fn a_saved_digest_is_used_when_the_publisher_is_unavailable() {
        use super::{
            DigestAlg, ExpectedDigest, resolve_expected_digest, verify_digest, write_digest_sidecar,
        };
        use crate::config::AppConfig;
        use crate::context::AppContext;

        let temp = tempfile::TempDir::new().expect("tempdir");
        let cache = temp.path().join("pkg.tgz");
        std::fs::write(&cache, b"abc").expect("cache");
        write_digest_sidecar(
            &cache,
            &ExpectedDigest {
                alg: DigestAlg::Sha256,
                bytes: hex::decode(
                    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                )
                .expect("hex"),
                source: "test sidecar".to_string(),
            },
        )
        .expect("sidecar");

        let ctx = AppContext {
            root: temp.path().join(".pyenv"),
            dir: temp.path().join("work"),
            exe_path: std::path::PathBuf::from("pyenv"),
            env_version: None,
            env_shell: None,
            path_env: None,
            path_ext: None,
            config: AppConfig::default(),
        };
        let plan = sample_plan(&cache, "https://example.invalid/Python-3.14.0.tgz");
        let expected = resolve_expected_digest(&ctx, &plan).expect("sidecar fallback");
        verify_digest(&plan.download_url, &cache, &expected).expect("match");
    }

    #[test]
    fn sidecar_mismatch_fails_closed() {
        use super::{
            DigestAlg, ExpectedDigest, resolve_expected_digest, verify_digest, write_digest_sidecar,
        };
        use crate::config::AppConfig;
        use crate::context::AppContext;
        use crate::error::EnchiError;

        let temp = tempfile::TempDir::new().expect("tempdir");
        let cache = temp.path().join("pkg.tgz");
        std::fs::write(&cache, b"abc").expect("cache");
        write_digest_sidecar(
            &cache,
            &ExpectedDigest {
                alg: DigestAlg::Sha256,
                bytes: vec![0u8; 32],
                source: "stale sidecar".to_string(),
            },
        )
        .expect("sidecar");
        let ctx = AppContext {
            root: temp.path().join(".pyenv"),
            dir: temp.path().join("work"),
            exe_path: std::path::PathBuf::from("pyenv"),
            env_version: None,
            env_shell: None,
            path_env: None,
            path_ext: None,
            config: AppConfig::default(),
        };
        let plan = sample_plan(&cache, "https://example.invalid/Python-3.14.0.tgz");
        let expected = resolve_expected_digest(&ctx, &plan).expect("sidecar fallback");
        let error = verify_digest(&plan.download_url, &cache, &expected).expect_err("mismatch");
        assert!(matches!(error, EnchiError::ChecksumMismatch { .. }));
    }

    const BLANK_SHA256_BUNDLE: &str =
        "https://www.python.org/ftp/python/3.13.1/Python-3.13.1.tgz.sigstore";
    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const ABC_MD5: &str = "900150983cd24fb0d6963f7d28e17f72";

    fn release_file(sha256: &str, bundle: &str, md5: &str) -> super::PythonReleaseFile {
        serde_json::from_value(serde_json::json!({
            "url": "https://www.python.org/ftp/python/3.13.1/Python-3.13.1.tgz",
            "sha256_sum": sha256,
            "sigstore_bundle_file": bundle,
            "md5_sum": md5,
        }))
        .expect("release file")
    }

    fn digest_of(
        file: &super::PythonReleaseFile,
        bundle_body: Option<&str>,
    ) -> Result<super::ExpectedDigest, crate::error::EnchiError> {
        super::python_org_file_digest(file, "download", "files", |url| {
            bundle_body
                .map(ToOwned::to_owned)
                .ok_or_else(|| crate::error::EnchiError::Io(format!("cannot fetch {url}")))
        })
    }

    fn bundle(algorithm: &str) -> String {
        use base64::Engine;
        let digest = super::BASE64.encode(hex::decode(ABC_SHA256).expect("hex"));
        format!(
            r#"{{"mediaType":"x","messageSignature":{{"messageDigest":{{"algorithm":"{algorithm}","digest":"{digest}"}},"signature":"c2ln"}}}}"#
        )
    }

    #[test]
    fn the_published_sha256_is_preferred() {
        let file = release_file(ABC_SHA256, BLANK_SHA256_BUNDLE, ABC_MD5);
        let digest = digest_of(&file, None).expect("digest");
        assert_eq!(digest.alg, DigestAlg::Sha256);
        assert_eq!(digest.source, "files");
    }

    #[test]
    fn a_blank_sha256_is_read_from_the_sigstore_bundle() {
        let file = release_file("", BLANK_SHA256_BUNDLE, ABC_MD5);
        let digest = digest_of(&file, Some(&bundle("SHA2_256"))).expect("digest");
        assert_eq!(digest.alg, DigestAlg::Sha256);
        assert_eq!(hex::encode(digest.bytes), ABC_SHA256);
        assert_eq!(digest.source, BLANK_SHA256_BUNDLE);
    }

    #[test]
    fn a_listed_bundle_that_cannot_be_used_never_falls_back_to_md5() {
        let file = release_file("", BLANK_SHA256_BUNDLE, ABC_MD5);
        assert!(digest_of(&file, None).is_err());
        assert!(digest_of(&file, Some("<html>")).is_err());
        assert!(digest_of(&file, Some(&bundle("SHA2_512"))).is_err());

        let elsewhere = release_file("", "https://evil.example/x.sigstore", ABC_MD5);
        assert!(digest_of(&elsewhere, Some(&bundle("SHA2_256"))).is_err());
    }

    #[test]
    fn only_a_release_with_neither_is_checked_by_md5() {
        let file = release_file("", "", ABC_MD5);
        let digest = digest_of(&file, None).expect("digest");
        assert_eq!(digest.alg, DigestAlg::Md5);
        assert!(digest_of(&release_file("", "", ""), None).is_err());

        let mut data = NamedTempFile::new().expect("temp");
        data.write_all(b"abc").expect("write");
        assert_eq!(
            hash_file(data.path(), DigestAlg::Md5).expect("md5"),
            digest.bytes
        );

        super::write_digest_sidecar(data.path(), &digest).expect("sidecar");
        assert_eq!(super::read_digest_sidecar(data.path()), Some(digest));
        let _ = std::fs::remove_file(super::digest_sidecar_path(data.path()));
    }

    #[test]
    fn nuget_sidecar_is_trusted_only_for_official_https_hosts() {
        use super::nuget_download_host_is_official;

        assert!(nuget_download_host_is_official(
            "https://globalcdn.nuget.org/packages/python.3.14.0.nupkg"
        ));
        assert!(nuget_download_host_is_official(
            "https://www.nuget.org/api/v2/package/python/3.14.0"
        ));
        assert!(!nuget_download_host_is_official(
            "https://evil.example/python.3.14.0.nupkg"
        ));
        assert!(!nuget_download_host_is_official(
            "http://globalcdn.nuget.org/packages/python.3.14.0.nupkg"
        ));
        assert!(!nuget_download_host_is_official("not-a-url"));
    }
}
