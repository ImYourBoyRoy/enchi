// ./crates/enchi-core/src/installer/uninstall/tests.rs
use super::*;
use std::collections::BTreeSet;
use std::path::PathBuf;
use tempfile::TempDir;

fn write(path: PathBuf) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "x").unwrap();
    path
}

/// A root with everything Enchi creates in it.
fn fake_install(temp: &TempDir) -> InstallLayout {
    let layout = InstallLayout::new(temp.path().join("work").join(".enchi"));
    for dir in layout.managed_dirs() {
        fs::create_dir_all(dir).unwrap();
    }
    let root = layout.root();
    write(layout.cli_exe());
    write(layout.mcp_exe());
    write(root.join("versions/3.12.0/.enchi-install.json"));
    write(root.join("versions/3.12.0/lib/site-packages/requests.py"));
    write(root.join("venvs/3.12.0/api/pyvenv.cfg"));
    write(root.join("cache/packages/Python-3.12.0.tgz"));
    write(root.join("logs/install-20260101.log"));
    write(root.join("shims/.enchi-shims.json"));
    write(root.join("share/enchi/notes"));
    write(root.join("libraries/openssl-3.5/.enchi-library"));
    write(root.join("libraries/openssl-3.5/lib/libssl.so.3"));
    write(root.join("libraries/.openssl-3.5.lock"));
    write(root.join("version"));
    write(root.join("config.toml"));
    layout
}

/// Things a person can have in a root that Enchi did not create.
fn user_files(root: &Path) -> Vec<PathBuf> {
    [
        "notes.txt",
        "projects/thesis/main.py",
        "bin/my-script",
        "bin/rustup",
        "bin/pyenv",
        "bin/pyenv.old-backup",
        "shims/my-wrapper",
        "share/applications/other.desktop",
        "share/icons/hicolor/32x32/apps/other.png",
        "versions/handmade/important.txt",
        "libraries/my-own/libfoo.so",
        "venvs/3.12.0/not-a-venv/data.csv",
        "venvs/readme.txt",
        "cache/pip/wheel.whl",
        "logs/server.log",
        "enchi.d/install/my-hook.sh",
        "plugins/mine/plugin.sh",
    ]
    .iter()
    .map(|relative| write(root.join(relative)))
    .collect()
}

fn files_under(dir: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && !removal::is_link(&path) {
            found.extend(files_under(&path));
        } else {
            found.insert(path);
        }
    }
    found
}

fn uninstall(layout: &InstallLayout, remove_data: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut sink = |line: &str| lines.push(line.to_string());
    let mut reporter = Reporter::new(&mut sink);
    remove_files(&mut reporter, layout, remove_data).unwrap();
    lines
}

#[test]
fn refuses_unsafe_roots() {
    let temp = TempDir::new().unwrap();
    let empty = temp.path().join("not-an-install");
    fs::create_dir_all(&empty).unwrap();
    let dotted = fake_install(&temp).root().join("..");
    for bad in [
        PathBuf::from("/"),
        PathBuf::from("relative/path"),
        empty.clone(),
        dotted,
    ] {
        assert!(
            assert_safe_root(&InstallLayout::new(bad.clone())).is_err(),
            "{bad:?} must be refused"
        );
    }
    if let Some(home) = profile::home_dir() {
        assert!(assert_safe_root(&InstallLayout::new(home)).is_err());
    }
}

/// /usr/local after the macOS package, or Termux's $PREFIX: `bin/enchi` is there, and so is
/// everything else the user has installed.
#[test]
fn refuses_the_prefix_of_a_packaged_install() {
    let temp = TempDir::new().unwrap();
    let layout = fake_install(&temp);
    write(layout.root().join("share/enchi/install-source"));
    for remove_data in [false, true] {
        let mut options = SelfUninstallOptions::new(layout.root());
        options.remove_data = remove_data;
        options.yes = true;
        options.keep_shell_integration = true;
        let error = run_self_uninstall(&options, &mut |_| {}).unwrap_err();
        assert!(error.contains("system package"), "{error}");
        assert!(layout.cli_exe().is_file());
    }
}

#[test]
fn accepts_a_real_install_root() {
    let temp = TempDir::new().unwrap();
    assert!(assert_safe_root(&fake_install(&temp)).is_ok());
}

#[test]
fn by_default_only_the_programs_go() {
    let temp = TempDir::new().unwrap();
    let layout = fake_install(&temp);
    let mine = user_files(layout.root());
    uninstall(&layout, false);
    assert!(!layout.cli_exe().exists());
    assert!(!layout.mcp_exe().exists());
    for kept in [
        "versions/3.12.0/lib/site-packages/requests.py",
        "venvs/3.12.0/api/pyvenv.cfg",
        "cache/packages/Python-3.12.0.tgz",
        "libraries/openssl-3.5/lib/libssl.so.3",
        "version",
        "config.toml",
    ] {
        assert!(layout.root().join(kept).is_file(), "{kept}");
    }
    for path in mine {
        assert!(path.is_file(), "{}", path.display());
    }
}

