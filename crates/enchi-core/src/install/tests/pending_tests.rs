// ./crates/enchi-core/src/install/tests/pending_tests.rs
//! Interrupted installs: what gets finished, what gets removed, and what is left alone.

use std::fs;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use crate::catalog::installed_version_names;
use crate::context::AppContext;
use crate::removal;
use crate::test_support::context;

use super::super::pending::{Claim, Leftover, Stage, discard_interrupted, interrupted};
use super::super::types::{INSTALL_RECEIPT_FILE, InstallPlan};

/// Tests that start programs run alongside, and a starting one holds a lock for a moment.
const WAIT: Duration = Duration::from_secs(5);
/// Above any process id a system hands out, so never a running one.
const GONE: u32 = 999_999_999;

fn plan(ctx: &AppContext, version: &str) -> InstallPlan {
    let install_dir = ctx.versions_dir().join(version);
    InstallPlan {
        requested_version: version.to_string(),
        resolved_version: version.to_string(),
        family: "CPython".to_string(),
        provider: "linux-cpython-source".to_string(),
        architecture: "x64".to_string(),
        runtime_version: version.to_string(),
        free_threaded: false,
        package_name: format!("Python-{version}.tgz"),
        package_version: version.to_string(),
        download_url: "https://invalid.invalid/python.tgz".to_string(),
        cache_path: ctx.cache_dir().join("packages").join("python.tgz"),
        python_executable: install_dir.join("bin").join("python"),
        install_dir,
        bootstrap_pip: false,
        create_base_venv: false,
        base_venv_path: None,
    }
}

/// What a process killed at `stage` leaves: its record, a runtime folder and working folders.
fn interrupted_at(ctx: &AppContext, version: &str, stage: Stage) -> (PathBuf, PathBuf) {
    let plan = plan(ctx, version);
    let claim = Claim::try_acquire(&ctx.versions_dir(), version, WAIT)
        .unwrap()
        .unwrap();
    claim.record(stage, &plan).unwrap();
    removal::mark_incomplete(&plan.install_dir).unwrap();
    fs::create_dir_all(plan.install_dir.join("bin")).unwrap();
    let staging = ctx
        .versions_dir()
        .join(format!(".building-work-{version}-{GONE}-1"));
    fs::create_dir_all(&staging).unwrap();
    (plan.install_dir, staging)
}

fn has_record(ctx: &AppContext, version: &str) -> bool {
    ctx.versions_dir()
        .join(format!(".install-{version}.json"))
        .exists()
}

#[test]
fn a_build_cut_short_is_not_installed_and_is_removed() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let (runtime, staging) = interrupted_at(&ctx, "3.14.1", Stage::Building);

    assert!(installed_version_names(&ctx).unwrap().is_empty());
    assert_eq!(
        interrupted(&ctx.versions_dir()),
        [("3.14.1".to_string(), Leftover::Discardable)]
    );
    assert_eq!(discard_interrupted(&ctx.versions_dir()), ["3.14.1"]);
    assert!(!runtime.exists() && !staging.exists() && !has_record(&ctx, "3.14.1"));
}

/// A migration, or the person, can put a runtime where a cut-off install left only its record.
#[test]
fn a_runtime_the_install_did_not_make_is_never_removed() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    for stage in [Stage::Building, Stage::Placed] {
        let (runtime, staging) = interrupted_at(&ctx, "3.14.1", stage);
        fs::remove_file(runtime.join(removal::INCOMPLETE_MARK)).unwrap();
        fs::write(runtime.join("bin").join("installed-by-hand"), "keep").unwrap();

        assert_eq!(installed_version_names(&ctx).unwrap(), ["3.14.1"]);
        assert!(interrupted(&ctx.versions_dir()).is_empty());
        assert!(discard_interrupted(&ctx.versions_dir()).is_empty());
        assert!(runtime.join("bin").join("installed-by-hand").is_file());
        assert!(!staging.exists() && !has_record(&ctx, "3.14.1"));
    }
}

#[test]
fn a_forced_reinstall_cut_short_gives_the_old_runtime_back() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    // Cut off during the download, and then during the build.
    for built in [false, true] {
        let (runtime, staging) = interrupted_at(&ctx, "3.14.1", Stage::Building);
        if !built {
            fs::remove_dir_all(&runtime).unwrap();
            fs::remove_dir_all(&staging).unwrap();
        }
        let parked = ctx
            .versions_dir()
            .join(format!(".replaced-3.14.1-{}-1", std::process::id()));
        fs::create_dir_all(&parked).unwrap();
        fs::write(parked.join("installed-by-hand"), "keep").unwrap();

        assert_eq!(discard_interrupted(&ctx.versions_dir()), ["3.14.1"]);
        assert!(runtime.join("installed-by-hand").is_file());
        assert!(!parked.exists() && !has_record(&ctx, "3.14.1"));
        fs::remove_dir_all(&runtime).unwrap();
    }
}

