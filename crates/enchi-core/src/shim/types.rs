// ./crates/enchi-core/src/shim/types.rs
//! Shared shim models and guards for exec/rehash workflows.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub(super) const SHIM_MANIFEST_FILE: &str = ".enchi-shims.json";
/// Written by releases before 1.0.
pub(super) const PREVIOUS_SHIM_MANIFEST_FILE: &str = ".pyenv-shims.json";
pub(super) const SHIM_LOCK_FILE: &str = ".enchi-shims.lock";
pub(super) const LEGACY_SHIM_LOCK_FILE: &str = ".pyenv-shims.lock";
pub(super) const SHIM_LOCK_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub(super) struct ShimManifest {
    pub generated_at_epoch_seconds: u64,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExecTarget {
    pub executable: PathBuf,
    pub prefix_dirs: Vec<PathBuf>,
    pub version_name: Option<String>,
}

/// What a refresh of the shims changed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct RehashSummary {
    pub total: usize,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Shims that were there and pointed somewhere else.
    pub updated: usize,
}

impl RehashSummary {
    pub fn changed(&self) -> bool {
        !self.added.is_empty() || !self.removed.is_empty()
    }

    /// One line for people, such as `Shims refreshed: added black, blackd (67 commands).`
    pub fn describe(&self) -> String {
        let mut changes = Vec::new();
        if !self.added.is_empty() {
            changes.push(format!("added {}", name_list(&self.added)));
        }
        if !self.removed.is_empty() {
            changes.push(format!("removed {}", name_list(&self.removed)));
        }
        if self.updated > 0 {
            changes.push(format!("updated {}", self.updated));
        }
        let noun = if self.total == 1 {
            "command"
        } else {
            "commands"
        };
        if changes.is_empty() {
            format!("Shims are up to date ({} {noun}).", self.total)
        } else {
            format!(
                "Shims refreshed: {} ({} {noun}).",
                changes.join("; "),
                self.total
            )
        }
    }
}

fn name_list(names: &[String]) -> String {
    const SHOWN: usize = 8;
    if names.len() <= SHOWN {
        return names.join(", ");
    }
    format!(
        "{} and {} more",
        names[..SHOWN].join(", "),
        names.len() - SHOWN
    )
}
