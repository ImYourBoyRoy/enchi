// ./crates/enchi-core/src/migrate/journal.rs
//! The record of a migration, written after every step so a crash resumes instead of corrupting.
//!
//! It lives in the new root (`<new root>/.migration/journal.json`). Nothing in the old root is
//! ever deleted by a migration, so the journal is the only state.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const JOURNAL_DIR: &str = ".migration";
const JOURNAL_FILE: &str = "journal.json";
const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Items are being moved.
    Running,
    /// Something failed; the profile and the old root are untouched. Fix it and run again.
    NeedsAttention,
    /// Everything moved and the shell profile points at the new root.
    Rewired,
    /// Finished.
    Complete,
    RolledBack,
}

impl Phase {
    /// The name used in the journal file and in messages.
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Running => "running",
            Phase::NeedsAttention => "needs_attention",
            Phase::Rewired => "rewired",
            Phase::Complete => "complete",
            Phase::RolledBack => "rolled_back",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemState {
    pub status: Status,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub schema: u32,
    pub from: PathBuf,
    pub to: PathBuf,
    /// Where the old root goes when the compatibility link is made.
    pub backup: PathBuf,
    pub compat_link: bool,
    pub phase: Phase,
    pub items: BTreeMap<String, ItemState>,
    #[serde(default)]
    pub notes: Vec<String>,
    /// `--cleanup` has deleted from the backup, so it is no longer a whole install to go back to.
    #[serde(default)]
    pub cleaned: bool,
}

impl Journal {
    pub fn new(from: &Path, to: &Path, compat_link: bool) -> Self {
        Self {
            schema: SCHEMA,
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            backup: backup_path(from),
            compat_link,
            phase: Phase::Running,
            items: BTreeMap::new(),
            notes: Vec::new(),
            cleaned: false,
        }
    }

    pub fn path_in(root: &Path) -> PathBuf {
        root.join(JOURNAL_DIR).join(JOURNAL_FILE)
    }

    pub fn load(root: &Path) -> Option<Journal> {
        let text = fs::read_to_string(Self::path_in(root)).ok()?;
        let journal: Journal = serde_json::from_str(&text).ok()?;
        (journal.schema == SCHEMA).then_some(journal)
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path_in(&self.to);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        // Write beside the journal and rename, so a crash never leaves half a file.
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, text)
            .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
        fs::rename(&temporary, &path)
            .map_err(|error| format!("cannot update {}: {error}", path.display()))
    }

    pub fn status(&self, key: &str) -> Status {
        self.items
            .get(key)
            .map(|state| state.status)
            .unwrap_or(Status::Pending)
    }

    pub fn set(&mut self, key: &str, status: Status, message: impl Into<String>) {
        self.items.insert(
            key.to_string(),
            ItemState {
                status,
                message: message.into(),
            },
        );
    }

    pub fn failures(&self) -> Vec<(&String, &ItemState)> {
        self.items
            .iter()
            .filter(|(_, state)| state.status == Status::Failed)
            .collect()
    }
}

/// `<root>.pre-enchi`, beside the old root.
pub fn backup_path(from: &Path) -> PathBuf {
    let mut name = from
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "root".into());
    name.push(".pre-enchi");
    from.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backup_sits_beside_the_old_root() {
        assert_eq!(
            backup_path(Path::new("/home/u/.pyenv")),
            PathBuf::from("/home/u/.pyenv.pre-enchi")
        );
    }

    #[test]
    fn a_journal_round_trips_and_ignores_other_schemas() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::new(Path::new("/old/.pyenv"), dir.path(), true);
        journal.set("runtime:3.14.10", Status::Done, "");
        journal.set("venv:3.14.10/envs/a", Status::Failed, "pip check failed");
        journal.phase = Phase::NeedsAttention;
        journal.save().unwrap();

        let loaded = Journal::load(dir.path()).unwrap();
        assert_eq!(loaded, journal);
        assert_eq!(loaded.status("runtime:3.14.10"), Status::Done);
        assert_eq!(loaded.status("runtime:never-seen"), Status::Pending);
        assert_eq!(loaded.failures().len(), 1);

        std::fs::write(
            Journal::path_in(dir.path()),
            r#"{"schema": 99, "from": "/a", "to": "/b"}"#,
        )
        .unwrap();
        assert!(Journal::load(dir.path()).is_none());
    }
}
