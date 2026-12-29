// ./crates/enchi-core/src/migrate/tests.rs
//! Migration behaviour with a fake backend: planning, order of steps, failures that leave the old
//! root alone, resuming, the link swap, rollback and cleanup.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

#[cfg(unix)]
use super::engine::cleanup;
use super::engine::{ApplyOptions, Backend, apply, rollback};
use super::import::{apply_import, plan_import};
use super::journal::{Journal, Phase, Status};
use super::plan::{Action, ItemKind, MigrationKind, PlanOptions, human_bytes, plan};
use crate::venv::VenvPackages;

#[derive(Default)]
struct Fake {
    calls: Vec<String>,
    fail_runtimes: BTreeSet<String>,
    unreproducible: BTreeSet<String>,
    fail_carry: BTreeSet<String>,
}

impl Backend for Fake {
    fn inspect_venv(&self, python: &Path) -> Result<VenvPackages, String> {
        let name = python
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .unwrap()
            .to_string_lossy()
            .to_string();
        Ok(VenvPackages {
            count: 3,
            unreproducible: if self.unreproducible.contains(&name) {
                vec!["torch==2.14.1+cu126 (local build +cu126)".to_string()]
            } else {
                Vec::new()
            },
        })
    }

    fn install_enchi(&mut self, to: &Path, _: &mut dyn FnMut(&str)) -> Result<(), String> {
        self.calls.push("install_enchi".into());
        fs::create_dir_all(to.join("bin")).unwrap();
        fs::write(to.join("bin").join("enchi"), "binary").unwrap();
        Ok(())
    }

    fn install_runtime(
        &mut self,
        to: &Path,
        name: &str,
        _: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        self.calls.push(format!("install_runtime {name}"));
        if self.fail_runtimes.contains(name) {
            return Err("download failed".to_string());
        }
        let versions =
            crate::config::resolve_versions_dir(to, &crate::config::load_config(to).unwrap());
        let dir = versions.join(name);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join(".pyenv-install.json"), "{}").unwrap();
        Ok(())
    }

    fn carry_packages(
        &mut self,
        _python: &Path,
        _to: &Path,
        name: &str,
        _: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        self.calls.push(format!("carry_packages {name}"));
        if self.fail_carry.contains(name) {
            return Err("torch cannot be carried".to_string());
        }
        Ok(())
    }

    fn rehash(&mut self, _to: &Path, _: &mut dyn FnMut(&str)) -> Result<(), String> {
        self.calls.push("rehash".into());
        Ok(())
    }

    fn rebuild_venv(
        &mut self,
        _python: &Path,
        to: &Path,
        runtime: &str,
        name: &str,
        _: &mut dyn FnMut(&str),
    ) -> Result<String, String> {
        self.calls
            .push(format!("rebuild_venv {runtime}/envs/{name}"));
        let dir = to.join("venvs").join(runtime).join(name);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin").join("python"), "").unwrap();
        fs::write(dir.join("pyvenv.cfg"), "").unwrap();
        Ok("3 packages restored with exact versions".to_string())
    }

    fn rewire(&mut self, root: &Path, _: &mut dyn FnMut(&str)) -> Result<(), String> {
        self.calls.push(format!(
            "rewire {}",
            root.file_name().unwrap().to_string_lossy()
        ));
        Ok(())
    }
}

