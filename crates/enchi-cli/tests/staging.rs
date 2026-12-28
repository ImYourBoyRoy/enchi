// ./crates/enchi-cli/tests/staging.rs
//! A source build's working folders, left behind by an interrupted install, are neither listed
//! nor given shims. Runs the real binary against a throwaway root.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn program(path: &Path) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, "#!/bin/sh\n").expect("program");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("executable");
}

/// Standard output and standard error of a command that has to succeed.
fn enchi_outputs(root: &Path, args: &[&str]) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_enchi"))
        .args(args)
        .current_dir(root)
        .env("ENCHI_ROOT", root)
        .env_remove("ENCHI_VERSION")
        .output()
        .expect("run enchi");
    assert!(
        output.status.success(),
        "`enchi {args:?}` failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn enchi(root: &Path, args: &[&str]) -> String {
    enchi_outputs(root, args).0
}

#[test]
fn rehash_drops_staging_shims_and_versions_leaves_the_folders_out() {
    let root = tempfile::tempdir().expect("temp dir");
    let versions = root.path().join("versions");
    let shims = root.path().join("shims");
    program(&versions.join("3.14.0/bin/python"));
    // Releases up to 0.10.0 took these for a runtime's commands.
    program(&versions.join("source/configure"));
    program(&versions.join("source/config.guess"));
    program(&versions.join("work/_bootstrap_python"));
    enchi(root.path(), &["rehash"]);
    let junk = ["configure", "config.guess", "_bootstrap_python"];
    assert!(junk.iter().all(|name| shims.join(name).is_file()));

    fs::rename(
        versions.join("source"),
        versions.join(".building-source-3.14.1-1-2"),
    )
    .expect("source folder");
    fs::rename(
        versions.join("work"),
        versions.join(".building-work-3.14.1-1-2"),
    )
    .expect("work folder");
    enchi(root.path(), &["rehash"]);

    assert!(junk.iter().all(|name| !shims.join(name).exists()));
    assert!(shims.join("python").is_file());
    assert_eq!(enchi(root.path(), &["versions", "--bare"]), "3.14.0\n");
}

#[test]
fn versions_says_which_command_deals_with_an_interrupted_install() {
    let root = tempfile::tempdir().expect("temp dir");
    let versions = root.path().join("versions");
    program(&versions.join("3.14.0/bin/python"));
    // Above any process id a system hands out, so never a running build.
    fs::create_dir_all(versions.join(".building-work-3.14.1-999999999-1")).expect("leftover");

    let (stdout, stderr) = enchi_outputs(root.path(), &["versions"]);
    assert!(
        stdout.contains("3.14.0") && !stdout.contains("3.14.1"),
        "{stdout}"
    );
    assert!(
        stderr.contains("3.14.1") && stderr.contains("enchi doctor --fix"),
        "{stderr}"
    );
}
