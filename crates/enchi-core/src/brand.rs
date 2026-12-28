// ./crates/enchi-core/src/brand.rs
//! Product naming in one place: display name, command names, environment variables, install
//! directories and release-asset prefixes. What Enchi still knows about pyenv is in `pyenv.rs`.
//!
//! The GUI keeps its own copy of the display name in `crates/enchi-gui/ui/brand.js`.

/// Display name used in messages and UI.
pub const NAME: &str = "Enchi";

/// Base names of the executables (without `.exe`).
pub const CLI: &str = "enchi";
pub const MCP: &str = "enchi-mcp";
pub const GUI: &str = "enchi-gui";

/// Install-root environment variable.
pub const ROOT_ENV: &str = "ENCHI_ROOT";

/// Default root directory name under the home directory.
pub const ROOT_DIR: &str = ".enchi";

/// GitHub repository that publishes releases. It was `imyourboyroy/pyenv-native` until 0.9.0; the old
/// URLs and API paths redirect, which is how already-installed 0.7.x/0.8.x updaters still find it.
/// Never create another repository with the old name: that would break the redirect.
pub const RELEASE_REPO: &str = "imyourboyroy/enchi";

/// Release-asset name prefix: `<prefix>-<platform>-<arch>.<ext>`.
pub const ASSET_PREFIX: &str = "enchi";

/// Environment variable that redirects release-asset downloads (mirrors, local testing).
pub const RELEASE_BASE_URL_ENV: &str = "ENCHI_RELEASE_BASE_URL";

/// Marker fenced around the block this tool writes into shell profiles, and the earlier one.
pub const PROFILE_BEGIN: &str = "# >>> enchi init >>>";
pub const PROFILE_END: &str = "# <<< enchi init <<<";
pub const LEGACY_PROFILE_BEGIN: &str = "# >>> pyenv-native init >>>";
pub const LEGACY_PROFILE_END: &str = "# <<< pyenv-native init <<<";

/// Values for `{ $brand }` / `{ $command }` in the message catalogs.
pub const CATALOG_ARGS: [(&str, &str); 2] = [("brand", NAME), ("command", CLI)];

/// `base` with the platform executable suffix.
pub fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

/// Whether `stem` (a file name without extension) is this tool's command-line binary. Companion
/// binaries (`*-gui`, `*-mcp`) are not.
pub fn is_cli_name(stem: &str) -> bool {
    matches!(stem.to_ascii_lowercase().as_str(), CLI | "enchi-cli")
}

/// Whether `stem` is a companion (GUI or MCP) binary.
pub fn is_companion_name(stem: &str) -> bool {
    matches!(stem.to_ascii_lowercase().as_str(), GUI | MCP)
}

/// The install-root variable as set in the environment: `ENCHI_ROOT`, else the root a
/// pyenv-native install was given, while it has not been migrated.
pub fn root_from_env() -> Option<std::ffi::OsString> {
    std::env::var_os(ROOT_ENV)
        .filter(|value| !value.is_empty())
        .or_else(|| crate::pyenv::managed_root_from_env(std::env::var_os(crate::pyenv::ROOT_ENV)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_enchi_names_are_recognised() {
        for name in ["enchi", "ENCHI", "enchi-cli"] {
            assert!(is_cli_name(name), "{name}");
        }
        for name in ["pyenv", "enchi-gui", "enchi-mcp", "python"] {
            assert!(!is_cli_name(name), "{name}");
        }
    }

    #[test]
    fn companions_are_not_cli() {
        for name in ["enchi-gui", "enchi-mcp"] {
            assert!(is_companion_name(name), "{name}");
            assert!(!is_cli_name(name), "{name}");
        }
    }

    #[test]
    fn exe_name_adds_the_platform_suffix() {
        assert_eq!(exe_name("enchi").ends_with(".exe"), cfg!(windows));
    }
}