struct Sandbox {
    _home: TempDir,
    from: PathBuf,
    to: PathBuf,
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A root shaped like a real 0.7 install: two runtimes, a venv that can be rebuilt, one that cannot,
/// a classic env, an alias, settings, hooks and a cache.
fn sandbox() -> Sandbox {
    let home = tempfile::tempdir().unwrap();
    let from = home.path().join(".pyenv");
    let to = home.path().join(".enchi");
    write(&from.join("bin").join("pyenv"), "old binary");
    write(&from.join("config.toml"), "[install]\narch = \"auto\"\n");
    write(&from.join("version"), "3.15.2\n3.14.10\nmissing-runtime\n");
    write(
        &from
            .join("cache")
            .join("packages")
            .join("Python-3.15.2.tgz"),
        "tarball",
    );
    write(
        &from.join("pyenv.d").join("install").join("hook.sh"),
        "echo hi",
    );
    for runtime in ["3.14.10", "3.15.2"] {
        write(
            &from
                .join("versions")
                .join(runtime)
                .join("bin")
                .join("python"),
            "",
        );
        write(
            &from
                .join("versions")
                .join(runtime)
                .join(".pyenv-install.json"),
            "{}",
        );
    }
    // A classic pyenv-virtualenv environment inside a runtime.
    write(
        &from
            .join("versions")
            .join("3.15.2")
            .join("envs")
            .join("old-env")
            .join("pyvenv.cfg"),
        "home = /x",
    );
    write(
        &from
            .join("venvs")
            .join("3.15.2")
            .join("api")
            .join("bin")
            .join("python"),
        "",
    );
    write(
        &from
            .join("venvs")
            .join("3.15.2")
            .join("gpu")
            .join("bin")
            .join("python"),
        "",
    );
    for venv in ["api", "gpu"] {
        write(
            &from
                .join("venvs")
                .join("3.15.2")
                .join(venv)
                .join("pyvenv.cfg"),
            "home = /x",
        );
    }
    write(&from.join("shims").join("python"), "shim");
    write(&from.join("logs").join("install.log"), "log");
    write(&from.join("notes.txt"), "mine");
    Sandbox {
        from,
        to,
        _home: home,
    }
}

fn options() -> ApplyOptions {
    ApplyOptions {
        plan: PlanOptions {
            compat_link: false,
            keep_cache: true,
            ..PlanOptions::default()
        },
    }
}

fn find<'a>(plan: &'a super::plan::MigrationPlan, name: &str) -> &'a super::plan::PlanItem {
    plan.items
        .iter()
        .find(|item| item.name == name)
        .unwrap_or_else(|| panic!("no plan item {name}: {:?}", plan.items))
}

#[test]
fn the_plan_says_what_happens_to_everything_and_why() {
    let sb = sandbox();
    let mut fake = Fake::default();
    fake.unreproducible.insert("gpu".into());
    let migration = plan(&sb.from, &sb.to, &options().plan, &|p| fake.inspect_venv(p));

    assert!(migration.can_start(), "{:?}", migration.blockers);
    assert_eq!(find(&migration, "bin").action, Action::Install);
    assert_eq!(find(&migration, "config.toml").action, Action::Copy);
    assert_eq!(find(&migration, "pyenv.d").action, Action::Copy);
    assert_eq!(find(&migration, "cache").action, Action::Copy);
    assert_eq!(find(&migration, "3.14.10").action, Action::Reinstall);
    assert!(
        find(&migration, "3.14.10")
            .reason
            .contains("bakes its install path")
    );
    assert_eq!(find(&migration, "3.15.2/envs/api").action, Action::Rebuild);
    let gpu = find(&migration, "3.15.2/envs/gpu");
    assert_eq!(gpu.action, Action::Leave);
    assert!(gpu.reason.contains("+cu126"), "{}", gpu.reason);
    assert_eq!(
        find(&migration, "versions/3.15.2/envs/old-env").kind,
        ItemKind::Other
    );
    assert!(
        find(&migration, "versions/3.15.2/envs/old-env")
            .reason
            .contains("pyenv-virtualenv")
    );
    // Shims and logs are not items; stray files are mentioned.
    assert!(
        migration
            .items
            .iter()
            .all(|i| i.name != "shims" && i.name != "logs")
    );
    assert!(
        migration.warnings.iter().any(|w| w.contains("notes.txt")),
        "{:?}",
        migration.warnings
    );
    // A venv that stays behind means the old root must not be moved away.
    let mut linked = options().plan;
    linked.compat_link = true;
    let with_link = plan(&sb.from, &sb.to, &linked, &|p| fake.inspect_venv(p));
    assert!(!with_link.compat_link);
    assert!(
        with_link
            .warnings
            .iter()
            .any(|w| w.contains("no compatibility link"))
    );
}

#[test]
fn a_classic_checkout_and_its_plugins_stay_in_the_old_root() {
    let sb = sandbox();
    write(&sb.from.join("libexec").join("pyenv"), "classic");
    write(
        &sb.from
            .join("plugins")
            .join("pyenv-virtualenv")
            .join("bin")
            .join("x"),
        "",
    );
    let fake = Fake::default();
    let migration = plan(&sb.from, &sb.to, &options().plan, &|p| fake.inspect_venv(p));
    assert_eq!(find(&migration, "plugins").action, Action::Leave);
    assert_eq!(find(&migration, "pyenv.d").action, Action::Leave);
    assert_eq!(
        find(&migration, "classic pyenv checkout").action,
        Action::Leave
    );
}

