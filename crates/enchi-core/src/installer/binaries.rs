// ./crates/enchi-core/src/installer/binaries.rs
//! Replacing installed executables safely, including ones that are currently running.
//!
//! POSIX allows renaming a new file over a running executable. Windows does not, but it does
//! allow renaming a running executable *out of the way*, so the old file is parked under a unique
//! `.old-*` name and swept up on a later run once the process using it has exited.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fs_util::remove_file_with_retry;
use crate::fs_util::rename_with_retry;

/// What `install_binary` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinaryInstall {
    /// The destination now holds the source's bytes.
    Installed,
    /// Source and destination are the same file; nothing to do.
    AlreadyInPlace,
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn sibling_with_name(path: &Path, name: String) -> PathBuf {
    path.with_file_name(name)
}

/// Install `source` as `destination`, replacing any existing (possibly running) file.
pub(crate) fn install_binary(source: &Path, destination: &Path) -> io::Result<BinaryInstall> {
    if same_file(source, destination) {
        return Ok(BinaryInstall::AlreadyInPlace);
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }

    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(crate::brand::CLI)
        .to_string();
    let staged = sibling_with_name(destination, format!(".{file_name}.new-{}", unique_suffix()));

    fs::copy(source, &staged)?;
    if let Err(error) = make_executable(&staged) {
        let _ = fs::remove_file(&staged);
        return Err(error);
    }

    let result = swap_into_place(&staged, destination, &file_name);
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result.map(|()| BinaryInstall::Installed)
}

#[cfg(unix)]
fn swap_into_place(staged: &Path, destination: &Path, _file_name: &str) -> io::Result<()> {
    // rename(2) atomically replaces the target even while it is executing.
    fs::rename(staged, destination)
}

#[cfg(not(unix))]
fn swap_into_place(staged: &Path, destination: &Path, file_name: &str) -> io::Result<()> {
    let parked = if destination.exists() {
        let parked = sibling_with_name(destination, format!("{file_name}.old-{}", unique_suffix()));
        rename_with_retry(destination, &parked)?;
        Some(parked)
    } else {
        None
    };
    match rename_with_retry(staged, destination) {
        Ok(()) => Ok(()),
        Err(error) => {
            if let Some(parked) = parked {
                let _ = fs::rename(&parked, destination);
            }
            Err(error)
        }
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Whether `name` is a leftover of replacing one of Enchi's programs (`enchi.old-*` parked files,
/// `.enchi.new-*` staged copies).
pub(crate) fn is_replaced_binary(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ours = |prefix: &str| name.starts_with(prefix) || name.starts_with(&format!(".{prefix}"));
    (name.contains(".old-") || (name.contains(".new-") && name.starts_with('.')))
        && (ours("enchi") || (ours("pyenv") && crate::pyenv::is_native_file(path)))
}

/// Remove leftovers of earlier replacements (`*.old-*` parked files, `.*.new-*` staged copies).
/// Files still held open by a running process are skipped and retried on the next run.
pub(crate) fn sweep_replaced_binaries(bin_dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(bin_dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        if is_replaced_binary(&entry.path()) && remove_file_with_retry(&entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Delete an installed program. On Windows one that is running cannot be deleted but can be
/// renamed; the next sweep removes it.
pub(crate) fn retire_binary(path: &Path) -> io::Result<()> {
    if remove_file_with_retry(path).is_ok() {
        return Ok(());
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    rename_with_retry(
        path,
        &sibling_with_name(path, format!("{name}.old-{}", unique_suffix())),
    )
}

/// `.cmd`/`.ps1` launchers that let `cmd.exe` and PowerShell find the Windows executables.
pub(crate) fn windows_wrapper_files(include_mcp: bool) -> Vec<(String, String)> {
    let mut files = Vec::new();
    {
        let base = crate::brand::CLI;
        files.push((
            format!("{base}.cmd"),
            format!("@echo off\r\n\"%~dp0{base}.exe\" %*\r\n"),
        ));
        files.push((
            format!("{base}.ps1"),
            format!("& \"$PSScriptRoot\\{base}.exe\" @args\r\nexit $LASTEXITCODE\r\n"),
        ));
        files.push((
            format!("{base}-init.cmd"),
            format!(
                "@echo off\r\nfor /f \"delims=\" %%i in ('\"%~dp0{base}.exe\" init - cmd') do %%i\r\n"
            ),
        ));
    }
    if include_mcp {
        let base = crate::brand::MCP;
        files.push((
            format!("{base}.cmd"),
            format!("@echo off\r\n\"%~dp0{base}.exe\" %*\r\n"),
        ));
        files.push((
            format!("{base}.ps1"),
            format!("& \"$PSScriptRoot\\{base}.exe\" @args\r\nexit $LASTEXITCODE\r\n"),
        ));
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn installs_and_replaces_binaries() {
        let temp = TempDir::new().expect("tempdir");
        let source = temp.path().join("src").join("pyenv");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "v1").unwrap();
        let dest = temp.path().join("bin").join("pyenv");

        assert_eq!(
            install_binary(&source, &dest).unwrap(),
            BinaryInstall::Installed
        );
        assert_eq!(fs::read_to_string(&dest).unwrap(), "v1");

        fs::write(&source, "v2").unwrap();
        assert_eq!(
            install_binary(&source, &dest).unwrap(),
            BinaryInstall::Installed
        );
        assert_eq!(fs::read_to_string(&dest).unwrap(), "v2");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&dest).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "installed binary must be executable");
        }
    }

    #[test]
    fn detects_when_source_is_the_destination() {
        let temp = TempDir::new().expect("tempdir");
        let file = temp.path().join("pyenv");
        fs::write(&file, "x").unwrap();
        assert_eq!(
            install_binary(&file, &file).unwrap(),
            BinaryInstall::AlreadyInPlace
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "x");
    }

    #[test]
    fn no_staging_files_are_left_behind() {
        let temp = TempDir::new().expect("tempdir");
        let source = temp.path().join("pyenv");
        fs::write(&source, "x").unwrap();
        let bin = temp.path().join("bin");
        install_binary(&source, &bin.join("pyenv")).unwrap();
        let names: Vec<_> = fs::read_dir(&bin)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["pyenv".to_string()]);
    }

    #[test]
    fn sweeps_parked_and_staged_leftovers_only() {
        let temp = TempDir::new().expect("tempdir");
        for name in [
            "pyenv.exe",
            "pyenv.exe.old-1-2",
            ".pyenv.exe.new-3-4",
            "enchi.exe.old-5-6",
            ".enchi.exe.new-7-8",
            "unrelated.old-1",
        ] {
            fs::write(temp.path().join(name), "from pyenv-native").unwrap();
        }
        // Somebody's own script that only looks like a leftover.
        fs::write(temp.path().join("pyenv.old-mine"), "#!/bin/sh").unwrap();
        assert_eq!(sweep_replaced_binaries(temp.path()), 4);
        assert!(temp.path().join("pyenv.old-mine").exists());
        assert!(temp.path().join("pyenv.exe").exists());
        assert!(temp.path().join("unrelated.old-1").exists());
    }

    #[test]
    fn windows_wrappers_use_crlf_and_optionally_include_mcp() {
        let files = windows_wrapper_files(false);
        assert_eq!(files.len(), 3);
        assert!(files.iter().all(|(_, text)| text.ends_with("\r\n")));
        let names: Vec<_> = windows_wrapper_files(true)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names.len(), 5);
        assert!(
            names.contains(&"enchi.cmd".to_string())
                && names.contains(&"enchi-mcp.ps1".to_string())
        );
    }
}
