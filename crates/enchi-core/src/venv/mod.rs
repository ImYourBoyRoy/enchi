// ./crates/enchi-core/src/venv/mod.rs
//! Managed virtual environment commands for creating, listing, inspecting, renaming, deleting,
//! and assigning Enchi virtual environments under `ENCHI_ROOT/venvs/<runtime>/<name>`.

mod commands;
mod helpers;
mod inventory;
#[cfg(test)]
mod tests;
mod types;

pub use self::commands::{
    RebuildMode, VenvPackages, carry_packages_into, carry_runtime_packages, cmd_venv_create,
    cmd_venv_delete, cmd_venv_info, cmd_venv_list, cmd_venv_rename, cmd_venv_upgrade,
    cmd_venv_upgrade_noninteractive, cmd_venv_use, inspect_venv_packages, plan_venv_create,
    plan_venv_delete, plan_venv_rename, plan_venv_upgrade, rebuild_venv_in_root,
};
pub(crate) use self::helpers::interpreter_for_prefix;
pub use self::inventory::{
    list_managed_venvs, resolve_installed_runtime_version, resolve_managed_venv,
};
pub use self::types::{ManagedVenvInfo, VenvUseScope};