#[test]
fn storage_inside_the_root_moves_with_it_and_outside_the_root_is_refused() {
    // A relative setting: the runtimes live in `runtimes/` and the cache in `dl/`, both under the root.
    let sb = sandbox();
    fs::rename(sb.from.join("versions"), sb.from.join("runtimes")).unwrap();
    fs::rename(sb.from.join("cache"), sb.from.join("dl")).unwrap();
    write(
        &sb.from.join("config.toml"),
        "[storage]\nversions_dir = \"runtimes\"\ncache_dir = \"dl\"\n",
    );
    let fake = Fake::default();
    let migration = plan(&sb.from, &sb.to, &options().plan, &|p| fake.inspect_venv(p));
    assert!(migration.can_start(), "{:?}", migration.blockers);
    assert_eq!(find(&migration, "3.14.10").action, Action::Reinstall);
    assert_eq!(find(&migration, "dl").kind, ItemKind::Cache);
    assert_eq!(
        find(&migration, "runtimes/3.15.2/envs/old-env").kind,
        ItemKind::Other
    );
    assert!(
        migration
            .warnings
            .iter()
            .all(|w| !w.contains("runtimes") && !w.contains("dl")),
        "the configured folders are Enchi's, not strays: {:?}",
        migration.warnings
    );

    // It applies: the runtime lands in the new root's own `runtimes/`.
    let mut fake = Fake::default();
    let journal = apply(&sb.from, &sb.to, &options(), &mut fake, false, &mut |_| {}).unwrap();
    assert_eq!(journal.phase, Phase::Complete);
    assert!(sb.to.join("runtimes/3.14.10/.pyenv-install.json").is_file());
    assert!(!sb.to.join("versions").exists());
    assert!(sb.to.join("dl/packages/Python-3.15.2.tgz").is_file());

    // An absolute setting outside the root cannot move.
    let outside = tempfile::tempdir().unwrap();
    let sb2 = sandbox();
    write(
        &sb2.from.join("config.toml"),
        &format!(
            "[storage]\nversions_dir = {:?}\n",
            outside.path().display().to_string()
        ),
    );
    let blockers = plan(&sb2.from, &sb2.to, &options().plan, &|p| {
        fake.inspect_venv(p)
    })
    .blockers;
    assert!(
        blockers
            .iter()
            .any(|b| b.contains("storage.versions_dir") && b.contains("outside folder")),
        "{blockers:?}"
    );

    // A fixed path inside the root is no better: the new settings would still point into the old
    // folder, and cleanup would take the only working copy.
    let sb4 = sandbox();
    let inside = sb4.from.join("versions").display().to_string();
    write(
        &sb4.from.join("config.toml"),
        &format!("[storage]\nversions_dir = {inside:?}\n"),
    );
    let blockers = plan(&sb4.from, &sb4.to, &options().plan, &|p| {
        fake.inspect_venv(p)
    })
    .blockers;
    assert!(
        blockers.iter().any(|b| b.contains("storage.versions_dir")),
        "{blockers:?}"
    );

    // A config that does not parse is a clear refusal, not a crash.
    let sb3 = sandbox();
    write(&sb3.from.join("config.toml"), "settings");
    let blockers = plan(&sb3.from, &sb3.to, &options().plan, &|p| {
        fake.inspect_venv(p)
    })
    .blockers;
    assert!(
        blockers
            .iter()
            .any(|b| b.contains("cannot read the settings")),
        "{blockers:?}"
    );
}

#[test]
fn things_that_cannot_work_are_blockers() {
    let sb = sandbox();
    let fake = Fake::default();
    let blockers = |from: &Path, to: &Path, opts: &PlanOptions| {
        plan(from, to, opts, &|p| fake.inspect_venv(p))
            .blockers
            .join("\n")
    };
    assert!(blockers(&sb.from.join("nope"), &sb.to, &options().plan).contains("does not exist"));
    assert!(blockers(&sb.from, &sb.from, &options().plan).contains("same directory"));
    assert!(blockers(&sb.from, &sb.from.join("inside"), &options().plan).contains("nested"));

    write(&sb.to.join("something"), "x");
    assert!(blockers(&sb.from, &sb.to, &options().plan).contains("not empty"));

    let mut managed = options().plan;
    managed.package_managed = Some("deb".into());
    let empty = tempfile::tempdir().unwrap();
    assert!(
        blockers(&sb.from, &empty.path().join("new"), &managed).contains("system package manager")
    );
}

