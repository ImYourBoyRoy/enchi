// ./crates/enchi-core/src/test_support.rs
//! Test helpers that need a real Python: runtimes that are virtual environments, and wheels built
//! by hand so packages install offline.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::AppConfig;
use crate::context::AppContext;

/// A Python able to create virtual environments with pip, or `None` (the test then skips).
pub(crate) fn python3() -> Option<PathBuf> {
    ["python3", "python"].into_iter().find_map(|name| {
        let ok = Command::new(name)
            .args(["-c", "import venv, ensurepip"])
            .output()
            .ok()?
            .status
            .success();
        ok.then(|| PathBuf::from(name))
    })
}

pub(crate) fn context(root: &Path) -> AppContext {
    fs::create_dir_all(root.join("versions")).unwrap();
    AppContext {
        root: root.to_path_buf(),
        dir: root.to_path_buf(),
        exe_path: PathBuf::from("enchi"),
        env_version: None,
        env_shell: None,
        path_env: None,
        path_ext: None,
        config: AppConfig::default(),
    }
}

/// Write `<name>-<version>-py3-none-any.whl` into `dir`.
pub(crate) fn write_wheel(dir: &Path, name: &str, version: &str) {
    fs::create_dir_all(dir).unwrap();
    let module = name.replace('-', "_");
    let dist_info = format!("{module}-{version}.dist-info");
    let file = fs::File::create(dir.join(format!("{module}-{version}-py3-none-any.whl"))).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for (path, text) in [
        (format!("{module}/__init__.py"), "VALUE = 1\n".to_string()),
        (
            format!("{dist_info}/METADATA"),
            format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n"),
        ),
        (
            format!("{dist_info}/WHEEL"),
            "Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n"
                .to_string(),
        ),
        (format!("{dist_info}/RECORD"), String::new()),
    ] {
        zip.start_file(path, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// Make `versions/<name>` of `ctx` a real runtime: a virtual environment whose pip reads only the
/// wheels in `wheels`. Returns its interpreter, or `None` when no Python can do that here.
pub(crate) fn real_runtime(ctx: &AppContext, name: &str, wheels: &Path) -> Option<PathBuf> {
    let python = python3()?;
    let prefix = ctx.versions_dir().join(name);
    let status = Command::new(python)
        .arg("-m")
        .arg("venv")
        .arg(&prefix)
        .output()
        .ok()?
        .status;
    if !status.success() {
        return None;
    }
    let config = format!(
        "[global]\nno-index = true\nfind-links = {}\n",
        wheels.display()
    );
    fs::write(prefix.join("pip.conf"), &config).ok()?;
    fs::write(prefix.join("pip.ini"), &config).ok()?;
    let interpreter = ["bin/python", "Scripts/python.exe"]
        .iter()
        .map(|relative| prefix.join(relative))
        .find(|path| path.exists())?;
    Some(interpreter)
}

/// `pip install <spec>` with the interpreter.
pub(crate) fn pip_install(python: &Path, spec: &str) {
    let output = Command::new(python)
        .args(["-m", "pip", "install", "-q", spec])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "pip install {spec}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The `pip freeze` lines of the interpreter's environment, sorted.
pub(crate) fn freeze(python: &Path) -> Vec<String> {
    let output = Command::new(python)
        .args(["-m", "pip", "freeze"])
        .output()
        .unwrap();
    let mut lines: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    lines.sort();
    lines
}
