// ./crates/enchi-core/src/install/tests/archive_tests.rs
//! Archive-extraction and alias/wrapper regression tests for install helpers.

use std::fs;
use std::io::Write;

use bzip2::Compression;
use bzip2::write::BzEncoder;
use tar::Builder;
use tempfile::TempDir;
use zip::write::FileOptions;

use super::super::archive::{
    download_package, extract_root_archive, extract_tar_root_archive, extract_tools_archive,
};
use super::super::report::pip_wrapper_names;
use super::super::runtime_support::ensure_unix_runtime_aliases;
use super::super::types::InstallPlan;
use super::support::test_context;
use crate::error::EnchiError;

#[test]
fn extract_tools_archive_strips_prefix() {
    let temp = TempDir::new().expect("tempdir");
    let archive_path = temp.path().join("test.nupkg");
    let output_dir = temp.path().join("out");
    let file = fs::File::create(&archive_path).expect("archive");
    let mut writer = zip::ZipWriter::new(file);
    let options = FileOptions::<()>::default();
    writer.add_directory("tools/Lib/", options).expect("dir");
    writer
        .start_file("tools/python.exe", options)
        .expect("file");
    writer.write_all(b"python").expect("write");
    writer
        .start_file("tools/Lib/test.py", options)
        .expect("file");
    writer.write_all(b"pass").expect("write");
    writer.finish().expect("finish");

    extract_tools_archive(&archive_path, &output_dir).expect("extract");

    assert!(output_dir.join("python.exe").is_file());
    assert!(output_dir.join("Lib").join("test.py").is_file());
    assert!(!output_dir.join("tools").exists());
}

#[test]
fn extract_root_archive_strips_top_level_directory() {
    let temp = TempDir::new().expect("tempdir");
    let archive_path = temp.path().join("test.zip");
    let output_dir = temp.path().join("out");
    let file = fs::File::create(&archive_path).expect("archive");
    let mut writer = zip::ZipWriter::new(file);
    let options = FileOptions::<()>::default();
    writer.add_directory("runtime/Lib/", options).expect("dir");
    writer
        .start_file("runtime/python.exe", options)
        .expect("file");
    writer.write_all(b"python").expect("write");
    writer
        .start_file("runtime/Lib/test.py", options)
        .expect("file");
    writer.write_all(b"pass").expect("write");
    writer.finish().expect("finish");

    extract_root_archive(&archive_path, &output_dir).expect("extract");

    assert!(output_dir.join("python.exe").is_file());
    assert!(output_dir.join("Lib").join("test.py").is_file());
    assert!(!output_dir.join("runtime").exists());
}

#[test]
fn extract_tar_root_archive_strips_top_level_directory() {
    let temp = TempDir::new().expect("tempdir");
    let archive_path = temp.path().join("test.tar.bz2");
    let output_dir = temp.path().join("out");
    let file = fs::File::create(&archive_path).expect("archive");
    let encoder = BzEncoder::new(file, Compression::best());
    let mut builder = Builder::new(encoder);

    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Directory);
    header.set_mode(0o755);
    header.set_size(0);
    header.set_cksum();
    builder
        .append_data(&mut header, "runtime/Lib", std::io::empty())
        .expect("dir");

    let mut file_header = tar::Header::new_gnu();
    file_header.set_mode(0o755);
    file_header.set_size(6);
    file_header.set_cksum();
    builder
        .append_data(&mut file_header, "runtime/bin/pypy3", &b"python"[..])
        .expect("binary");

    let mut lib_header = tar::Header::new_gnu();
    lib_header.set_mode(0o644);
    lib_header.set_size(4);
    lib_header.set_cksum();
    builder
        .append_data(&mut lib_header, "runtime/Lib/test.py", &b"pass"[..])
        .expect("lib");
    let encoder = builder.into_inner().expect("encoder");
    encoder.finish().expect("finish");

    extract_tar_root_archive(&archive_path, &output_dir).expect("extract");

    assert!(output_dir.join("bin").join("pypy3").is_file());
    assert!(output_dir.join("Lib").join("test.py").is_file());
    assert!(!output_dir.join("runtime").exists());
}

