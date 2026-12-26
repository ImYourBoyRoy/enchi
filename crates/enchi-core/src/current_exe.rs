// ./crates/enchi-core/src/current_exe.rs
//! The path of the running program, also when Android's linker started it.
//!
//! Termux builds that target Android 10 or newer (the Google Play one does) may not execute files
//! in the app's data directory. Their `termux-exec` library runs `/system/bin/linker64 <program>`
//! instead, so `/proc/self/exe`, and with it `std::env::current_exe`, names the linker. Shims and
//! `self-install` would then point at the linker rather than at Enchi.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// Set by `termux-exec` to the program it asked the linker to run.
const TERMUX_EXE_VAR: &str = "TERMUX_EXEC__PROC_SELF_EXE";

/// Like `std::env::current_exe`, but never the Android linker.
pub fn current_exe() -> io::Result<PathBuf> {
    let reported = std::env::current_exe()?;
    if !is_android_linker(&reported) {
        return Ok(reported);
    }
    behind_linker([std::env::var_os(TERMUX_EXE_VAR), std::env::args_os().next()]).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "started through Android's linker, which hides the program's path",
        )
    })
}

fn is_android_linker(path: &Path) -> bool {
    (path.starts_with("/system") || path.starts_with("/apex"))
        && path
            .file_name()
            .is_some_and(|name| name == "linker64" || name == "linker")
}

/// The first candidate that is an absolute path to an existing file.
fn behind_linker(candidates: [Option<OsString>; 2]) -> Option<PathBuf> {
    candidates
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .find(|path| path.is_absolute() && path.is_file() && !is_android_linker(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_android_linker_is_replaced() {
        assert!(is_android_linker(Path::new("/system/bin/linker64")));
        assert!(is_android_linker(Path::new(
            "/apex/com.android.runtime/bin/linker64"
        )));
        assert!(!is_android_linker(Path::new("/home/me/bin/linker64")));
        assert!(!is_android_linker(Path::new("/system/bin/sh")));
    }

    #[test]
    fn the_real_program_comes_from_termux_exec_or_argv0() {
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("enchi");
        std::fs::write(&program, "").unwrap();
        let real = Some(program.clone().into_os_string());

        assert_eq!(behind_linker([real.clone(), None]), Some(program.clone()));
        assert_eq!(behind_linker([None, real.clone()]), Some(program.clone()));
        // A stale or relative value is passed over.
        assert_eq!(
            behind_linker([Some("/gone/enchi".into()), real]),
            Some(program)
        );
        assert_eq!(behind_linker([Some("enchi".into()), None]), None);
    }
}
