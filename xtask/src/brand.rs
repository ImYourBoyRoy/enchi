// ./xtask/src/brand.rs
//! Product naming for the release automation, in one place.
//!
//! Mirrors `crates/enchi-core/src/brand.rs`. The only old name left is the system package that
//! `enchi` replaces.

/// Display name used in installers, desktop entries, and formulas.
pub const NAME: &str = "Enchi";

/// Executable base names (without `.exe`).
pub const CLI: &str = "enchi";
pub const MCP: &str = "enchi-mcp";
pub const GUI: &str = "enchi-gui";

/// Release-asset prefixes: `<prefix>-<platform>-<arch>.<ext>`.
pub const ASSET_PREFIX: &str = "enchi";

/// System package name, and the name it replaces.
pub const PACKAGE: &str = CLI;
pub const LEGACY_PACKAGE: &str = "pyenv-native";

/// Linux desktop id, macOS app bundle id, and Tauri identifier.
pub const APP_ID: &str = "com.imyourboyroy.enchi";
/// macOS installer receipt identifier; `enchi self-uninstall --system` reads the same value.
pub const PKG_IDENTIFIER: &str = "com.imyourboyroy.enchi.pkg";
/// Reverse-DNS organisation for the macOS installer.
pub const ORGANIZATION: &str = "com.imyourboyroy";

/// The GitHub repository that publishes releases. It was `imyourboyroy/pyenv-native` until 0.9.0;
/// old URLs redirect, and a new repository must never reuse the old name.
pub const GITHUB_REPO: &str = "imyourboyroy/enchi";

/// `https://github.com/<owner>/<repo>`.
pub fn repo_url() -> String {
    format!("https://github.com/{GITHUB_REPO}")
}

/// `enchi-<platform>-<arch>`: the current bundle (and archive) stem.
pub fn bundle_stem(platform: &str, architecture: &str) -> String {
    format!("{ASSET_PREFIX}-{platform}-{architecture}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_name_the_platform() {
        assert_eq!(bundle_stem("linux", "x64"), "enchi-linux-x64");
    }

    #[test]
    fn repo_url_follows_the_repository_constant() {
        assert_eq!(repo_url(), format!("https://github.com/{GITHUB_REPO}"));
    }
}
