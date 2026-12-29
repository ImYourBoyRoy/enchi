// ./crates/enchi-core/src/install/pending.rs
//! Records of installs under way, so that an interrupted one is finished or removed.
//!
//! Each install holds a lock on `versions/.install-<version>.lock` and notes how far it got in
//! `versions/.install-<version>.json`. The operating system drops the lock however the process
//! ends, so a record nobody holds the lock for belongs to an install that will never finish.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::error::EnchiError;
use crate::fs_util::process_exists;
use crate::removal;

use super::report::{io_error, sanitize_for_fs};
use super::types::{InstallPlan, install_receipt};

const RECORD_PREFIX: &str = ".install-";
/// The working folders of an install, named `<prefix><version>-<pid>-<millis>`.
const STAGING_PREFIXES: [&str; 3] = [".building-source-", ".building-work-", ".installing-"];
/// Someone looking at a leftover holds its lock for a moment.
const CLAIM_WAIT: Duration = Duration::from_secs(1);
/// A program being started holds a copy of every open file for a moment, and a lock with it.
const SETTLE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Stage {
    /// The runtime folder is missing or partial.
    Building,
    /// Every file is in place; checks, pip, the receipt and shims remain.
    Placed,
}

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    pid: u32,
    stage: Stage,
    plan: InstallPlan,
}

/// What an earlier install of one version left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Leftover {
    /// Nothing, or only traces of an install that did finish.
    None,
    /// Another enchi is installing it now.
    Running,
    /// Its files are all in place, so only the last steps have to be run.
    Finishable(Box<InstallPlan>),
    /// A partial runtime or working folders that cannot be used.
    Discardable,
    /// Working folders of a release that kept no records, beside a runtime that may be partial.
    Unsure,
}

/// Whether `version_dir` holds a runtime that is still being installed, or never was completely:
/// an install recorded it, the folder carries that install's mark, and no receipt was written.
pub(crate) fn is_incomplete(version_dir: &Path) -> bool {
    let (Some(versions_dir), Some(name)) = (version_dir.parent(), version_dir.file_name()) else {
        return false;
    };
    record_path(versions_dir, &name.to_string_lossy()).is_file()
        && removal::is_incomplete(version_dir)
        && install_receipt(version_dir).is_none()
}

/// What was interrupted, by version name. Running and finished installs are left out.
pub(crate) fn interrupted(versions_dir: &Path) -> Vec<(String, Leftover)> {
    traced_versions(versions_dir)
        .into_iter()
        .filter_map(|name| match inspect(versions_dir, &name) {
            Leftover::None | Leftover::Running => None,
            leftover => Some((name, leftover)),
        })
        .collect()
}

/// A line for each interrupted install, saying which command deals with it.
pub(crate) fn interrupted_notes(versions_dir: &Path) -> Vec<String> {
    interrupted(versions_dir)
        .into_iter()
        .map(|(name, leftover)| match leftover {
            Leftover::Finishable(_) => {
                format!("enchi: {name} is half-installed; `enchi install {name}` finishes it")
            }
            Leftover::Unsure => format!(
                "enchi: {name} may be only partly installed; `enchi install --force {name}` replaces it"
            ),
            _ => format!(
                "enchi: an interrupted install of {name} left files behind; `enchi doctor --fix` removes them"
            ),
        })
        .collect()
}

/// Remove what cannot be finished and tidy up after installs that did. Returns the versions
/// something was removed for.
pub(crate) fn discard_interrupted(versions_dir: &Path) -> Vec<String> {
    let mut removed = Vec::new();
    for name in traced_versions(versions_dir) {
        let Ok(Some(claim)) = Claim::try_acquire(versions_dir, &name, SETTLE) else {
            continue;
        };
        match claim.leftover() {
            Leftover::Discardable if claim.discard().is_ok() => removed.push(name),
            Leftover::None => claim.forget(),
            _ => {}
        }
    }
    removed
}

