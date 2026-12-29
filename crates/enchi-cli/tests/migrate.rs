// ./crates/enchi-cli/tests/migrate.rs
//! End-to-end coverage for `enchi migrate` with the real binary.
//!
//! Each test runs in an isolated HOME, so no real shell profile or install is touched. The roots
//! here hold no runtimes (installing one needs the network); the engine's handling of runtimes and
//! venvs, failures and resuming is covered with a fake backend in `enchi-core`.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

struct Sandbox {
    _temp: TempDir,
    home: PathBuf,
    bundle: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        // Several copies of the (large, in debug builds) binary end up here, and /tmp is often a
        // small tmpfs, so use Cargo's on-disk scratch directory.
        let temp = tempfile::Builder::new()
            .prefix("migrate-")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .expect("tempdir");
        let home = temp.path().join("home");
        let bundle = temp.path().join("bundle");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&bundle).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_enchi"), bundle.join("enchi")).expect("copy enchi");
        Self {
            _temp: temp,
            home,
            bundle,
        }
    }

    fn old_root(&self) -> PathBuf {
        self.home.join(".pyenv")
    }

    fn new_root(&self) -> PathBuf {
        self.home.join(".enchi")
    }

    fn backup(&self) -> PathBuf {
        self.home.join(".pyenv.pre-enchi")
    }

    fn bashrc(&self) -> String {
        fs::read_to_string(self.home.join(".bashrc")).unwrap_or_default()
    }

    /// A root like an older install that holds nothing needing a download: a program, settings, a
    /// cache and a version file.
    fn seed_old_root(&self) {
        let root = self.old_root();
        for (path, text) in [
            ("bin/pyenv", "old pyenv-native program"),
            ("config.toml", "[install]\narch = \"auto\"\n"),
            ("cache/packages/Python-3.15.2.tgz", "tarball"),
            ("version", "system\n"),
            ("shims/python", "shim"),
            ("logs/install.log", "log"),
        ] {
            let target = root.join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, text).unwrap();
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        let program = self.bundle.join("enchi");
        let mut attempts = 0;
        loop {
            let result = Command::new(&program)
                .args(args)
                .env("HOME", &self.home)
                .env("SHELL", "/bin/bash")
                .env("PYENV_ROOT", self.old_root())
                .env_remove("ENCHI_ROOT")
                .env_remove("ENCHI_VERSION")
                .output();
            match result {
                Err(error)
                    if error.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 40 =>
                {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                other => return other.expect("run enchi"),
            }
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        text(&output.stdout),
        text(&output.stderr)
    );
    text(&output.stdout)
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

#[test]
fn the_plan_describes_the_root_and_changes_nothing() {
    let sb = Sandbox::new();
    sb.seed_old_root();
    // Something that looks like a runtime, which would be installed again.
    let runtime = sb.old_root().join("versions/3.14.10/bin");
    fs::create_dir_all(&runtime).unwrap();
    fs::write(runtime.join("python"), "").unwrap();

    let out = ok(&sb.run(&["migrate"]));
    assert!(out.contains("reinstall"), "{out}");
    assert!(out.contains("3.14.10"), "{out}");
    assert!(out.contains("config.toml"), "{out}");
    assert!(out.contains("Nothing was changed"), "{out}");
    assert!(
        !sb.new_root().exists(),
        "a plan must not create the new root"
    );
    assert!(!is_link(&sb.old_root()));
    assert!(!sb.bashrc().contains("enchi init"));
}

#[test]
fn the_plan_is_available_as_json() {
    let sb = Sandbox::new();
    sb.seed_old_root();
    let json: serde_json::Value =
        serde_json::from_str(&ok(&sb.run(&["migrate", "--json"]))).expect("JSON plan");
    assert_eq!(json["to"], sb.new_root().display().to_string());
    assert_eq!(json["compat_link"], true);
    assert!(json["blockers"].as_array().unwrap().is_empty());
    let items = json["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|i| i["name"] == "config.toml" && i["action"] == "copy")
    );
    assert!(
        items
            .iter()
            .any(|i| i["name"] == "bin" && i["action"] == "install")
    );
}

#[test]
fn a_root_that_cannot_move_is_refused_with_the_reason() {
    let sb = Sandbox::new();
    // No old root at all.
    let output = sb.run(&["migrate"]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("nothing to migrate"),
        "{}",
        text(&output.stderr)
    );

    sb.seed_old_root();
    fs::create_dir_all(sb.new_root()).unwrap();
    fs::write(sb.new_root().join("something"), "x").unwrap();
    let output = sb.run(&["migrate", "--apply"]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("not empty"),
        "{}",
        text(&output.stderr)
    );
    assert!(
        sb.old_root().join("bin/pyenv").is_file(),
        "the old root is untouched"
    );
}

#[test]
fn apply_then_rollback_then_apply_then_cleanup() {
    let sb = Sandbox::new();
    sb.seed_old_root();

    // --- apply
    let out = ok(&sb.run(&["migrate", "--apply"]));
    assert!(out.contains("migration complete"), "{out}");
    assert!(sb.new_root().join("bin/enchi").is_file());
    assert!(
        !sb.new_root().join("bin/pyenv").exists(),
        "no pyenv command comes along"
    );
    assert_eq!(
        fs::read_to_string(sb.new_root().join("config.toml")).unwrap(),
        "[install]\narch = \"auto\"\n"
    );
    assert!(
        sb.new_root()
            .join("cache/packages/Python-3.15.2.tgz")
            .is_file()
    );
    assert!(is_link(&sb.old_root()), "~/.pyenv is now a link");
    assert_eq!(fs::read_link(sb.old_root()).unwrap(), sb.new_root());
    assert_eq!(
        fs::read_to_string(sb.backup().join("bin/pyenv")).unwrap(),
        "old pyenv-native program",
        "the old root is kept as a backup"
    );
    let rc = sb.bashrc();
    assert!(rc.contains("enchi init"), "{rc}");
    assert!(rc.contains(&sb.new_root().display().to_string()), "{rc}");

    // The old path still reaches the new root.
    assert!(sb.old_root().join("config.toml").is_file());

    // --- already finished
    let again = sb.run(&["migrate", "--apply"]);
    assert!(!again.status.success());
    assert!(
        text(&again.stderr).contains("already finished"),
        "{}",
        text(&again.stderr)
    );

    // --- rollback
    let out = ok(&sb.run(&["migrate", "--rollback"]));
    assert!(out.contains("rolled back"), "{out}");
    assert!(!is_link(&sb.old_root()));
    assert!(sb.old_root().join("config.toml").is_file());
    assert!(!sb.backup().exists());
    assert!(
        sb.bashrc().contains(&sb.old_root().display().to_string()),
        "the profile points at the old root again: {}",
        sb.bashrc()
    );
    assert!(
        sb.new_root().exists(),
        "rollback leaves the new root for you to delete"
    );
    let cleanup = sb.run(&["migrate", "--cleanup"]);
    assert!(
        !cleanup.status.success(),
        "nothing to clean up after a rollback"
    );

    // --- apply again (the new root has to go first) and clean up
    let blocked = sb.run(&["migrate", "--apply"]);
    assert!(
        text(&blocked.stderr).contains("not empty"),
        "{}",
        text(&blocked.stderr)
    );
    fs::remove_dir_all(sb.new_root()).unwrap();
    ok(&sb.run(&["migrate", "--apply"]));
    assert!(sb.backup().is_dir());
    let out = ok(&sb.run(&["migrate", "--cleanup"]));
    // Only what was replaced goes; settings and anything unrecognised stay for the person.
    assert!(out.contains("the rest is kept"), "{out}");
    assert!(!sb.backup().join("bin/pyenv").exists());
    assert!(!sb.backup().join("cache/packages").exists());
    assert!(sb.backup().join("config.toml").is_file());
    assert!(sb.backup().join("shims/python").is_file());
    assert!(
        sb.new_root().join("bin/enchi").is_file(),
        "cleanup never touches the new root"
    );
}

#[test]
fn no_compat_link_leaves_the_old_root_where_it_is() {
    let sb = Sandbox::new();
    sb.seed_old_root();
    let out = ok(&sb.run(&["migrate", "--apply", "--no-compat-link", "--no-cache"]));
    assert!(out.contains("migration complete"), "{out}");
    assert!(!is_link(&sb.old_root()));
    assert!(!sb.backup().exists());
    assert_eq!(
        fs::read_to_string(sb.old_root().join("bin/pyenv")).unwrap(),
        "old pyenv-native program"
    );
    assert!(
        !sb.new_root()
            .join("cache/packages/Python-3.15.2.tgz")
            .exists(),
        "--no-cache leaves the old downloads behind (the installer still makes an empty cache folder)"
    );
    assert!(sb.bashrc().contains("enchi init"));
}

#[test]
fn another_pyenv_is_offered_for_import_and_left_alone() {
    let sb = Sandbox::new();
    let root = sb.old_root();
    for path in ["libexec/pyenv", "versions/miniconda3-latest/bin/python"] {
        let target = root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, "").unwrap();
    }

    let json: serde_json::Value =
        serde_json::from_str(&ok(&sb.run(&["migrate", "--json"]))).expect("JSON plan");
    assert_eq!(json["kind"], "import");
    assert_eq!(json["from"], root.display().to_string());
    assert_eq!(json["to"], sb.new_root().display().to_string());
    let out = ok(&sb.run(&["migrate"]));
    assert!(out.contains("Import "), "{out}");
    assert!(out.contains("pyenv and its folder are only read"), "{out}");
    assert!(!sb.new_root().join("versions").exists());
    assert!(!is_link(&root));
    assert!(!root.join("bin").exists());
}
