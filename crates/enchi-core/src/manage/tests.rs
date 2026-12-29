// ./crates/enchi-core/src/manage/tests.rs
//! Regression tests for installed-version listing, prefix resolution, and uninstall behavior.

#[cfg(test)]
mod cases {
    use std::env;
    use std::ffi::OsString;
    use std::fs;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use crate::config::AppConfig;
    use crate::context::AppContext;

    use super::super::commands::{cmd_prefix, cmd_uninstall, cmd_uninstall_with, cmd_versions};
    use super::super::types::VersionsCommandOptions;

    fn test_path_ext() -> Option<OsString> {
        if cfg!(windows) {
            Some(OsString::from(".exe;.cmd;.bat"))
        } else {
            None
        }
    }

    fn command_file(name: &str) -> String {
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
        let system_bin = temp.path().join("system");
        fs::create_dir_all(root.join("versions")).expect("versions");
        fs::create_dir_all(&dir).expect("dir");
        fs::create_dir_all(&system_bin).expect("system");

        let ctx = AppContext {
            root,
            dir,
            exe_path: PathBuf::from("pyenv"),
            env_version: None,
            env_shell: None,
            path_env: Some(env::join_paths([system_bin.clone()]).expect("path env")),
            path_ext: test_path_ext(),
            config: AppConfig::default(),
        };

        (temp, ctx)
    }