#[test]
fn removing_data_still_leaves_everything_enchi_did_not_create() {
    let temp = TempDir::new().unwrap();
    let layout = fake_install(&temp);
    let mine = user_files(layout.root());
    let said = uninstall(&layout, true).join("\n");
    for gone in [
        "versions/3.12.0",
        "venvs/3.12.0/api",
        "cache/packages",
        "logs/install-20260101.log",
        "share/enchi",
        "libraries/openssl-3.5",
        "libraries/.openssl-3.5.lock",
        "version",
        "config.toml",
    ] {
        assert!(!layout.root().join(gone).exists(), "{gone}");
    }
    for path in &mine {
        assert!(path.is_file(), "{}", path.display());
    }
    assert!(said.contains("Left in place"), "{said}");
    assert!(said.contains("notes.txt"), "{said}");
    // Nothing is left but the person's files.
    let expected: BTreeSet<PathBuf> = mine.into_iter().collect();
    assert_eq!(files_under(layout.root()), expected);
}

#[test]
fn keeping_data_removes_the_installer_logs_and_no_other_log() {
    let temp = TempDir::new().unwrap();
    let layout = fake_install(&temp);
    let root = layout.root();
    let installer = write(root.join("logs/install-20261229-073008.log"));
    let other = [
        write(root.join("logs/install-notes.log")),
        write(root.join("logs/build-3.12.0.log")),
    ];

    uninstall(&layout, false);

    assert!(!installer.exists());
    for path in &other {
        assert!(path.is_file(), "{}", path.display());
    }
}

/// What a fresh install that was never used holds: the program and the installer's logs.
#[test]
fn an_unused_install_goes_completely_without_removing_data() {
    let temp = TempDir::new().unwrap();
    let layout = InstallLayout::new(temp.path().join("work").join(".enchi"));
    for dir in layout.managed_dirs() {
        fs::create_dir_all(dir).unwrap();
    }
    write(layout.cli_exe());
    write(layout.mcp_exe());
    write(layout.root().join("logs/install-20261229-073008.log"));

    uninstall(&layout, false);

    assert!(!layout.root().exists(), "{:?}", files_under(layout.root()));
}

#[test]
fn a_root_with_nothing_else_in_it_goes_completely() {
    let temp = TempDir::new().unwrap();
    let layout = fake_install(&temp);
    uninstall(&layout, true);
    assert!(!layout.root().exists());
}

#[test]
fn the_dry_run_names_exactly_what_the_uninstall_deletes() {
    for remove_data in [false, true] {
        let temp = TempDir::new().unwrap();
        let layout = fake_install(&temp);
        user_files(layout.root());
        let planned = planned_items(&layout, remove_data);
        let before = files_under(layout.root());
        uninstall(&layout, remove_data);
        let after = files_under(layout.root());
        for gone in before.difference(&after) {
            assert!(
                planned.iter().any(|item| gone.starts_with(item.path())),
                "{} was deleted without being listed",
                gone.display()
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn links_that_lead_outside_the_root_are_never_followed() {
    use std::os::unix::fs::symlink;

    let temp = TempDir::new().unwrap();
    let layout = fake_install(&temp);
    let root = layout.root();
    let outside = temp.path().join("outside");
    let precious = [
        write(outside.join("python/.enchi-install.json")),
        write(outside.join("env/pyvenv.cfg")),
        write(outside.join("packages/wheel")),
        write(outside.join("runtime-venvs/api/pyvenv.cfg")),
        write(outside.join("share/enchi/keep")),
    ];
    symlink(outside.join("python"), root.join("versions/linked")).unwrap();
    symlink(outside.join("env"), root.join("venvs/3.12.0/linked")).unwrap();
    symlink(outside.join("runtime-venvs"), root.join("venvs/3.13.0")).unwrap();
    fs::remove_dir_all(root.join("cache/packages")).unwrap();
    symlink(outside.join("packages"), root.join("cache/packages")).unwrap();
    symlink(&outside, root.join("versions/3.12.0/out")).unwrap();

    uninstall(&layout, true);
    for path in precious {
        assert!(path.is_file(), "{}", path.display());
    }
}

#[test]
fn uninstalling_from_a_pyenv_checkout_leaves_pyenv_alone() {
    let temp = TempDir::new().unwrap();
    let layout = fake_install(&temp);
    let root = layout.root();
    let theirs = [
        write(root.join("libexec/pyenv-rehash")),
        write(root.join("bin/pyenv-build")),
        write(root.join("shims/python")),
    ];
    let mut options = SelfUninstallOptions::new(root);
    options.remove_data = true;
    options.yes = true;
    options.keep_shell_integration = true;
    assert!(run_self_uninstall(&options, &mut |_| {}).is_err());

    uninstall(&layout, false);
    for path in theirs {
        assert!(path.is_file(), "{}", path.display());
    }
    assert!(!layout.cli_exe().exists());
}

#[test]
fn noninteractive_uninstall_requires_yes() {
    let temp = TempDir::new().unwrap();
    let layout = fake_install(&temp);
    let options = SelfUninstallOptions::new(layout.root());
    if !io::stdin().is_terminal() {
        assert!(confirm(&options, &layout).is_err());
    }
}
