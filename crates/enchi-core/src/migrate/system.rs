// ./crates/enchi-core/src/migrate/system.rs
//! The real [`Backend`]: installs runtimes, rebuilds venvs and rewires the shell for real.

use std::path::{Path, PathBuf};

use super::engine::Backend;
use crate::catalog::version_names_equal;
use crate::config::load_config;
use crate::context::AppContext;
use crate::install::{install_runtime_plan_with_progress, resolve_install_plan};
use crate::installer::{SelfInstallOptions, run_self_install};
use crate::venv::{
    RebuildMode, VenvPackages, carry_packages_into, inspect_venv_packages, rebuild_venv_in_root,
};

pub struct SystemBackend {
    template: AppContext,
    /// Directory holding the programs to install (the running executable's directory).
    source_dir: Option<PathBuf>,
}

impl SystemBackend {
    pub fn new(template: &AppContext, source_dir: Option<PathBuf>) -> Self {
        Self {
            template: template.clone(),
            source_dir,
        }
    }

    /// A context that works on `root` instead of the current one.
    fn context_for(&self, root: &Path) -> AppContext {
        let mut ctx = self.template.clone();
        ctx.root = root.to_path_buf();
        ctx.config = load_config(root).unwrap_or_default();
        ctx.env_version = None;
        let installed = root
            .join("bin")
            .join(crate::installer::executable_file_name("enchi"));
        if installed.is_file() {
            ctx.exe_path = installed;
        }
        ctx
    }

    fn install_options(
        &self,
        root: &Path,
        profile: bool,
        source: Option<&Path>,
    ) -> SelfInstallOptions {
        let mut options = SelfInstallOptions::new(root);
        options.source_dir = source
            .map(Path::to_path_buf)
            .or_else(|| self.source_dir.clone());
        options.update_shell_profile = profile;
        options.refresh_shims = profile;
        options.add_to_user_path = profile;
        options.force = true;
        options.yes = true;
        options.offer_migration = false;
        options
    }
}

impl Backend for SystemBackend {
    fn inspect_venv(&self, python: &Path) -> Result<VenvPackages, String> {
        inspect_venv_packages(python)
    }

    fn install_enchi(&mut self, to: &Path, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
        let options = self.install_options(to, false, None);
        run_self_install(&options, &mut |line| progress(line)).map(|_| ())
    }

    fn install_runtime(
        &mut self,
        to: &Path,
        name: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        // The library entry points, not `cmd_install`: that one prints its progress straight to
        // stdout, which would mix into `enchi migrate --json`.
        let ctx = self.context_for(to);
        let plan = resolve_install_plan(&ctx, name).map_err(|error| error.to_string())?;
        same_release(name, &plan.resolved_version)?;
        install_runtime_plan_with_progress(
            &ctx,
            &plan,
            false,
            Some(&mut |step: &str| progress(&format!("  {step}"))),
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    fn rebuild_venv(
        &mut self,
        python: &Path,
        to: &Path,
        runtime: &str,
        name: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<String, String> {
        let ctx = self.context_for(to);
        let rebuilt = rebuild_venv_in_root(python, runtime, name, &ctx)?;
        let how = match rebuilt.mode {
            RebuildMode::Exact => "exact versions",
            RebuildMode::Compatible => "lower-bound versions (exact ones were not available)",
        };
        let message = format!("{} packages restored with {how}", rebuilt.packages);
        progress(&format!("  {message}"));
        Ok(message)
    }

    fn carry_packages(
        &mut self,
        python: &Path,
        to: &Path,
        name: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        let ctx = self.context_for(to);
        let carried = carry_packages_into(&ctx, python, name)?;
        if carried.packages > 0 {
            progress(&format!("  {} added packages copied", carried.packages));
        }
        Ok(())
    }

    fn rehash(&mut self, to: &Path, _progress: &mut dyn FnMut(&str)) -> Result<(), String> {
        let ctx = self.context_for(to);
        crate::shim::rehash_shims(&ctx)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn rewire(&mut self, root: &Path, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
        // Reinstall from the directory the programs came from; the root's own `bin` is the target.
        let options = self.install_options(root, true, None);
        run_self_install(&options, &mut |line| progress(line)).map(|_| ())
    }
}

/// Migrating reinstalls exactly what was there. A request for a short name installs the
/// newest release under it, which is not that: pyenv's `2.7` directory holds 2.7.0.
fn same_release(name: &str, resolved: &str) -> Result<(), String> {
    if version_names_equal(name, resolved) {
        return Ok(());
    }
    Err(format!(
        "`{name}` would now install {resolved}, a different release, so it was not replaced; install the one you want with `enchi install`"
    ))
}

#[cfg(test)]
mod tests {
    use super::same_release;

    #[test]
    fn migrate_only_reinstalls_the_release_it_found() {
        same_release("3.14.10", "3.14.10").expect("same");
        same_release("3.14.0rc1", "3.14.0-rc1").expect("same release, NuGet spelling");
        let error = same_release("2.7", "2.7.18").expect_err("a newer patch");
        assert!(error.contains("2.7.18"), "{error}");
    }
}
