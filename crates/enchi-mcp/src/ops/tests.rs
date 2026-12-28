// ./crates/enchi-mcp/src/ops/tests.rs
//! Regression tests for MCP client-config generation, install docs, and venv-path helpers.

#[cfg(test)]
mod cases {
    use std::path::Path;

    use tempfile::TempDir;

    use super::super::context::build_client_config;
    use super::super::docs::build_install_instructions;
    use super::super::project::venv_python_path;

    #[test]
    fn client_config_contains_enchi_root() {
        let config = build_client_config(
            Path::new("/tmp/enchi-mcp"),
            Path::new("/tmp/.pyenv"),
            "enchi",
        );
        let server = config.mcp_servers.get("enchi").expect("server entry");
        assert_eq!(server.command, "/tmp/enchi-mcp");
        assert_eq!(
            server.env.get("ENCHI_ROOT").expect("ENCHI_ROOT"),
            "/tmp/.pyenv"
        );
        assert!(!server.env.contains_key("PYENV_ROOT"));
    }

    #[test]
    fn install_instructions_reference_repo() {
        let instructions = build_install_instructions(
            "imyourboyroy/enchi",
            Some(Path::new("/tmp/.pyenv")),
            "enchi",
            Path::new("/tmp/enchi-mcp"),
            Path::new("/tmp/.pyenv"),
        );
        assert!(
            instructions
                .latest_release
                .linux_or_macos
                .contains("raw.githubusercontent.com/imyourboyroy/enchi")
        );
        assert!(
            instructions
                .pip_bootstrap
                .pipx
                .contains("pipx install enchi")
        );
    }

    #[test]
    fn toolkit_guide_includes_lifecycle_tools() {
        let guide = super::super::docs::build_toolkit_guide(
            "imyourboyroy/enchi",
            Some(Path::new("/tmp/.pyenv")),
            "enchi",
            Path::new("/tmp/enchi-mcp"),
            Path::new("/tmp/.pyenv"),
        );
        let names: Vec<&str> = guide
            .tool_summaries
            .iter()
            .map(|summary| summary.tool_name.as_str())
            .collect();
        for expected in [
            "get_config",
            "set_config",
            "self_update",
            "venv_upgrade",
            "doctor_fix",
            "migrate_plan",
            "list_venvs",
            "which",
            "uninstall_runtime",
            "venv_delete",
            "venv_rename",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
    }

    #[test]
    fn toolkit_guide_documents_every_registered_tool() {
        let guide = crate::ops::build_toolkit_guide(
            "imyourboyroy/enchi",
            Some(Path::new("/tmp/.enchi")),
            "enchi",
            Path::new("/tmp/enchi-mcp"),
            Path::new("/tmp/.enchi"),
        );
        let documented: Vec<&str> = guide
            .tool_summaries
            .iter()
            .map(|summary| summary.tool_name.as_str())
            .collect();
        for name in crate::service::EnchiMcpServer::registered_tool_names() {
            assert!(
                documented.contains(&name.as_str()),
                "tool `{name}` is registered but missing from get_toolkit_guide"
            );
        }
    }

    #[test]
    fn venv_python_path_uses_platform_layout() {
        let temp = TempDir::new().expect("tempdir");
        let path = venv_python_path(temp.path());
        if cfg!(windows) {
            assert!(path.ends_with("Scripts\\python.exe"));
        } else {
            assert!(path.ends_with("bin/python"));
        }
    }

    #[test]
    fn migrate_plan_is_read_only_and_survives_blockers() {
        use enchi_core::{AppConfig, AppContext};

        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join(".pyenv");
        std::fs::create_dir_all(root.join("versions")).expect("versions");
        let ctx = AppContext {
            root: root.clone(),
            dir: temp.path().to_path_buf(),
            exe_path: root.join("bin").join("enchi"),
            env_version: None,
            env_shell: None,
            path_env: None,
            path_ext: None,
            config: AppConfig::default(),
        };
        let to = temp.path().join(".enchi");
        let response = super::super::runtime::migrate_plan_response(
            &ctx,
            Some(to.clone()),
            vec![],
            false,
            false,
        )
        .expect("plan");
        assert_eq!(response.payload["applied"], false);
        assert_eq!(response.payload["plan"]["to"], to.display().to_string());
        assert!(
            response.payload["apply_with"]
                .as_str()
                .is_some_and(|command| command.starts_with("enchi migrate --apply --to ")),
            "{}",
            response.payload
        );
        assert!(!to.exists(), "planning must not create the new root");

        // A destination that already holds something else is a blocker; the plan still comes back.
        std::fs::create_dir_all(&to).expect("destination");
        std::fs::write(to.join("something"), "x").expect("file");
        let blocked =
            super::super::runtime::migrate_plan_response(&ctx, Some(to), vec![], false, false)
                .expect("a blocked plan is still returned");
        assert!(
            !blocked.payload["plan"]["blockers"]
                .as_array()
                .expect("blockers array")
                .is_empty(),
            "{}",
            blocked.payload
        );
    }
}