#[test]
fn applying_moves_everything_in_order_and_rewires_last() {
    let sb = sandbox();
    let mut fake = Fake::default();
    fake.unreproducible.insert("gpu".into());
    let mut skip = options();
    skip.plan.skip = vec!["3.15.2/envs/gpu".into()];
    let mut log = Vec::new();
    let journal = apply(&sb.from, &sb.to, &skip, &mut fake, false, &mut |l| {
        log.push(l.to_string())
    })
    .unwrap();

    assert_eq!(journal.phase, Phase::Complete);
    assert_eq!(
        fake.calls,
        [
            "install_enchi",
            "install_runtime 3.14.10",
            "carry_packages 3.14.10",
            "install_runtime 3.15.2",
            "carry_packages 3.15.2",
            "rebuild_venv 3.15.2/envs/api",
            "rewire .enchi"
        ]
    );
    // Copied files arrive intact; the old root is untouched (no link was asked for).
    assert_eq!(
        fs::read_to_string(sb.to.join("config.toml")).unwrap(),
        "[install]\narch = \"auto\"\n"
    );
    assert_eq!(
        fs::read_to_string(sb.to.join("cache/packages/Python-3.15.2.tgz")).unwrap(),
        "tarball"
    );
    assert!(sb.to.join("enchi.d/install/hook.sh").is_file());
    assert!(sb.from.join("versions/3.15.2").is_dir());
    // The global version keeps what moved and drops what did not.
    assert_eq!(
        fs::read_to_string(sb.to.join("version")).unwrap(),
        "3.15.2\n3.14.10\n"
    );
    assert!(log.iter().any(|l| l.contains("missing-runtime")), "{log:?}");
    assert!(Journal::load(&sb.to).is_some());
}

#[test]
fn a_failure_stops_before_the_shell_is_touched_and_a_rerun_resumes() {
    let sb = sandbox();
    let mut fake = Fake::default();
    fake.fail_runtimes.insert("3.15.2".into());
    let mut opts = options();
    opts.plan.skip = vec!["3.15.2/envs/gpu".into()];
    let journal = apply(&sb.from, &sb.to, &opts, &mut fake, false, &mut |_| {}).unwrap();

    assert_eq!(journal.phase, Phase::NeedsAttention);
    assert!(
        !fake.calls.iter().any(|c| c.starts_with("rewire")),
        "{:?}",
        fake.calls
    );
    let failures = journal.failures();
    assert!(
        failures
            .iter()
            .any(|(key, state)| key.as_str() == "runtime:3.15.2"
                && state.message.contains("download failed"))
    );
    // The venv that needs the failed runtime failed too, and the other runtime still moved.
    assert!(
        failures
            .iter()
            .any(|(key, _)| key.as_str() == "venv:3.15.2/envs/api")
    );
    assert_eq!(journal.status("runtime:3.14.10"), Status::Done);
    assert!(
        sb.from.join("bin").is_dir(),
        "the old root must be untouched"
    );

    // Fixed; run again. Only what failed runs again.
    let mut fixed = Fake::default();
    let journal = apply(&sb.from, &sb.to, &opts, &mut fixed, false, &mut |_| {}).unwrap();
    assert_eq!(journal.phase, Phase::Complete);
    assert_eq!(
        fixed.calls,
        [
            "install_runtime 3.15.2",
            "carry_packages 3.15.2",
            "rebuild_venv 3.15.2/envs/api",
            "rewire .enchi"
        ]
    );
}