/// Look without changing anything.
pub(crate) fn inspect(versions_dir: &Path, name: &str) -> Leftover {
    // A record nobody can lock belongs to a running install.
    if let Ok(file) = File::open(lock_path(versions_dir, name))
        && lock_within(&file, SETTLE).is_none()
    {
        return Leftover::Running;
    }
    classify(versions_dir, name, false)
}

/// The sole right to install, finish or remove one version.
pub(super) struct Claim {
    versions_dir: PathBuf,
    name: String,
    /// `false` on a file system without locks, where the recorded process id has to do.
    locked: bool,
    _lock: File,
}

impl Claim {
    /// `None` while another enchi has it.
    pub(super) fn try_acquire(
        versions_dir: &Path,
        name: &str,
        wait: Duration,
    ) -> Result<Option<Self>, EnchiError> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path(versions_dir, name))
            .map_err(io_error)?;
        let Some(locked) = lock_within(&file, wait) else {
            return Ok(None);
        };
        Ok(Some(Self {
            versions_dir: versions_dir.to_path_buf(),
            name: name.to_string(),
            locked,
            _lock: file,
        }))
    }

    /// The claim for installing into `install_dir`.
    pub(super) fn for_install(install_dir: &Path) -> Result<Self, EnchiError> {
        let (Some(versions_dir), Some(name)) = (install_dir.parent(), install_dir.file_name())
        else {
            return Err(EnchiError::Io(
                "enchi: invalid install directory".to_string(),
            ));
        };
        let name = name.to_string_lossy();
        let claim = Self::try_acquire(versions_dir, &name, CLAIM_WAIT)?;
        match claim {
            Some(claim) if claim.leftover() != Leftover::Running => Ok(claim),
            _ => Err(EnchiError::Io(format!(
                "enchi: another enchi is installing {name}; wait for it to finish"
            ))),
        }
    }

    pub(super) fn leftover(&self) -> Leftover {
        classify(&self.versions_dir, &self.name, !self.locked)
    }

    /// Note how far the install has got.
    pub(super) fn record(&self, stage: Stage, plan: &InstallPlan) -> Result<(), EnchiError> {
        let record = Record {
            pid: process::id(),
            stage,
            plan: plan.clone(),
        };
        let payload = serde_json::to_vec_pretty(&record).map_err(|error| {
            EnchiError::Io(format!("enchi: failed to record the install: {error}"))
        })?;
        // Renamed into place, so that an interruption cannot leave half a record.
        let path = record_path(&self.versions_dir, &self.name);
        let partial = path.with_extension("tmp");
        fs::write(&partial, payload).map_err(io_error)?;
        fs::rename(&partial, &path).map_err(io_error)
    }

    /// Remove what was left behind. The runtime folder goes only when it carries the mark of an
    /// install that made it and never completed it. A runtime that install had moved out of the
    /// way to replace is put back.
    pub(super) fn discard(&self) -> Result<(), EnchiError> {
        let install_dir = self.versions_dir.join(&self.name);
        if is_incomplete(&install_dir) && !removal::has_nested_envs(&install_dir) {
            removal::remove_tree(&self.versions_dir, &install_dir).map_err(io_error)?;
        }
        if let Some(record) = read_record(&self.versions_dir, &self.name)
            && !install_dir.exists()
            && let Some(parked) = set_aside_by(&self.versions_dir, &self.name, record.pid)
        {
            fs::rename(parked, &install_dir).map_err(io_error)?;
        }
        self.forget();
        Ok(())
    }

    /// Drop the record and working folders, leaving the runtime folder as it is.
    pub(super) fn forget(&self) {
        for (_, path) in staging_dirs(&self.versions_dir, &self.name) {
            let _ = fs::remove_dir_all(path);
        }
        let _ = fs::remove_file(record_path(&self.versions_dir, &self.name));
    }
}

