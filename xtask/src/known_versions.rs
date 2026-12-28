// ./xtask/src/known_versions.rs
//! `cargo xtask sync-known-versions`: add newly published versions to the embedded offline seed.
//!
//! The seed (`crates/enchi-core/data/known_versions.txt`) is only the fallback used when
//! python.org cannot be reached. Enchi discovers releases from <https://www.python.org/ftp/python/>
//! and the PyPy manifest at run time and records them under its root, so that record is the source.

use std::env;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Args;

use crate::repo_root;

#[derive(Args)]
pub struct SyncArgs {
    /// A version list to merge (default: `cache/metadata/known_versions.txt` in your Enchi root).
    #[arg(long)]
    from: Option<PathBuf>,
}

/// CPython and PyPy names only (what Enchi installs), sorted, unique, newline-terminated.
pub fn render<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut names: Vec<&str> = names
        .into_iter()
        .map(str::trim)
        .filter(|name| name.starts_with(|ch: char| ch.is_ascii_digit()) || name.starts_with("pypy"))
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut text = names.join("\n");
    text.push('\n');
    text
}

fn default_source() -> Result<PathBuf> {
    let root = env::var_os("ENCHI_ROOT").map(PathBuf::from).or_else(|| {
        env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(".enchi"))
    });
    Ok(root
        .context("set ENCHI_ROOT or pass --from")?
        .join("cache")
        .join("metadata")
        .join("known_versions.txt"))
}

pub fn run(args: &SyncArgs) -> Result<()> {
    let source = match &args.from {
        Some(path) => path.clone(),
        None => default_source()?,
    };
    let output = repo_root()
        .join("crates")
        .join("enchi-core")
        .join("data")
        .join("known_versions.txt");
    let found =
        fs::read_to_string(&source).with_context(|| format!("reading {}", source.display()))?;
    let seed =
        fs::read_to_string(&output).with_context(|| format!("reading {}", output.display()))?;
    let merged = render(seed.lines().chain(found.lines()));
    fs::write(&output, &merged).with_context(|| format!("writing {}", output.display()))?;
    println!(
        "Wrote {} version names to {}",
        merged.lines().count(),
        output.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_sorted_unique_and_keeps_only_what_enchi_installs() {
        let text = render([
            "3.9.1",
            "3.10.0",
            "3.9.1",
            "anaconda3-5.0",
            "pypy3.10-7.3.15",
            "",
        ]);
        assert_eq!(text, "3.10.0\n3.9.1\npypy3.10-7.3.15\n");
    }
}
