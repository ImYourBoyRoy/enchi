// ./crates/enchi-core/src/install/tests/openssl_tests.rs
use std::fs;

use super::super::openssl::{
    FALLBACK_SHA256, FALLBACK_VERSION, Line, line_for, newest_in_line, parse_sha256,
    with_apple_silicon_target,
};

#[test]
fn only_releases_that_know_openssl_1_1_get_the_maintained_line() {
    let temp = tempfile::tempdir().expect("tempdir");
    let source = temp.path().join("Modules");
    fs::create_dir_all(&source).expect("modules");
    let line_of = |ssl: &str| {
        fs::write(source.join("_ssl.c"), ssl).expect("ssl");
        line_for(temp.path())
    };

    // 2.7.13 and 3.5.3 on spell the version check like this.
    assert_eq!(
        line_of("#if (OPENSSL_VERSION_NUMBER >= 0x10100000L)\n"),
        Line::Maintained
    );
    assert_eq!(line_of("#ifdef OPENSSL_VERSION_1_1\n"), Line::Maintained);
    assert_eq!(
        line_of("#if OPENSSL_VERSION_NUMBER >= 0x1000100fL\n"),
        Line::Legacy
    );
}

#[test]
fn the_newest_patch_of_the_line_is_picked_by_number() {
    let releases = r#"[
        {"tag_name": "openssl-4.0.4"},
        {"tag_name": "openssl-3.5.9"},
        {"tag_name": "openssl-3.5.10"},
        {"tag_name": "openssl-3.5.11-beta1", "prerelease": true},
        {"tag_name": "openssl-3.5.12", "draft": true},
        {"tag_name": "openssl-3.6.5"}
    ]"#;

    assert_eq!(newest_in_line(releases, "3.5").as_deref(), Some("3.5.10"));
    assert_eq!(newest_in_line(releases, "3.9"), None);
    assert_eq!(newest_in_line("rate limit exceeded", "3.5"), None);
}

#[test]
fn a_checksum_file_has_to_hold_a_sha256() {
    let digest = "809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03";

    let parsed = parse_sha256(&format!("{digest} *openssl-3.5.10.tar.gz\n")).expect("digest");

    assert_eq!(parsed.len(), 32);
    assert_eq!(parsed[..2], [0x80, 0x9c]);
    assert_eq!(parse_sha256("<html>Not Found</html>"), None);
    assert_eq!(parse_sha256(&digest[..40]), None);
}

#[test]
fn openssl_1_0_2_gets_an_apple_silicon_target_in_its_table() {
    let table = "my %table=(\n\"darwin64-x86_64-cc\",\"cc:-arch x86_64\",\n);\n";

    let patched = with_apple_silicon_target(table).expect("target");

    let lines: Vec<&str> = patched.lines().collect();
    assert!(lines[1].starts_with("\"darwin64-arm64-cc\",\"cc:-arch arm64 "));
    assert!(lines[1].ends_with(".dylib\","));
    assert_eq!(lines[2], "\"darwin64-x86_64-cc\",\"cc:-arch x86_64\",");
    assert_eq!(with_apple_silicon_target("my %table=();\n"), None);
}

#[test]
fn the_built_in_release_is_usable_without_the_release_list() {
    assert!(FALLBACK_VERSION.starts_with("3.5."));
    assert!(parse_sha256(FALLBACK_SHA256).is_some());
}