/// Lock `file`, trying for `wait`. `None` while someone else holds it, `Some(false)` on a file
/// system without locks.
fn lock_within(file: &File, wait: Duration) -> Option<bool> {
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(true),
            Err(TryLockError::Error(_)) => return Some(false),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return None,
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(25)),
        }
    }
}

fn classify(versions_dir: &Path, name: &str, trust_pid: bool) -> Leftover {
    let install_dir = versions_dir.join(name);
    let staging = staging_dirs(versions_dir, name);
    let completed = install_receipt(&install_dir).is_some();

    let path = record_path(versions_dir, name);
    if path.is_file() {
        let record = read_record(versions_dir, name);
        if trust_pid && record.as_ref().is_some_and(|r| process_exists(r.pid)) {
            return Leftover::Running;
        }
        let set_aside = record
            .as_ref()
            .is_some_and(|r| set_aside_by(versions_dir, name, r.pid).is_some());
        if completed || (!install_dir.exists() && staging.is_empty() && !set_aside) {
            return Leftover::None;
        }
        // A folder without the mark is not the one the recorded install made: a migration or the
        // person put it there, or the install was cut off before it touched what was there.
        if install_dir.exists() && !removal::is_incomplete(&install_dir) {
            return Leftover::None;
        }
        return match record {
            // A runtime cannot be moved, so only one still where it was built can be finished.
            Some(record)
                if record.stage == Stage::Placed
                    && record.plan.install_dir == install_dir
                    && install_dir.is_dir() =>
            {
                Leftover::Finishable(Box::new(record.plan))
            }
            _ => Leftover::Discardable,
        };
    }

    if staging.is_empty() {
        Leftover::None
    } else if staging.iter().any(|(pid, _)| process_exists(*pid)) {
        Leftover::Running
    } else if install_dir.exists() && !completed {
        Leftover::Unsure
    } else {
        Leftover::Discardable
    }
}

fn read_record(versions_dir: &Path, name: &str) -> Option<Record> {
    let bytes = fs::read(record_path(versions_dir, name)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The copy of this version that process `pid` set aside to replace it.
fn set_aside_by(versions_dir: &Path, version: &str, pid: u32) -> Option<PathBuf> {
    let prefix = format!(".replaced-{}-{pid}-", sanitize_for_fs(version));
    entry_names(versions_dir)
        .find(|name| {
            name.strip_prefix(&prefix)
                .is_some_and(|millis| millis.parse::<u128>().is_ok())
        })
        .map(|name| versions_dir.join(name))
}

/// Every version with a record or working folders.
fn traced_versions(versions_dir: &Path) -> BTreeSet<String> {
    entry_names(versions_dir)
        .filter_map(|name| {
            if let Some(version) = name
                .strip_prefix(RECORD_PREFIX)
                .and_then(|rest| rest.strip_suffix(".json"))
            {
                return Some(version.to_string());
            }
            parse_staging_name(&name).map(|(version, _)| version.to_string())
        })
        .collect()
}

fn staging_dirs(versions_dir: &Path, version: &str) -> Vec<(u32, PathBuf)> {
    entry_names(versions_dir)
        .filter_map(|name| {
            let (found, pid) = parse_staging_name(&name)?;
            (found == version).then(|| (pid, versions_dir.join(&name)))
        })
        .collect()
}

fn parse_staging_name(name: &str) -> Option<(&str, u32)> {
    let rest = STAGING_PREFIXES
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))?;
    let mut parts = rest.rsplitn(3, '-');
    let _millis: u128 = parts.next()?.parse().ok()?;
    let pid = parts.next()?.parse().ok()?;
    Some((parts.next()?, pid))
}

fn entry_names(dir: &Path) -> impl Iterator<Item = String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
}

fn record_path(versions_dir: &Path, name: &str) -> PathBuf {
    versions_dir.join(format!("{RECORD_PREFIX}{name}.json"))
}

fn lock_path(versions_dir: &Path, name: &str) -> PathBuf {
    versions_dir.join(format!("{RECORD_PREFIX}{name}.lock"))
}