#[cfg(unix)]
#[test]
fn the_compatibility_link_swaps_the_roots_and_rollback_undoes_it() {
    let sb = sandbox();
    let mut fake = Fake::default();
    let mut opts = options();
    opts.plan.compat_link = true;
    opts.plan.skip = vec![];
    // gpu is reproducible here so nothing stays behind.
    let journal = apply(&sb.from, &sb.to, &opts, &mut fake, false, &mut |_| {}).unwrap();

    assert_eq!(journal.phase, Phase::Complete);
    let backup = sb.from.with_file_name(".pyenv.pre-enchi");
    assert!(
        backup.join("versions/3.14.10").is_dir(),
        "the old root is kept"
    );
    assert_eq!(fs::read_link(&sb.from).unwrap(), sb.to);
    assert!(
        sb.from.join("versions/3.14.10").is_dir(),
        "old paths reach the new root"
    );

    // Already finished: a second apply says so instead of redoing anything.
    let again = apply(
        &sb.from,
        &sb.to,
        &opts,
        &mut Fake::default(),
        false,
        &mut |_| {},
    );
    assert!(again.unwrap_err().contains("already finished"));

    let mut undo = Fake::default();
    let rolled = rollback(&sb.from, &sb.to, &mut undo, &mut |_| {}).unwrap();
    assert_eq!(rolled.phase, Phase::RolledBack);
    assert!(
        !fs::symlink_metadata(&sb.from)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(sb.from.join("versions/3.14.10").is_dir());
    assert!(!backup.exists());
    assert_eq!(undo.calls, ["rewire .pyenv"]);
    assert!(
        rollback(&sb.from, &sb.to, &mut undo, &mut |_| {})
            .unwrap_err()
            .contains("already rolled back")
    );
}

#[cfg(unix)]
#[test]
fn cleanup_waits_for_a_finished_migration_and_deletes_only_what_was_replaced() {
    let sb = sandbox();
    let mut fake = Fake::default();
    let mut opts = options();
    opts.plan.compat_link = true;

    // Not finished yet: refused.
    fake.fail_runtimes.insert("3.14.10".into());
    apply(&sb.from, &sb.to, &opts, &mut fake, false, &mut |_| {}).unwrap();
    assert!(
        cleanup(&sb.to, &mut |_| {})
            .unwrap_err()
            .contains("not finished")
    );

    apply(
        &sb.from,
        &sb.to,
        &opts,
        &mut Fake::default(),
        false,
        &mut |_| {},
    )
    .unwrap();
    let backup = sb.from.with_file_name(".pyenv.pre-enchi");
    assert!(backup.is_dir());
    // A project someone keeps inside an environment is not something a rebuild brings back.
    write(&backup.join("venvs/3.15.2/gpu/my-project/main.py"), "work");

    let journal = cleanup(&sb.to, &mut |_| {}).unwrap();
    // 3.15.2 has a classic pyenv-virtualenv environment inside it, which the plan left behind.
    assert!(backup.join("versions/3.15.2/envs/old-env").is_dir());
    for gone in ["versions/3.14.10", "venvs/3.15.2/api", "cache"] {
        assert!(!backup.join(gone).exists(), "{gone}");
    }
    for kept in [
        "notes.txt",
        "pyenv.d/install/hook.sh",
        "config.toml",
        "venvs/3.15.2/gpu/my-project/main.py",
        "venvs/3.15.2/gpu/bin/python",
    ] {
        assert!(backup.join(kept).is_file(), "{kept}");
    }
    assert!(
        journal
            .notes
            .iter()
            .any(|note| note.contains("still holds")),
        "{:?}",
        journal.notes
    );
    assert!(
        sb.to.join("versions/3.14.10").is_dir(),
        "the new root is never touched by cleanup"
    );
}

#[cfg(unix)]
#[test]
fn cleanup_refuses_a_backup_path_the_migration_did_not_make() {
    let sb = sandbox();
    apply(
        &sb.from,
        &sb.to,
        &options(),
        &mut Fake::default(),
        false,
        &mut |_| {},
    )
    .unwrap();
    let elsewhere = sb.from.with_file_name("important");
    write(
        &elsewhere.join("versions/3.14.10/.pyenv-install.json"),
        "{}",
    );
    let mut journal = Journal::load(&sb.to).unwrap();
    journal.phase = Phase::Complete;
    journal.backup = elsewhere.clone();
    journal.save().unwrap();

    assert!(cleanup(&sb.to, &mut |_| {}).is_err());
    assert!(
        elsewhere
            .join("versions/3.14.10/.pyenv-install.json")
            .is_file()
    );
}

#[test]
fn a_rerun_never_deletes_an_environment_the_migration_did_not_start() {
    let sb = sandbox();
    let mut fake = Fake::default();
    fake.fail_runtimes.insert("3.14.10".into());
    apply(&sb.from, &sb.to, &options(), &mut fake, false, &mut |_| {}).unwrap();
    // Meanwhile the person makes the runtime folder and fills it by hand.
    let mine = sb.to.join("versions/3.14.10");
    write(&mine.join("site-packages/mine.py"), "work");

    let journal = apply(
        &sb.from,
        &sb.to,
        &options(),
        &mut Fake::default(),
        false,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(journal.phase, Phase::NeedsAttention);
    assert!(mine.join("site-packages/mine.py").is_file());
}

#[cfg(unix)]
#[test]
fn a_deferred_last_step_leaves_a_note_that_disappears_once_it_is_done() {
    use super::engine::finish_link;
    let sb = sandbox();
    fs::create_dir_all(&sb.to).unwrap();
    let mut journal = Journal::new(&sb.from, &sb.to, true);
    journal.phase = Phase::Rewired;
    let mut messages = Vec::new();

    // The program lives in the old root: wait, and say so (Windows).
    finish_link(&sb.from, &mut journal, true, &mut |m| {
        messages.push(m.to_string())
    })
    .unwrap();
    assert_eq!(journal.phase, Phase::Rewired);
    assert_eq!(journal.notes.len(), 1);
    assert!(journal.notes[0].contains("run `enchi migrate --apply` again"));
    // Asking twice does not pile up notes.
    finish_link(&sb.from, &mut journal, true, &mut |_| {}).unwrap();
    assert_eq!(journal.notes.len(), 1);
    assert!(sb.from.join("versions").is_dir(), "nothing moved yet");

    // Run again from the new root: the step happens and the stale advice goes away.
    finish_link(&sb.from, &mut journal, false, &mut |_| {}).unwrap();
    assert_eq!(journal.phase, Phase::Complete);
    assert!(journal.notes.is_empty(), "{:?}", journal.notes);
    assert!(
        sb.from
            .with_file_name(".pyenv.pre-enchi")
            .join("versions")
            .is_dir()
    );
}

/// The program in the new root, after the one in the old root deferred the last step.
fn deferred_move() -> (Sandbox, crate::context::AppContext, super::Machine) {
    use super::engine::finish_link;
    let sb = sandbox();
    let mut journal = Journal::new(&sb.from, &sb.to, true);
    journal.phase = Phase::Rewired;
    fs::create_dir_all(&sb.to).unwrap();
    finish_link(&sb.from, &mut journal, true, &mut |_| {}).unwrap();
    let ctx = crate::context::AppContext {
        root: sb.to.clone(),
        dir: sb.to.clone(),
        exe_path: sb.to.join("bin").join("enchi"),
        env_version: None,
        env_shell: None,
        path_env: None,
        path_ext: None,
        config: crate::config::AppConfig::default(),
    };
    let machine = super::Machine {
        home: sb.from.parent().map(Path::to_path_buf),
        pyenv_root: None,
    };
    (sb, ctx, machine)
}

#[test]
fn a_deferred_move_is_finished_from_the_new_root_and_not_imported() {
    use super::{MigrateOptions, Source, engine, source_on};
    let (sb, ctx, machine) = deferred_move();
    for from in [None, Some(sb.from.clone())] {
        let options = MigrateOptions {
            from,
            ..MigrateOptions::default()
        };
        let Ok(Source::Finish(mut journal)) = source_on(&ctx, &options, &machine) else {
            panic!("the unfinished move was not picked up");
        };
        if options.from.is_some() {
            let from = journal.from.clone();
            engine::finish_link(&from, &mut journal, false, &mut |_| {}).unwrap();
        }
    }
    assert!(
        engine::is_link(&sb.from),
        "the old path links to the new root"
    );
    assert!(
        sb.from
            .with_file_name(".pyenv.pre-enchi")
            .join("versions")
            .is_dir()
    );
    assert_eq!(Journal::load(&sb.to).unwrap().phase, Phase::Complete);
    assert!(!matches!(
        source_on(&ctx, &MigrateOptions::default(), &machine),
        Ok(Source::Finish(_))
    ));
}

#[test]
fn only_the_last_step_of_a_move_is_picked_up_from_the_new_root() {
    use super::{MigrateOptions, Source, source_on};
    let (sb, ctx, machine) = deferred_move();
    for phase in [Phase::Running, Phase::Complete, Phase::RolledBack] {
        let mut journal = Journal::load(&sb.to).unwrap();
        journal.phase = phase;
        journal.save().unwrap();
        assert!(!matches!(
            source_on(&ctx, &MigrateOptions::default(), &machine),
            Ok(Source::Finish(_))
        ));
    }
}

#[test]
fn rolling_back_a_deferred_move_drops_the_advice_to_finish_it() {
    let (sb, _ctx, _machine) = deferred_move();
    let rolled = rollback(&sb.from, &sb.to, &mut Fake::default(), &mut |_| {}).unwrap();
    assert_eq!(rolled.phase, Phase::RolledBack);
    assert!(rolled.notes.is_empty(), "{:?}", rolled.notes);
    assert!(sb.from.join("versions").is_dir());
}

#[test]
fn rollback_without_a_record_says_so() {
    let sb = sandbox();
    let error = rollback(&sb.from, &sb.to, &mut Fake::default(), &mut |_| {}).unwrap_err();
    assert!(error.contains("no migration record"), "{error}");
}

#[test]
fn sizes_read_like_people_say_them() {
    assert_eq!(human_bytes(512), "512 B");
    assert_eq!(human_bytes(1536), "1.5 KB");
    assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0 GB");
}

#[test]
fn another_pyenv_is_imported_without_being_changed_and_a_rerun_does_nothing_more() {
    let home = tempfile::tempdir().unwrap();
    let from = home.path().join(".pyenv");
    let to = home.path().join(".enchi");
    write(&from.join("libexec").join("pyenv"), "script");
    write(
        &from.join("version"),
        "3.14.10\nminiconda3-latest\nsystem\n",
    );
    for runtime in ["3.14.10", "miniconda3-latest"] {
        write(
            &from
                .join("versions")
                .join(runtime)
                .join("bin")
                .join("python"),
            "",
        );
    }
    let env = from
        .join("versions")
        .join("3.14.10")
        .join("envs")
        .join("api");
    write(&env.join("pyvenv.cfg"), "home = /x");
    write(&env.join("bin").join("python"), "");
    fs::create_dir_all(&to).unwrap();

    let found = crate::pyenv::inspect(&from).expect("a pyenv to import");
    let mut fake = Fake::default();
    let migration = plan_import(&found, &to, &[], &fake);
    assert_eq!(migration.kind, MigrationKind::Import);
    assert_eq!(find(&migration, "3.14.10").action, Action::Reinstall);
    assert_eq!(find(&migration, "miniconda3-latest").action, Action::Leave);
    assert_eq!(find(&migration, "3.14.10/envs/api").action, Action::Rebuild);

    let journal = apply_import(&found, &to, &[], &mut fake, &mut |_| {}).unwrap();
    assert_eq!(journal.phase, Phase::Complete);
    assert_eq!(
        fake.calls,
        [
            "install_runtime 3.14.10",
            "carry_packages 3.14.10",
            "rebuild_venv 3.14.10/envs/api",
            "rehash",
        ]
    );
    assert_eq!(
        fs::read_to_string(to.join("version")).unwrap(),
        "3.14.10\nsystem\n"
    );
    assert!(env.join("pyvenv.cfg").is_file(), "the source is only read");
    assert_eq!(
        fs::read_to_string(from.join("version")).unwrap(),
        "3.14.10\nminiconda3-latest\nsystem\n"
    );

    let mut again = Fake::default();
    apply_import(&found, &to, &[], &mut again, &mut |_| {}).unwrap();
    assert_eq!(again.calls, ["rehash"]);

    let done = super::render_plan(&plan_import(&found, &to, &[], &again), false);
    assert_eq!(
        done.stdout.last().map(String::as_str),
        Some("Nothing to import. pyenv and its folder are only read.")
    );
}

#[cfg(unix)]
#[test]
fn cleanup_keeps_a_runtime_whose_packages_were_not_copied() {
    let sb = sandbox();
    let mut fake = Fake::default();
    fake.fail_carry.insert("3.14.10".into());
    let mut opts = options();
    opts.plan.compat_link = true;
    let journal = apply(&sb.from, &sb.to, &opts, &mut fake, false, &mut |_| {}).unwrap();
    assert!(
        journal
            .notes
            .iter()
            .any(|note| note.contains("3.14.10") && note.contains("not copied")),
        "{:?}",
        journal.notes
    );

    cleanup(&sb.to, &mut |_| {}).unwrap();
    let backup = sb.from.with_file_name(".pyenv.pre-enchi");
    assert!(backup.join("versions/3.14.10").is_dir());
    assert!(
        !backup.join("cache").exists(),
        "what was replaced still goes"
    );
    // What is left is no longer a whole install to go back to.
    assert!(
        rollback(&sb.from, &sb.to, &mut Fake::default(), &mut |_| {})
            .unwrap_err()
            .contains("cannot be restored")
    );
}
