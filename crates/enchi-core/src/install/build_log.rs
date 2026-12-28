// ./crates/enchi-core/src/install/build_log.rs
//! The log of a runtime build, and what to show of it when a step fails.
//!
//! Compiler output is far too long to print, and the line that explains a failure is rarely near
//! the start of it. The whole output goes to a file; the error names the lines that matter.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::error::EnchiError;

/// Lines from `configure`, `make` or a compiler that say what went wrong.
const PROBLEM_MARKERS: &[&str] = &[
    "[ERROR]",
    "error:",
    "Error:",
    "*** [",
    "undefined symbol",
    "failed to import",
    "cannot stat",
];
const MAX_LINES: usize = 8;
const MAX_LINE_BYTES: usize = 300;

pub(super) struct BuildLog {
    path: PathBuf,
}

impl BuildLog {
    /// Starts an empty `build-<version>.log`. A log that cannot be written never stops a build.
    pub fn create(log_dir: &Path, version: &str) -> Self {
        let path = log_dir.join(format!("build-{version}.log"));
        let _ = fs::create_dir_all(log_dir).and_then(|()| fs::write(&path, b""));
        Self { path }
    }

    /// Runs one build step, keeping everything it printed.
    pub fn run(&self, mut command: Command, description: &str) -> Result<Output, EnchiError> {
        let output = command
            .output()
            .map_err(|error| EnchiError::Io(format!("enchi: failed to {description}: {error}")))?;
        self.append(description, &output);
        if output.status.success() {
            return Ok(output);
        }

        let mut message = format!(
            "enchi: failed to {description} with exit code {}",
            output.status.code().unwrap_or(1)
        );
        for line in failure_excerpt(&output.stdout, &output.stderr) {
            message.push_str("\n  ");
            message.push_str(&line);
        }
        message.push_str(&self.pointer());
        Err(EnchiError::Io(message))
    }

    /// The last line of an error message, naming the log when there is one.
    pub fn pointer(&self) -> String {
        if fs::metadata(&self.path).is_ok_and(|metadata| metadata.len() > 0) {
            format!("\nfull log: {}", self.path.display())
        } else {
            String::new()
        }
    }

    fn append(&self, description: &str, output: &Output) {
        let Ok(mut file) = OpenOptions::new().append(true).open(&self.path) else {
            return;
        };
        let _ = writeln!(file, "==> {description}")
            .and_then(|()| file.write_all(&output.stdout))
            .and_then(|()| file.write_all(&output.stderr));
    }
}

/// The lines that name the problem, or the end of the output when none do.
pub(super) fn failure_excerpt(stdout: &[u8], stderr: &[u8]) -> Vec<String> {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);

    let mut lines: Vec<String> = Vec::new();
    for line in stderr.lines().chain(stdout.lines()) {
        if PROBLEM_MARKERS.iter().any(|marker| line.contains(marker)) {
            let line = shorten(line.trim());
            if !lines.contains(&line) {
                lines.push(line);
                if lines.len() == MAX_LINES {
                    break;
                }
            }
        }
    }

    if lines.is_empty() {
        let text = if stderr.trim().is_empty() {
            &stdout
        } else {
            &stderr
        };
        lines = text
            .lines()
            .rev()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(MAX_LINES)
            .map(shorten)
            .collect();
        lines.reverse();
    }
    lines
}

/// Why CPython's own module check says `ssl` is unusable, or `None` when it is fine.
///
/// `make` still succeeds in that case. It deletes a module that does not import, so
/// `make install` then fails on a missing file, and one that was never configured is
/// silently left out.
pub(super) fn ssl_module_problem(stdout: &[u8], stderr: &[u8]) -> Option<String> {
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(stderr),
        String::from_utf8_lossy(stdout)
    );
    if !text.contains("Could not build the ssl module!") {
        return None;
    }
    Some(
        text.lines()
            .find(|line| line.contains("_ssl failed to import"))
            .map(|line| shorten(line.trim()))
            .unwrap_or_else(|| "its `ssl` module was not built".to_string()),
    )
}

fn shorten(line: &str) -> String {
    if line.len() <= MAX_LINE_BYTES {
        return line.to_string();
    }
    // The end of a long line holds the reason (a path comes first, the symbol last).
    let mut start = line.len() - MAX_LINE_BYTES;
    while !line.is_char_boundary(start) {
        start += 1;
    }
    format!("...{}", &line[start..])
}
