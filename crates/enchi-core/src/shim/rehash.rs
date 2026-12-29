// ./crates/enchi-core/src/shim/rehash.rs
//! Shim manifest, locking, inventory scanning, and rehash execution.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::EnchiError;
use crate::catalog::installed_version_names;
use crate::command::CommandReport;
use crate::context::AppContext;
use crate::plugin::collect_rehash_hook_names;
use crate::runtime::{collect_shim_names_from_prefix, inventory_roots_for_version};

use super::paths::{is_leftover, remove_shim_artifacts};
use super::render::{generated_shim_command, replace_file, write_shim_artifacts};
use super::types::{
    LEGACY_SHIM_LOCK_FILE, PREVIOUS_SHIM_MANIFEST_FILE, RehashSummary, SHIM_LOCK_FILE,
    SHIM_LOCK_WAIT, SHIM_MANIFEST_FILE, ShimManifest,
};

pub fn cmd_rehash(ctx: &AppContext) -> CommandReport {
    match rehash_shims(ctx) {
        Ok(summary) => CommandReport::success(vec![summary.describe()]),
        Err(error) => CommandReport::failure(vec![error.to_string()], 1),
    }
}

/// Bring the shims in line with what is installed, waiting for another refresh to finish first.
pub(crate) fn rehash_shims(ctx: &AppContext) -> Result<RehashSummary, EnchiError> {
    let shims_dir = ctx.shims_dir();
    fs::create_dir_all(&shims_dir).map_err(io_error)?;
    let _lock = lock_shims(&shims_dir, SHIM_LOCK_WAIT)?;
    refresh(ctx, &shims_dir)
}

/// Refresh the shims while a shell starts. Several terminals often open together, so one that
/// finds a refresh running leaves it to that one, and nothing is ever printed over a new prompt:
/// `enchi rehash` and `enchi doctor` report problems when asked.
pub(crate) fn rehash_shims_at_startup(ctx: &AppContext) {
    let shims_dir = ctx.shims_dir();
    if let Ok(Some(_lock)) = open_lock(&shims_dir).map(|file| try_lock(file).ok()) {
        let _ = refresh(ctx, &shims_dir);
    }
}

/// Refresh after packages changed. `Some` describes commands that appeared or went away.
pub(crate) fn rehash_after_change(ctx: &AppContext) -> Option<String> {
    match rehash_shims(ctx) {
        Ok(summary) => summary.changed().then(|| summary.describe()),
        Err(error) => Some(error.to_string()),
    }
}

fn refresh(ctx: &AppContext, shims_dir: &Path) -> Result<RehashSummary, EnchiError> {
    let commands = collect_rehash_commands(ctx)?;
    let current = commands.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut summary = RehashSummary {
        total: commands.len(),
        ..RehashSummary::default()
    };

    // The manifest alone is not enough: one lost or cut short would leave its shims for ever.
    let previous = read_shim_manifest(shims_dir).unwrap_or_default();
    let mut stale = previous.commands.iter().cloned().collect::<HashSet<_>>();
    for entry in fs::read_dir(shims_dir).map_err(io_error)?.flatten() {
        let path = entry.path();
        if is_leftover(&path) {
            let _ = fs::remove_file(&path);
        } else if let Some(command) = generated_shim_command(&path) {
            stale.insert(command);
        }
    }

    for command in &commands {
        let existed = super::paths::shim_native_path(shims_dir, command).exists();
        if write_shim_artifacts(ctx, shims_dir, command)? {
            if existed {
                summary.updated += 1;
            } else {
                summary.added.push(command.clone());
            }
        }
    }

    for command in stale {
        if !current.contains(command.as_str()) && remove_shim_artifacts(shims_dir, &command) {
            summary.removed.push(command);
        }
    }
    summary.removed.sort();

    // An update can leave the same commands listed under the previous file name.
    if previous.commands != commands || !shims_dir.join(SHIM_MANIFEST_FILE).is_file() {
        write_shim_manifest(shims_dir, &commands)?;
    }
    Ok(summary)
}

