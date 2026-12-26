// ./crates/enchi-core/src/shim/render.rs
//! Shim script rendering and filesystem write helpers.

use std::fs;
use std::path::Path;

use crate::PyenvError;
use crate::context::AppContext;

use super::paths::{
    leftover_path, remove_shim_file, shim_bat_path, shim_cmd_path, shim_native_path,
    shim_posix_path, shim_ps1_path,
};

/// Write the shim for `command`; `false` when it was already right.
pub(super) fn write_shim_artifacts(
    ctx: &AppContext,
    shims_dir: &Path,
    command: &str,
) -> Result<bool, PyenvError> {
    let launcher = ctx.cli_exe_path();
    if !cfg!(windows) {
        let shim_path = shim_posix_path(shims_dir, command);
        return write_if_different(&shim_path, render_posix_shim(&launcher).as_bytes());
    }

    let mut changed = false;
    if launcher.is_file() {
        changed |= create_windows_native_shim(&launcher, &shim_native_path(shims_dir, command))?;
    }
    for (path, contents) in [
        (shim_cmd_path(shims_dir, command), render_cmd_shim()),
        (shim_bat_path(shims_dir, command), render_bat_shim()),
        (shim_ps1_path(shims_dir, command), render_ps1_shim()),
    ] {
        changed |= write_if_different(&path, contents.as_bytes())?;
    }
    Ok(changed)
}

fn write_if_different(path: &Path, contents: &[u8]) -> Result<bool, PyenvError> {
    if fs::read(path).is_ok_and(|existing| existing == contents) && is_executable(path) {
        return Ok(false);
    }
    replace_file(path, contents)?;
    Ok(true)
}

/// Swap in a complete file, so another terminal never runs a shim that is half written.
pub(super) fn replace_file(path: &Path, contents: &[u8]) -> Result<(), PyenvError> {
    let staged = leftover_path(path);
    fs::write(&staged, contents)
        .map_err(io_error)
        .and_then(|()| make_executable(&staged))
        .and_then(|()| swap_in(&staged, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&staged);
        })
}

fn swap_in(staged: &Path, path: &Path) -> Result<(), PyenvError> {
    match fs::rename(staged, path) {
        Ok(()) => Ok(()),
        // The old shim is running (Windows): move it out of the way first.
        Err(_) if cfg!(windows) && remove_shim_file(path) => {
            fs::rename(staged, path).map_err(io_error)
        }
        Err(error) => Err(io_error(error)),
    }
}

/// The command a file in the shims directory is a generated shim for.
pub(super) fn generated_shim_command(path: &Path) -> Option<String> {
    let extension = path.extension().map(|value| value.to_string_lossy());
    if cfg!(windows) {
        let ours = extension.as_deref() == Some("cmd")
            && fs::read(path).is_ok_and(|contents| contents == render_cmd_shim().as_bytes());
        return ours.then(|| path.file_stem().map(|name| name.to_string_lossy().into()))?;
    }
    // Shims are tiny; anything larger was put there by someone else.
    if fs::metadata(path).ok()?.len() > 8192 {
        return None;
    }
    let contents = fs::read_to_string(path).ok()?;
    let ours = contents.starts_with("#!")
        && (contents.ends_with(POSIX_SHIM_TAIL) || contents.ends_with(LEGACY_POSIX_SHIM_TAIL));
    ours.then(|| path.file_name().map(|name| name.to_string_lossy().into()))?
}

const POSIX_SHIM_TAIL: &str = "' exec \"${0##*/}\" \"$@\"\n";
const LEGACY_POSIX_SHIM_TAIL: &str = "' exec \"$(basename \"$0\")\" \"$@\"\n";

fn render_cmd_shim() -> &'static str {
    "@echo off\r\n\"%~dp0%~n0.exe\" %*\r\n"
}

fn render_bat_shim() -> &'static str {
    "@echo off\r\n\"%~dp0%~n0.exe\" %*\r\n"
}

fn render_ps1_shim() -> &'static str {
    "$exe = Join-Path $PSScriptRoot ([System.IO.Path]::GetFileNameWithoutExtension($MyInvocation.MyCommand.Name) + '.exe')\r\n& $exe @args\r\nexit $LASTEXITCODE\r\n"
}

fn render_posix_shim(cli_exe: &Path) -> String {
    format!(
        "#!{}\nexec '{}{POSIX_SHIM_TAIL}",
        shebang_interpreter(),
        sh_single_quote(&cli_exe.display().to_string())
    )
}

/// Android has no `/usr/bin/env`. Termux's shells rewrite it, but programs started outside one
/// (Termux:Tasker, cron, an editor) would find every shim broken.
fn shebang_interpreter() -> String {
    crate::preflight::is_termux_environment()
        .then(crate::preflight::resolve_termux_prefix)
        .flatten()
        .map_or_else(
            || "/usr/bin/env sh".to_string(),
            |prefix| prefix.join("bin/sh").display().to_string(),
        )
}

fn create_windows_native_shim(source: &Path, destination: &Path) -> Result<bool, PyenvError> {
    if destination.exists() && files_match(source, destination)? {
        return Ok(false);
    }

    let staged = leftover_path(destination);
    fs::copy(source, &staged)
        .map_err(io_error)
        .and_then(|_| swap_in(&staged, destination))
        .inspect_err(|_| {
            let _ = fs::remove_file(&staged);
        })?;
    Ok(true)
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 == 0o111)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        true
    }
}

fn files_match(lhs: &Path, rhs: &Path) -> Result<bool, PyenvError> {
    let lhs_meta = fs::metadata(lhs).map_err(io_error)?;
    let rhs_meta = fs::metadata(rhs).map_err(io_error)?;
    if lhs_meta.len() != rhs_meta.len() {
        return Ok(false);
    }

    let lhs_file = fs::File::open(lhs).map_err(io_error)?;
    let rhs_file = fs::File::open(rhs).map_err(io_error)?;
    let mut lhs_reader = std::io::BufReader::new(lhs_file);
    let mut rhs_reader = std::io::BufReader::new(rhs_file);
    let mut lhs_buffer = [0u8; 8192];
    let mut rhs_buffer = [0u8; 8192];

    loop {
        use std::io::Read as _;

        let lhs_read = lhs_reader.read(&mut lhs_buffer).map_err(io_error)?;
        let rhs_read = rhs_reader.read(&mut rhs_buffer).map_err(io_error)?;
        if lhs_read != rhs_read {
            return Ok(false);
        }
        if lhs_read == 0 {
            return Ok(true);
        }
        if lhs_buffer[..lhs_read] != rhs_buffer[..rhs_read] {
            return Ok(false);
        }
    }
}

pub(super) fn make_executable(path: &Path) -> Result<(), PyenvError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let metadata = fs::metadata(path).map_err(io_error)?;
        let mut permissions = metadata.permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).map_err(io_error)?;
    }

    #[cfg(not(unix))]
    {
        let _ = path;
    }

    Ok(())
}

fn sh_single_quote(value: &str) -> String {
    value.replace('\'', "'\\''")
}

fn io_error(error: std::io::Error) -> PyenvError {
    PyenvError::Io(format!("enchi: {error}"))
}