#[test]
fn extract_root_archive_skips_zip_slip_entries() {
    let temp = TempDir::new().expect("tempdir");
    let archive_path = temp.path().join("slip.zip");
    let output_dir = temp.path().join("out");
    let outside = temp.path().join("evil.txt");
    let file = fs::File::create(&archive_path).expect("archive");
    let mut writer = zip::ZipWriter::new(file);
    let options = FileOptions::<()>::default();
    writer
        .start_file("../evil.txt", options)
        .expect("slip entry");
    writer.write_all(b"pwned").expect("write");
    writer
        .start_file("runtime/safe.txt", options)
        .expect("safe entry");
    writer.write_all(b"ok").expect("write");
    writer.finish().expect("finish");

    extract_root_archive(&archive_path, &output_dir).expect("extract");

    assert!(!outside.exists());
    assert!(output_dir.join("safe.txt").is_file());
}

#[test]
fn pip_wrapper_names_include_versioned_commands() {
    assert_eq!(
        pip_wrapper_names("3.13.12"),
        vec!["pip".to_string(), "pip3".to_string(), "pip3.13".to_string()]
    );
}

#[test]
fn unix_runtime_aliases_create_python_and_pip_links() {
    let temp = TempDir::new().expect("tempdir");
    let prefix = temp.path().join("runtime");
    let bin = prefix.join("bin");
    fs::create_dir_all(&bin).expect("bin");
    fs::write(bin.join("python3"), "").expect("python3");
    fs::write(bin.join("pip3"), "").expect("pip3");

    ensure_unix_runtime_aliases(&prefix, "3.12.10").expect("aliases");

    assert!(bin.join("python").exists());
    assert!(bin.join("pip").exists());
}

/// A plan whose publisher can't be reached and publishes nothing: `.invalid` never resolves.
pub(super) fn unverifiable_plan(temp: &std::path::Path) -> InstallPlan {
    InstallPlan {
        requested_version: "3.14.0".to_string(),
        resolved_version: "3.14.0".to_string(),
        family: "CPython".to_string(),
        provider: "test-mirror".to_string(),
        architecture: "x64".to_string(),
        runtime_version: "3.14.0".to_string(),
        free_threaded: false,
        package_name: "Python-3.14.0.tgz".to_string(),
        package_version: "3.14.0".to_string(),
        download_url: "https://example.invalid/Python-3.14.0.tgz".to_string(),
        cache_path: temp.join("Python-3.14.0.tgz"),
        install_dir: temp.join("versions"),
        python_executable: temp.join("python"),
        bootstrap_pip: false,
        create_base_venv: false,
        base_venv_path: None,
    }
}

#[test]
fn without_a_publisher_checksum_nothing_is_downloaded_and_the_cache_is_kept() {
    let (temp, ctx) = test_context();
    let plan = unverifiable_plan(temp.path());
    fs::write(&plan.cache_path, b"cached").expect("cache");

    let mut messages = Vec::new();
    let mut record = |line: String| messages.push(line);
    let error = download_package(&ctx, &plan, Some(&mut record)).expect_err("unverifiable");

    assert!(matches!(error, EnchiError::MissingChecksum(_)), "{error}");
    assert!(
        error.to_string().contains("enchi install --list"),
        "{error}"
    );
    assert_eq!(fs::read(&plan.cache_path).expect("kept"), b"cached");
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn a_cached_package_matching_its_saved_digest_is_reused_offline() {
    let (temp, ctx) = test_context();
    let plan = unverifiable_plan(temp.path());
    fs::write(&plan.cache_path, b"abc").expect("cache");
    fs::write(
        temp.path().join("Python-3.14.0.tgz.digest"),
        "sha256 ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n",
    )
    .expect("sidecar");

    download_package(&ctx, &plan, None).expect("cached");
}

#[test]
fn a_download_that_does_not_match_is_deleted_and_says_what_to_do() {
    let (temp, ctx) = test_context();
    let mut server = mockito::Server::new();
    let _package = server
        .mock("GET", "/Python-3.14.0.tgz")
        .with_body("not what was published")
        .create();
    let _checksum = server
        .mock("GET", "/Python-3.14.0.tgz.sha256")
        .with_body("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        .create();
    let mut plan = unverifiable_plan(temp.path());
    plan.download_url = format!("{}/Python-3.14.0.tgz", server.url());
    fs::write(&plan.cache_path, b"stale").expect("cache");

    let error = download_package(&ctx, &plan, None).expect_err("mismatch");

    assert!(
        matches!(error, EnchiError::ChecksumMismatch { .. }),
        "{error}"
    );
    assert!(!plan.cache_path.exists());
    assert!(
        error.to_string().contains("enchi install --list"),
        "{error}"
    );
}