/// Every file in `shims_dir` that Enchi wrote: the shims (known by their contents), their
/// siblings, and the manifest and lock files. Another tool's shims are not listed.
pub(crate) fn owned_shim_files(shims_dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = fs::read_dir(shims_dir) else {
        return Vec::new();
    };
    let mut commands = HashSet::new();
    let mut files = Vec::new();
    for path in entries.flatten().map(|entry| entry.path()) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if is_leftover(&path)
            || [
                SHIM_MANIFEST_FILE,
                PREVIOUS_SHIM_MANIFEST_FILE,
                SHIM_LOCK_FILE,
                LEGACY_SHIM_LOCK_FILE,
            ]
            .contains(&name.as_ref())
        {
            files.push(path);
        } else if let Some(command) = generated_shim_command(&path) {
            commands.insert(command);
        }
    }
    for command in commands {
        files.extend(
            super::paths::shim_artifact_paths(shims_dir, &command)
                .into_iter()
                .filter(|path| fs::symlink_metadata(path).is_ok()),
        );
    }
    files.sort();
    files.dedup();
    files
}

fn collect_rehash_commands(ctx: &AppContext) -> Result<Vec<String>, EnchiError> {
    let mut commands = HashSet::new();

    for version in installed_version_names(ctx)? {
        for prefix in inventory_roots_for_version(ctx, &version) {
            commands.extend(collect_shim_names_from_prefix(
                &prefix,
                ctx.path_ext.as_deref(),
            )?);
        }
    }

    for hook_name in collect_rehash_hook_names(ctx, &[])? {
        commands.insert(hook_name);
    }

    expand_python_shim_commands(&mut commands);

    let mut values = commands.into_iter().collect::<Vec<_>>();
    values.sort_by_key(|value| (value.to_ascii_lowercase(), value.clone()));
    Ok(values)
}

fn expand_python_shim_commands(commands: &mut HashSet<String>) {
    if commands.contains("python") {
        commands.insert("python3".to_string());
    }
    if commands.contains("pip") {
        commands.insert("pip3".to_string());
    }
}

fn read_shim_manifest(shims_dir: &Path) -> Option<ShimManifest> {
    let contents = [SHIM_MANIFEST_FILE, PREVIOUS_SHIM_MANIFEST_FILE]
        .iter()
        .find_map(|name| fs::read_to_string(shims_dir.join(name)).ok())?;
    let contents = crate::text::strip_utf8_bom(&contents);
    serde_json::from_str(contents).ok()
}

fn write_shim_manifest(shims_dir: &Path, commands: &[String]) -> Result<(), EnchiError> {
    let path = shims_dir.join(SHIM_MANIFEST_FILE);
    let manifest = ShimManifest {
        generated_at_epoch_seconds: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        commands: commands.to_vec(),
    };
    let payload = serde_json::to_string_pretty(&manifest).map_err(|error| {
        EnchiError::Io(format!("enchi: failed to serialize shim manifest: {error}"))
    })?;
    replace_file(&path, payload.as_bytes())?;
    let _ = fs::remove_file(shims_dir.join(PREVIOUS_SHIM_MANIFEST_FILE));
    Ok(())
}

fn open_lock(shims_dir: &Path) -> Result<File, EnchiError> {
    // Older versions used the file's existence as the lock and could leave it behind.
    let _ = fs::remove_file(shims_dir.join(LEGACY_SHIM_LOCK_FILE));
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(shims_dir.join(SHIM_LOCK_FILE))
        .map_err(io_error)
}

/// The operating system drops the lock when its holder exits, however that happens. A file
/// system without locks (some network drives) goes without: every write is atomic anyway.
fn try_lock(file: File) -> Result<File, File> {
    match file.try_lock() {
        Ok(()) | Err(TryLockError::Error(_)) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(file),
    }
}

fn lock_shims(shims_dir: &Path, wait: Duration) -> Result<File, EnchiError> {
    let deadline = Instant::now() + wait;
    let mut file = open_lock(shims_dir)?;
    loop {
        match try_lock(file) {
            Ok(file) => return Ok(file),
            Err(_) if Instant::now() >= deadline => {
                return Err(EnchiError::Io(
                    "enchi: another enchi has been refreshing the shims for a while; try `enchi rehash` again in a moment"
                        .to_string(),
                ));
            }
            Err(busy) => file = busy,
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn io_error(error: std::io::Error) -> EnchiError {
    EnchiError::Io(format!("enchi: {error}"))
}
