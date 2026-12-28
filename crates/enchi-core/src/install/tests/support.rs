// ./crates/enchi-core/src/install/tests/support.rs
//! Shared install-test fixtures and synthetic provider metadata helpers.

use std::ffi::OsString;
use std::fs;

use tempfile::TempDir;

use crate::config::AppConfig;
use crate::config::RuntimeArch;
use crate::context::AppContext;

use super::super::fetch::{
    nuget_index_cache_path, pypy_index_cache_path, write_nuget_index_cache, write_pypy_index_cache,
};
use super::super::types::{PypyReleaseFile, PypyReleaseManifest};

pub(super) fn test_context() -> (TempDir, AppContext) {
    let temp = TempDir::new().expect("tempdir");
    let root = temp.path().join(".pyenv");
    let dir = temp.path().join("work");
    fs::create_dir_all(root.join("versions")).expect("versions dir");
    fs::create_dir_all(&dir).expect("work dir");

    let ctx = AppContext {
        root,
        dir,
        exe_path: std::path::PathBuf::from("pyenv"),
        env_version: None,
        env_shell: None,
        path_env: None,
        path_ext: test_path_ext(),
        config: AppConfig::default(),
    };

    (temp, ctx)
}

pub(super) fn test_path_ext() -> Option<OsString> {
    if cfg!(windows) {
        Some(OsString::from(".exe;.cmd;.bat"))
    } else {
        None
    }
}

pub(super) fn seed_package_index(ctx: &AppContext, package_name: &str, versions: &[&str]) {
    let cache_path = nuget_index_cache_path(ctx, package_name);
    let owned = versions
        .iter()
        .map(|version| version.to_string())
        .collect::<Vec<_>>();
    write_nuget_index_cache(&cache_path, &owned).expect("write cache");
}

pub(super) fn seed_pypy_index(ctx: &AppContext, releases: &[PypyReleaseManifest]) {
    let cache_path = pypy_index_cache_path(ctx);
    write_pypy_index_cache(&cache_path, releases).expect("write pypy cache");
}

pub(super) fn pypy_release(
    pypy_version: &str,
    python_version: &str,
    platform: &str,
    arch: &str,
    filename: &str,
) -> PypyReleaseManifest {
    PypyReleaseManifest {
        pypy_version: pypy_version.to_string(),
        python_version: python_version.to_string(),
        stable: true,
        latest_pypy: true,
        files: vec![PypyReleaseFile {
            filename: filename.to_string(),
            arch: arch.to_string(),
            platform: platform.to_string(),
            download_url: format!("https://downloads.python.org/pypy/{filename}"),
        }],
    }
}

pub(super) fn arm64_ctx(ctx: AppContext) -> AppContext {
    let mut ctx = ctx;
    ctx.config.install.arch = RuntimeArch::Arm64;
    ctx
}