#[test]
fn an_install_that_is_still_running_is_left_alone() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let (runtime, staging) = interrupted_at(&ctx, "3.14.1", Stage::Building);
    let running = Claim::try_acquire(&ctx.versions_dir(), "3.14.1", WAIT)
        .unwrap()
        .unwrap();

    assert!(interrupted(&ctx.versions_dir()).is_empty());
    assert!(discard_interrupted(&ctx.versions_dir()).is_empty());
    assert!(Claim::for_install(&runtime).is_err());
    assert!(runtime.exists() && staging.exists() && has_record(&ctx, "3.14.1"));

    drop(running);
    assert_eq!(discard_interrupted(&ctx.versions_dir()), ["3.14.1"]);
}

#[test]
fn a_runtime_with_a_receipt_is_never_removed() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let (runtime, staging) = interrupted_at(&ctx, "3.14.1", Stage::Placed);
    fs::write(runtime.join(INSTALL_RECEIPT_FILE), "{}").unwrap();

    assert_eq!(installed_version_names(&ctx).unwrap(), ["3.14.1"]);
    assert!(discard_interrupted(&ctx.versions_dir()).is_empty());
    assert!(runtime.exists() && !staging.exists() && !has_record(&ctx, "3.14.1"));
}

#[test]
fn folders_left_without_a_record_go_but_the_runtime_beside_them_stays() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let versions = ctx.versions_dir();
    let alone = versions.join(format!(".building-source-3.13.2-{GONE}-1"));
    let beside = versions.join(format!(".installing-pypy3.11-7.3.19-{GONE}-1"));
    let runtime = versions.join("pypy3.11-7.3.19");
    let running = versions.join(format!(".building-work-3.12.9-{}-1", std::process::id()));
    for folder in [&alone, &beside, &runtime, &running] {
        fs::create_dir_all(folder).unwrap();
    }

    assert_eq!(
        interrupted(&versions),
        [
            ("3.13.2".to_string(), Leftover::Discardable),
            ("pypy3.11-7.3.19".to_string(), Leftover::Unsure),
        ]
    );
    assert_eq!(discard_interrupted(&versions), ["3.13.2"]);
    assert!(!alone.exists());
    assert!(beside.exists() && runtime.exists() && running.exists());
}

#[test]
#[cfg(unix)]
fn an_install_cut_short_after_its_files_arrived_is_finished() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let (runtime, staging) = interrupted_at(&ctx, "3.14.1", Stage::Placed);
    fake_python(&runtime.join("bin").join("python"));
    let plan = plan(&ctx, "3.14.1");

    assert_eq!(
        interrupted(&ctx.versions_dir()),
        [(
            "3.14.1".to_string(),
            Leftover::Finishable(Box::new(plan.clone()))
        )]
    );
    assert!(installed_version_names(&ctx).unwrap().is_empty());

    // The plan's address does not resolve, so this succeeds only without downloading.
    let outcome = crate::install::install_runtime_plan(&ctx, &plan, false).unwrap();

    assert!(outcome.receipt_path.is_file());
    assert_eq!(installed_version_names(&ctx).unwrap(), ["3.14.1"]);
    assert!(ctx.shims_dir().join("python").is_file());
    assert!(!runtime.join(removal::INCOMPLETE_MARK).exists());
    assert!(!staging.exists() && !has_record(&ctx, "3.14.1"));
}

#[test]
#[cfg(unix)]
fn a_hook_that_fails_while_finishing_does_not_start_the_build_again() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let (runtime, _) = interrupted_at(&ctx, "3.14.1", Stage::Placed);
    fake_python(&runtime.join("bin").join("python"));
    let hooks = ctx.root.join("enchi.d").join("install");
    fs::create_dir_all(&hooks).unwrap();
    fs::write(hooks.join("fail.sh"), "exit 3\n").unwrap();

    let error =
        crate::install::install_runtime_plan(&ctx, &plan(&ctx, "3.14.1"), false).unwrap_err();

    assert!(error.to_string().contains("fail.sh"), "{error}");
    assert_eq!(installed_version_names(&ctx).unwrap(), ["3.14.1"]);
    assert!(!has_record(&ctx, "3.14.1"));
}

#[cfg(unix)]
fn fake_python(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    fs::write(path, "#!/bin/sh\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
