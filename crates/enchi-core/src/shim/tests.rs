// ./crates/enchi-core/src/shim/tests.rs
//! Regression coverage for shim generation, locking, PATH shaping, and exec overrides.

#[cfg(test)]
mod cases {
    use std::env;
    use std::ffi::OsString;
    use std::fs;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use crate::config::AppConfig;
    use crate::context::AppContext;

    use super::super::exec::cmd_exec;
    use super::super::paths::adjusted_path;
    use super::super::rehash::{cmd_rehash, rehash_shims};
    use super::super::render::make_executable;
    use super::super::types::{LEGACY_SHIM_LOCK_FILE, SHIM_MANIFEST_FILE};

    fn test_path_ext() -> Option<OsString> {
        if cfg!(windows) {
            Some(OsString::from(".exe;.cmd;.bat"))
        } else {
            None
        }
    }

    fn executable_name(name: &str) -> String {
        if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        }
    }

    fn test_context() -> (TempDir, AppContext) {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join(".pyenv");
        let dir = temp.path().join("work");
        let exe_path = temp.path().join("enchi.exe");
        fs::create_dir_all(root.join("versions")).expect("versions");
        fs::create_dir_all(&dir).expect("work");
        fs::write(&exe_path, "shim source").expect("exe");

        let ctx = AppContext {
            root,
            dir,
            exe_path,
            env_version: None,
            env_shell: None,
            path_env: None,
            path_ext: test_path_ext(),
            config: AppConfig::default(),
        };

        (temp, ctx)
    }

    #[test]
    fn rehash_from_gui_context_uses_cli_launcher_for_shims() {
        let (_temp, mut ctx) = test_context();
        let bin_dir = ctx.root.join("bin");
        fs::create_dir_all(&bin_dir).expect("bin dir");
        let cli_path = bin_dir.join(if cfg!(windows) { "enchi.exe" } else { "enchi" });
        let gui_path = bin_dir.join(if cfg!(windows) {
            "enchi-gui.exe"
        } else {
            "enchi-gui"
        });
        fs::write(&cli_path, "cli launcher").expect("cli");
        fs::write(&gui_path, "gui launcher").expect("gui");
        ctx.exe_path = gui_path;

        let version_dir = ctx.versions_dir().join("3.14.0");
        if cfg!(windows) {
            fs::create_dir_all(&version_dir).expect("version");
            fs::write(version_dir.join("python.exe"), "").expect("python");
        } else {
            fs::create_dir_all(version_dir.join("bin")).expect("bin");
            seed_executable(&version_dir.join("bin").join("python"));
        }

        rehash_shims(&ctx).expect("rehash");

        if cfg!(windows) {
            let shim_path = ctx.shims_dir().join("python.exe");
            assert!(shim_path.is_file());
            assert_eq!(
                fs::read(&shim_path).expect("shim bytes"),
                fs::read(&cli_path).expect("cli bytes")
            );
        } else {
            let shim_path = ctx.shims_dir().join("python");
            let contents = fs::read_to_string(&shim_path).expect("shim script");
            assert!(contents.contains(&cli_path.display().to_string()));
            assert!(!contents.contains("enchi-gui"));
        }
    }

    #[test]
    fn rehash_generates_cmd_shims_and_manifest() {
        let (_temp, ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.12.6");
        if cfg!(windows) {
            fs::create_dir_all(version_dir.join("Scripts")).expect("scripts");
            fs::write(version_dir.join("python.exe"), "").expect("python");
            fs::write(version_dir.join("Scripts").join("pip.cmd"), "").expect("pip");
        } else {
            fs::create_dir_all(version_dir.join("bin")).expect("bin");
            seed_executable(&version_dir.join("bin").join("python"));
            seed_executable(&version_dir.join("bin").join("pip"));
        }

        let count = rehash_shims(&ctx).expect("rehash").total;
        if cfg!(windows) {
            assert_eq!(count, 4);
            assert!(ctx.shims_dir().join("python.exe").is_file());
            assert!(ctx.shims_dir().join("python3.exe").is_file());
            assert!(ctx.shims_dir().join("python.cmd").is_file());
            assert!(ctx.shims_dir().join("python.bat").is_file());
            assert!(ctx.shims_dir().join("pip.cmd").is_file());
        } else {
            assert_eq!(count, 4);
            assert!(ctx.shims_dir().join("python").is_file());
            assert!(ctx.shims_dir().join("python3").is_file());
            assert!(ctx.shims_dir().join("pip").is_file());
            assert!(ctx.shims_dir().join("pip3").is_file());
        }
        let manifest = ctx.shims_dir().join(".enchi-shims.json");
        assert!(manifest.is_file());

        // An update finds the same commands under the manifest's previous name.
        let previous = ctx.shims_dir().join(".pyenv-shims.json");
        fs::rename(&manifest, &previous).expect("previous manifest");
        let report = cmd_rehash(&ctx);
        assert_eq!(report.exit_code, 0);
        assert!(manifest.is_file());
        assert!(!previous.exists());
    }

    #[test]
    fn rehash_generates_python3_shim_when_only_python_binary_exists() {
        let (_temp, ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.14.0");
        if cfg!(windows) {
            fs::create_dir_all(&version_dir).expect("version");
            fs::write(version_dir.join("python.exe"), "").expect("python");
        } else {
            fs::create_dir_all(version_dir.join("bin")).expect("bin");
            seed_executable(&version_dir.join("bin").join("python"));
        }

        rehash_shims(&ctx).expect("rehash");

        let python3_shim = if cfg!(windows) {
            ctx.shims_dir().join("python3.exe")
        } else {
            ctx.shims_dir().join("python3")
        };
        assert!(python3_shim.is_file());
    }

    #[test]
    #[cfg(unix)]
    fn exec_resolves_python3_to_python_in_managed_version() {
        let (_temp, ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.14.0");
        let python_path = version_dir.join("bin").join("python");
        fs::create_dir_all(version_dir.join("bin")).expect("bin");
        fs::write(&python_path, "#!/usr/bin/env sh\nexit 0\n").expect("python");
        make_executable(&python_path).expect("python executable");
        fs::write(ctx.root.join("version"), "3.14.0").expect("global version");
        rehash_shims(&ctx).expect("rehash");

        let report = cmd_exec(&ctx, "python3", &[]);
        assert_eq!(report.exit_code, 0, "{:?}", report.stderr);
    }

    #[test]
    fn rehash_removes_stale_shims() {
        let (_temp, ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.12.6");
        if cfg!(windows) {
            fs::create_dir_all(&version_dir).expect("version");
            fs::write(version_dir.join("python.exe"), "").expect("python");
        } else {
            fs::create_dir_all(version_dir.join("bin")).expect("version");
            seed_executable(&version_dir.join("bin").join("python"));
        }

        rehash_shims(&ctx).expect("rehash");
        assert!(ctx.shims_dir().join(executable_name("python")).is_file());
        if cfg!(windows) {
            assert!(ctx.shims_dir().join("python.cmd").is_file());
        }

        fs::remove_dir_all(&version_dir).expect("remove version");
        rehash_shims(&ctx).expect("rehash");
        assert!(!ctx.shims_dir().join(executable_name("python")).exists());
        if cfg!(windows) {
            assert!(!ctx.shims_dir().join("python.cmd").exists());
        }
    }

    /// Releases up to 0.10.0 gave the files of a source build's working folders shims.
    #[test]
    fn rehash_removes_shims_left_by_install_staging_folders() {
        let (_temp, ctx) = test_context();
        seed_command(&ctx, "3.14.0", "python");
        seed_command(&ctx, "old-build", "configure");
        seed_command(&ctx, "old-build", "_bootstrap_python");
        rehash_shims(&ctx).expect("rehash");
        let junk = ["configure", "_bootstrap_python"]
            .map(|name| ctx.shims_dir().join(executable_name(name)));
        assert!(junk.iter().all(|shim| shim.is_file()));

        // The same files, now in a folder an interrupted build left behind.
        fs::rename(
            ctx.versions_dir().join("old-build"),
            ctx.versions_dir().join(".building-source-3.14.0-1-2"),
        )
        .expect("staging folder");
        let summary = rehash_shims(&ctx).expect("rehash");

        assert_eq!(summary.removed, ["_bootstrap_python", "configure"]);
        assert!(junk.iter().all(|shim| !shim.exists()));
        assert!(ctx.shims_dir().join(executable_name("python")).is_file());
    }

    #[test]
    fn rehash_hooks_can_register_additional_commands() {
        let (_temp, ctx) = test_context();
        let hook_dir = ctx.root.join("enchi.d").join("rehash");
        fs::create_dir_all(&hook_dir).expect("hook dir");
        if cfg!(windows) {
            fs::write(hook_dir.join("register.cmd"), "@echo extra-tool").expect("hook");
        } else {
            fs::write(
                hook_dir.join("register.sh"),
                "#!/usr/bin/env sh\necho extra-tool\n",
            )
            .expect("hook");
        }

        rehash_shims(&ctx).expect("rehash");
        if cfg!(windows) {
            assert!(ctx.shims_dir().join("extra-tool.exe").is_file());
            assert!(ctx.shims_dir().join("extra-tool.cmd").is_file());
            assert!(ctx.shims_dir().join("extra-tool.bat").is_file());
            assert!(ctx.shims_dir().join("extra-tool.ps1").is_file());
        } else {
            assert!(ctx.shims_dir().join("extra-tool").is_file());
        }
    }

    #[test]
    fn exec_hooks_can_override_target_and_set_environment() {
        let (_temp, mut ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.12.6");
        let hook_dir = ctx.root.join("enchi.d").join("exec");
        let target_path = if cfg!(windows) {
            ctx.root.join("override.cmd")
        } else {
            ctx.root.join("override.sh")
        };
        let output_path = ctx.root.join("exec-output.txt");
        fs::create_dir_all(&version_dir).expect("version");
        fs::create_dir_all(&hook_dir).expect("hook dir");
        if cfg!(windows) {
            fs::write(version_dir.join("python.cmd"), "@echo base").expect("python");
            fs::write(
                &target_path,
                format!("@echo %DEMO_ENV%>{}", output_path.display()),
            )
            .expect("override");
            fs::write(
                hook_dir.join("redirect.cmd"),
                format!(
                    "@echo ENV:DEMO_ENV=from-hook\r\n@echo ENCHI_COMMAND_PATH={}",
                    target_path.display()
                ),
            )
            .expect("hook");
        } else {
            fs::write(version_dir.join("python"), "#!/usr/bin/env sh\nexit 0\n").expect("python");
            fs::write(
                &target_path,
                format!(
                    "#!/usr/bin/env sh\nprintf '%s' \"$DEMO_ENV\" > '{}'\n",
                    output_path.display()
                ),
            )
            .expect("override");
            make_executable(&target_path).expect("target executable");
            fs::write(
                hook_dir.join("redirect.sh"),
                format!(
                    "#!/usr/bin/env sh\necho ENV:DEMO_ENV=from-hook\necho ENCHI_COMMAND_PATH={}\n",
                    target_path.display()
                ),
            )
            .expect("hook");
        }
        ctx.env_version = Some("3.12.6".to_string());

        let report = cmd_exec(&ctx, "python", &[]);
        assert_eq!(report.exit_code, 0);
        assert_eq!(
            fs::read_to_string(output_path).expect("output").trim(),
            "from-hook"
        );
    }

    fn seed_executable(path: &std::path::Path) {
        fs::write(path, "").expect("command");
        make_executable(path).expect("executable");
    }

    fn seed_command(ctx: &AppContext, version: &str, name: &str) -> PathBuf {
        let path = if cfg!(windows) {
            ctx.versions_dir().join(version).join(format!("{name}.exe"))
        } else {
            ctx.versions_dir().join(version).join("bin").join(name)
        };
        fs::create_dir_all(path.parent().unwrap()).expect("bin");
        seed_executable(&path);
        path
    }

    #[test]
    fn terminals_that_open_together_all_refresh_without_an_error() {
        let (_temp, ctx) = test_context();
        for name in ["python", "pip", "black", "ruff", "pytest"] {
            seed_command(&ctx, "3.14.0", name);
        }
        std::thread::scope(|scope| {
            let runs: Vec<_> = (0..12)
                .map(|_| scope.spawn(|| rehash_shims(&ctx)))
                .collect();
            for run in runs {
                assert_eq!(run.join().unwrap().expect("rehash").total, 7);
            }
        });
        let leftovers = fs::read_dir(ctx.shims_dir())
            .unwrap()
            .flatten()
            .filter(|entry| super::super::paths::is_leftover(&entry.path()))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn a_lock_left_by_an_older_version_does_not_matter() {
        let (_temp, ctx) = test_context();
        seed_command(&ctx, "3.12.6", "python");
        fs::create_dir_all(ctx.shims_dir()).expect("shims dir");
        let legacy = ctx.shims_dir().join(LEGACY_SHIM_LOCK_FILE);
        fs::write(&legacy, format!("pid={}\n", std::process::id())).expect("lock");

        assert_eq!(rehash_shims(&ctx).expect("rehash").total, 2);
        assert!(!legacy.exists());
    }

    #[test]
    fn a_refresh_says_what_changed_and_leaves_right_shims_alone() {
        let (_temp, ctx) = test_context();
        seed_command(&ctx, "3.14.0", "python");
        let black = seed_command(&ctx, "3.14.0", "black");
        assert_eq!(
            rehash_shims(&ctx).unwrap().describe(),
            "Shims refreshed: added black, python, python3 (3 commands)."
        );

        let shim = ctx.shims_dir().join(executable_name("python"));
        let written = fs::metadata(&shim).unwrap().modified().unwrap();
        assert_eq!(
            cmd_rehash(&ctx).stdout,
            ["Shims are up to date (3 commands)."]
        );
        assert_eq!(fs::metadata(&shim).unwrap().modified().unwrap(), written);

        fs::remove_file(black).unwrap();
        assert_eq!(
            rehash_shims(&ctx).unwrap().describe(),
            "Shims refreshed: removed black (2 commands)."
        );
    }

    #[test]
    fn shims_missing_from_the_manifest_are_still_cleaned_up() {
        let (_temp, ctx) = test_context();
        seed_command(&ctx, "3.14.0", "python");
        let gone = seed_command(&ctx, "3.14.0", "gone");
        rehash_shims(&ctx).unwrap();
        fs::remove_file(gone).unwrap();
        fs::remove_file(ctx.shims_dir().join(SHIM_MANIFEST_FILE)).unwrap();
        let theirs = ctx.shims_dir().join("my-own-script");
        fs::write(&theirs, "#!/bin/sh\necho mine\n").unwrap();

        assert_eq!(rehash_shims(&ctx).unwrap().removed, ["gone"]);
        assert!(theirs.exists());
    }

    #[test]
    fn activation_scripts_and_dotfiles_get_no_shim() {
        let (_temp, ctx) = test_context();
        for name in ["python", "activate", "Activate", "deactivate", ".gitignore"] {
            seed_command(&ctx, "3.14.0", name);
        }
        rehash_shims(&ctx).unwrap();
        for name in ["activate", "Activate", "deactivate", ".gitignore"] {
            assert!(
                !ctx.shims_dir().join(executable_name(name)).exists(),
                "{name}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_program_added_by_pip_gets_its_shim_right_away() {
        let (_temp, ctx) = test_context();
        let pip = seed_command(&ctx, "3.14.0", "pip");
        fs::write(
            &pip,
            "#!/bin/sh\nprintf '#!/bin/sh\\n' > \"$(dirname \"$0\")/black\"\nchmod +x \"$(dirname \"$0\")/black\"\n",
        )
        .unwrap();
        fs::write(ctx.root.join("version"), "3.14.0").unwrap();

        let report = cmd_exec(&ctx, "pip", &["install".into(), "black".into()]);
        assert_eq!(report.exit_code, 0, "{:?}", report.stderr);
        assert!(ctx.shims_dir().join("black").is_file());
    }

    /// `enchi migrate` leaves the old root as a link, and its shims may still be on PATH.
    #[test]
    #[cfg(unix)]
    fn system_never_means_enchis_own_shims_by_another_path() {
        let (temp, mut ctx) = test_context();
        seed_command(&ctx, "3.14.0", "python");
        rehash_shims(&ctx).unwrap();
        let alias = temp.path().join("old-root");
        std::os::unix::fs::symlink(&ctx.root, &alias).unwrap();
        let other = temp.path().join("other-root").join("shims");
        fs::create_dir_all(&other).unwrap();
        fs::copy(ctx.shims_dir().join("python"), other.join("python")).unwrap();
        fs::write(ctx.root.join("version"), "system").unwrap();

        let shims = [alias.join("shims"), other];
        ctx.path_env = Some(std::env::join_paths(&shims).unwrap());
        assert_eq!(cmd_exec(&ctx, "python", &[]).exit_code, 127);

        let system = temp.path().join("usr-bin");
        fs::create_dir_all(&system).unwrap();
        let python = system.join("python");
        fs::write(&python, "#!/bin/sh\nexit 7\n").unwrap();
        make_executable(&python).unwrap();
        ctx.path_env = Some(std::env::join_paths(shims.iter().chain([&system])).unwrap());
        assert_eq!(cmd_exec(&ctx, "python", &[]).exit_code, 7);
    }

    #[test]
    fn a_missing_version_names_the_command_that_installs_it() {
        let (_temp, ctx) = test_context();
        seed_command(&ctx, "3.13.1", "python");
        seed_command(&ctx, "3.14.0", "python");
        fs::write(ctx.root.join("version"), "3.12.1").unwrap();
        let text = cmd_exec(&ctx, "python", &[]).stderr.join("\n");
        assert!(text.contains("enchi install 3.12.1"), "{text}");
        assert!(text.contains("enchi use 3.14.0"), "{text}");
    }

    #[test]
    fn adjusted_path_deduplicates_prefix_and_existing_entries() {
        let (_temp, mut ctx) = test_context();
        let first = ctx.root.join("versions").join("3.12.6").join("Scripts");
        let first = if cfg!(windows) {
            first
        } else {
            ctx.root.join("versions").join("3.12.6").join("bin")
        };
        let second = if cfg!(windows) {
            PathBuf::from("C:\\Windows\\System32")
        } else {
            PathBuf::from("/usr/bin")
        };
        ctx.path_env = Some(
            env::join_paths([
                first.clone(),
                ctx.shims_dir(),
                second.clone(),
                first.clone(),
            ])
            .expect("path env"),
        );

        let joined = adjusted_path(&ctx, &[first.clone(), second.clone(), first.clone()])
            .expect("adjusted path");
        let entries = env::split_paths(&joined).collect::<Vec<_>>();
        assert_eq!(entries, vec![first, second]);
    }
}
