// ./crates/enchi-core/src/preflight/mod.rs
//! Platform intelligence and install preflight for CLI, MCP, GUI, and local agents.

mod android;
mod gate;
mod intel;
mod linux;
mod macos;
mod packages;
mod report;
mod types;

#[cfg(test)]
mod tests;

pub use intel::build_platform_intelligence;
pub use report::{cmd_environment, cmd_preflight};
pub use types::{PlatformFact, PlatformIntelligence, PreflightVerdict};

pub(crate) use android::{
    RequirementKind, TERMUX_REQUIREMENTS, add_posix_shm, android_source_build_env,
    compiler_api_level, inspect_android_toolchain, is_termux_environment, resolve_termux_prefix,
};
pub(crate) use gate::ensure_source_build_ready;
pub(crate) use linux::on_path;
pub(crate) use macos::{inspect_macos_toolchain, macos_source_build_env};
pub(crate) use packages::{
    BREW_PACKAGES, install_build_packages, missing_build_packages, offer_build_packages,
};