    #[test]
    fn prefix_resolves_selected_version_directory() {
        let (_temp, mut ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.12.6");
        fs::create_dir_all(&version_dir).expect("version");
        ctx.env_version = Some("3.12".to_string());

        let report = cmd_prefix(&ctx, &[]);
        assert_eq!(report.exit_code, 0);
        assert_eq!(report.stdout, vec![version_dir.display().to_string()]);
    }

    #[test]
    fn versions_marks_current_and_lists_envs() {
        let (_temp, mut ctx) = test_context();
        fs::write(
            PathBuf::from(ctx.path_env.clone().expect("path env")).join(command_file("python")),
            "",
        )
        .expect("system python");
        fs::create_dir_all(ctx.versions_dir().join("3.12.6")).expect("version");
        fs::create_dir_all(ctx.root.join("venvs").join("3.12.6").join("demo")).expect("env");
        fs::create_dir_all(ctx.versions_dir().join("3.13.2")).expect("version");
        ctx.env_version = Some("3.12.6".to_string());

        let report = cmd_versions(&ctx, &VersionsCommandOptions::default());
        assert_eq!(report.exit_code, 0);
        assert_eq!(report.stdout[0], "  system");
        assert!(
            report
                .stdout
                .iter()
                .any(|line| line.starts_with("* 3.12.6 "))
        );
        assert!(
            report
                .stdout
                .iter()
                .any(|line| line.trim() == "3.12.6/envs/demo")
        );
    }

    #[test]
    fn versions_leaves_out_install_staging_folders() {
        let (_temp, ctx) = test_context();
        for name in [
            "3.14.1",
            ".building-source-3.14.1-1-2",
            ".building-work-3.14.1-1-2",
            ".installing-3.13.2-1-2",
        ] {
            fs::create_dir_all(ctx.versions_dir().join(name)).expect("version");
        }

        let options = VersionsCommandOptions {
            bare: true,
            ..VersionsCommandOptions::default()
        };
        let report = cmd_versions(&ctx, &options);
        assert_eq!(report.exit_code, 0);
        assert_eq!(report.stdout, vec!["3.14.1".to_string()]);
    }

    #[test]
    fn versions_executables_are_deduplicated() {
        let (_temp, ctx) = test_context();
        if cfg!(windows) {
            fs::create_dir_all(ctx.versions_dir().join("3.12.6").join("Scripts")).expect("scripts");
            fs::create_dir_all(ctx.versions_dir().join("3.13.2").join("Scripts")).expect("scripts");
            fs::write(ctx.versions_dir().join("3.12.6").join("python.exe"), "").expect("python");
            fs::write(
                ctx.versions_dir()
                    .join("3.12.6")
                    .join("Scripts")
                    .join("pip.cmd"),
                "",
            )
            .expect("pip");
            fs::write(ctx.versions_dir().join("3.13.2").join("python.exe"), "").expect("python");
        } else {
            fs::create_dir_all(ctx.versions_dir().join("3.12.6").join("bin")).expect("bin");
            fs::create_dir_all(ctx.versions_dir().join("3.13.2").join("bin")).expect("bin");
            fs::write(
                ctx.versions_dir().join("3.12.6").join("bin").join("python"),
                "",
            )
            .expect("python");
            fs::write(
                ctx.versions_dir().join("3.12.6").join("bin").join("pip"),
                "",
            )
            .expect("pip");
            fs::write(
                ctx.versions_dir().join("3.13.2").join("bin").join("python"),
                "",
            )
            .expect("python");
            for (version, name) in [
                ("3.12.6", "python"),
                ("3.12.6", "pip"),
                ("3.13.2", "python"),
            ] {
                mark_executable(&ctx.versions_dir().join(version).join("bin").join(name));
            }
        }

        let report = cmd_versions(
            &ctx,
            &VersionsCommandOptions {
                executables: true,
                ..VersionsCommandOptions::default()
            },
        );

        assert_eq!(report.exit_code, 0);
        assert_eq!(report.stdout, vec!["pip".to_string(), "python".to_string()]);
    }

    fn mark_executable(path: &std::path::Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        #[cfg(not(unix))]
        let _ = path;
    }

    #[cfg(unix)]
    #[test]
    fn files_that_are_not_executable_never_become_shims() {
        let (_temp, ctx) = test_context();
        let bin = ctx.versions_dir().join("3.12.6").join("bin");
        fs::create_dir_all(&bin).expect("bin");
        for name in ["python", "activate", "Activate.ps1", ".gitignore"] {
            fs::write(bin.join(name), "").expect("file");
        }
        mark_executable(&bin.join("python"));

        let report = cmd_versions(
            &ctx,
            &VersionsCommandOptions {
                executables: true,
                ..VersionsCommandOptions::default()
            },
        );
        assert_eq!(report.stdout, vec!["python".to_string()]);
    }

    #[test]
    fn uninstall_force_removes_version_directory() {
        let (_temp, ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.12.6");
        if cfg!(windows) {
            fs::create_dir_all(version_dir.join("Scripts")).expect("version");
            fs::write(version_dir.join("python.exe"), "").expect("python");
        } else {
            fs::create_dir_all(version_dir.join("bin")).expect("version");
            fs::write(version_dir.join("bin").join("python"), "").expect("python");
        }

        let report = cmd_uninstall(&ctx, &[String::from("3.12.6")], true);
        assert_eq!(report.exit_code, 0);
        assert!(
            report
                .stdout
                .iter()
                .any(|line| line.contains("3.12.6 uninstalled"))
        );
        assert!(!version_dir.exists());
    }

    #[test]
    fn uninstall_blocks_runtime_when_managed_venvs_depend_on_it() {
        let (_temp, ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.12.6");
        fs::create_dir_all(&version_dir).expect("version");
        let managed_env = ctx.root.join("venvs").join("3.12.6").join("demo");
        fs::create_dir_all(&managed_env).expect("managed env");
        fs::write(managed_env.join("pyvenv.cfg"), "").expect("pyvenv.cfg");
        fs::write(version_dir.join(".enchi-install.json"), "{}").expect("receipt");

        let report = cmd_uninstall(&ctx, &[String::from("3.12.6")], false);
        assert_eq!(report.exit_code, 1);
        assert!(
            report
                .stderr
                .iter()
                .any(|line| line.contains("has managed venvs that depend on it"))
        );
        assert!(version_dir.exists());
        assert!(managed_env.exists());
    }

    #[test]
    fn uninstall_removes_dependent_venvs_only_when_asked_to() {
        let (_temp, ctx) = test_context();
        let version_dir = ctx.versions_dir().join("3.12.6");
        fs::create_dir_all(&version_dir).expect("version");
        let managed_env = ctx.root.join("venvs").join("3.12.6").join("demo");
        fs::create_dir_all(&managed_env).expect("managed env");
        fs::write(managed_env.join("pyvenv.cfg"), "").expect("pyvenv.cfg");
        fs::write(version_dir.join(".enchi-install.json"), "{}").expect("receipt");

        // Skipping the prompt is not permission to delete environments.
        let refused = cmd_uninstall(&ctx, &[String::from("3.12.6")], true);
        assert_ne!(refused.exit_code, 0);
        assert!(version_dir.exists() && managed_env.exists());

        let report = cmd_uninstall_with(&ctx, &[String::from("3.12.6")], true, true);
        assert_eq!(report.exit_code, 0);
        assert!(
            report
                .stdout
                .iter()
                .any(|line| line.contains("removed dependent managed venv 3.12.6/envs/demo"))
        );
        assert!(!version_dir.exists());
        assert!(!managed_env.exists());
    }

    #[test]
    fn uninstall_rejects_parent_directory_escape() {
        let (_temp, ctx) = test_context();
        let marker = ctx.root.join("keep-me");
        fs::write(&marker, "ok").expect("marker");
        fs::create_dir_all(ctx.versions_dir().join("3.12.6")).expect("version");

        let report = cmd_uninstall(&ctx, &[String::from("..")], true);
        assert_ne!(report.exit_code, 0);
        assert!(
            report
                .stderr
                .iter()
                .any(|line| line.contains("not a safe version path"))
        );
        assert!(marker.exists(), "uninstall .. must not delete PYENV_ROOT");
        assert!(ctx.versions_dir().join("3.12.6").is_dir());
    }

    #[test]
    fn uninstall_leaves_folders_that_are_not_python_runtimes() {
        let (_temp, mut ctx) = test_context();
        // A versions folder pointed at a place that holds other things.
        let projects = ctx.root.join("projects");
        fs::create_dir_all(projects.join("thesis/chapters")).expect("project");
        ctx.config.storage.versions_dir = Some(projects.clone());
        for name in ["thesis", "thesis/chapters"] {
            let report = cmd_uninstall(&ctx, &[name.to_string()], true);
            assert_ne!(report.exit_code, 0, "{name}");
        }
        assert!(projects.join("thesis/chapters").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn uninstall_unlinks_a_linked_runtime_and_never_follows_it() {
        let (temp, ctx) = test_context();
        let outside = temp.path().join("outside-python");
        fs::create_dir_all(outside.join("bin")).expect("outside");
        fs::write(outside.join("bin/python"), "").expect("python");
        fs::create_dir_all(ctx.versions_dir()).expect("versions");
        std::os::unix::fs::symlink(&outside, ctx.versions_dir().join("linked")).expect("link");

        let through = cmd_uninstall(&ctx, &[String::from("linked/bin")], true);
        assert_ne!(through.exit_code, 0);
        let report = cmd_uninstall(&ctx, &[String::from("linked")], true);
        assert_eq!(report.exit_code, 0, "{:?}", report.stderr);
        assert!(!ctx.versions_dir().join("linked").exists());
        assert!(outside.join("bin/python").is_file());
    }
}
