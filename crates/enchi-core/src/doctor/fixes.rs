// ./crates/enchi-core/src/doctor/fixes.rs
//! Automated and manual doctor fix planning for shell, PATH, and source-build issues.

use std::collections::HashMap;
use std::env;

use crate::context::AppContext;
use crate::error::EnchiError;
use crate::install::{Leftover, discard_interrupted, install_runtime_plan, interrupted};
use crate::preflight::{BREW_PACKAGES, install_build_packages, missing_build_packages};
use crate::runtime::search_path_entries;
use crate::shim::rehash_shims;
use crate::version::resolve_selected_versions;

use super::helpers::{
    is_termux_environment, path_contains, path_ext_for_platform, shell_init_hint,
    user_shell_profiles_configured,
};
use super::types::{DoctorFix, DoctorFixOutcome, DoctorOptions};

const BUILD_PACKAGES_FIX: &str = "source-build-packages";

fn fix_text(id: &str) -> String {
    crate::lookup_i18n(id)
}

fn fix_text_arg(id: &str, key: &str, value: impl ToString) -> String {
    let mut args = HashMap::new();
    args.insert(key.to_string(), value.to_string());
    crate::lookup_i18n_args(id, &args)
}

pub fn doctor_fix_plan(ctx: &AppContext) -> Vec<DoctorFix> {
    doctor_fix_plan_with_options(ctx, DoctorOptions::default())
}

pub fn doctor_fix_plan_with_options(ctx: &AppContext, options: DoctorOptions) -> Vec<DoctorFix> {
    let mut fixes = Vec::new();
    let platform = env::consts::OS;

    if !ctx.root.exists()
        || !ctx.versions_dir().is_dir()
        || !ctx.shims_dir().is_dir()
        || !ctx.cache_dir().is_dir()
    {
        fixes.push(DoctorFix {
            key: "ensure-managed-layout".to_string(),
            automated: true,
            description: fix_text_arg("doctor-fix-ensure-layout", "path", ctx.root.display()),
            command_hint: None,
        });
    }

    fixes.push(DoctorFix {
        key: "rehash-shims".to_string(),
        automated: true,
        description: fix_text_arg("doctor-fix-rehash", "path", ctx.shims_dir().display()),
        command_hint: Some("Equivalent to `enchi rehash`".to_string()),
    });

    let skip_process_path = options.desktop_session
        && options
            .profiles_configured
            .unwrap_or_else(user_shell_profiles_configured);

    if !skip_process_path && !path_contains(ctx.path_env.as_ref(), &ctx.shims_dir()) {
        fixes.push(DoctorFix {
            key: "path-shims-manual".to_string(),
            automated: false,
            description: fix_text_arg("doctor-fix-path-shims", "path", ctx.shims_dir().display()),
            command_hint: Some(shell_init_hint(ctx, platform)),
        });
    }

    if !skip_process_path && !path_contains(ctx.path_env.as_ref(), &ctx.bin_dir()) {
        fixes.push(DoctorFix {
            key: "path-bin-manual".to_string(),
            automated: false,
            description: fix_text("doctor-fix-path-bin"),
            command_hint: Some(match platform {
                "windows" => "Re-run the Windows installer or prepend ENCHI_ROOT\\bin to your User PATH".to_string(),
                _ => "Install Enchi with the web installer or add $ENCHI_ROOT/bin in your shell profile before evaluating `enchi init`".to_string(),
            }),
        });
    }

    fixes.extend(selection_manual_fixes(ctx));
    fixes.extend(interrupted_install_fixes(ctx));

    if platform == "windows" {
        let alias_path = super::helpers::store_alias_path_env(ctx, options.desktop_session);
        if super::helpers::windows_store_alias_needs_fix_in(ctx, alias_path.as_deref()) {
            fixes.push(DoctorFix {
                key: "windows-store-alias-stubs".to_string(),
                automated: true,
                description: fix_text("doctor-fix-store-alias"),
                command_hint: Some(
                    r#"Remove-Item -LiteralPath @("$env:LOCALAPPDATA\Microsoft\WindowsApps\python.exe","$env:LOCALAPPDATA\Microsoft\WindowsApps\python3.exe") -Force -ErrorAction SilentlyContinue"#
                        .to_string(),
                ),
            });
        }

        if !crate::plugin::powershell_7_available(ctx) {
            let winget_available = crate::executable::find_system_command(ctx, "winget").is_some();
            fixes.push(DoctorFix {
                key: "install-powershell-7".to_string(),
                automated: winget_available,
                description: fix_text("doctor-fix-pwsh7"),
                command_hint: Some(
                    "winget install --id Microsoft.PowerShell --accept-package-agreements --accept-source-agreements"
                        .to_string(),
                ),
            });
        }
    } else {
        fixes.extend(build_package_fixes(ctx, platform));
    }

    fixes
}

/// Everything a Python build still needs, installed by one command per system.
fn build_package_fixes(ctx: &AppContext, platform: &str) -> Vec<DoctorFix> {
    if platform == "macos" {
        return macos_toolchain_fixes();
    }
    let Some(missing) = missing_build_packages() else {
        return non_windows_manual_dependency_fixes(ctx, platform);
    };
    let key = match (is_termux_environment(), missing.can_install) {
        (true, _) => "termux-compile-deps".to_string(),
        (false, true) => BUILD_PACKAGES_FIX.to_string(),
        (false, false) => format!("{platform}-source-build-deps-manual"),
    };
    vec![DoctorFix {
        key,
        automated: missing.can_install,
        description: fix_text_arg(
            if is_termux_environment() {
                "doctor-fix-termux-deps"
            } else {
                "doctor-fix-build-packages"
            },
            "packages",
            missing.all(),
        ),
        command_hint: missing.command,
    }]
}

fn macos_toolchain_fixes() -> Vec<DoctorFix> {
    use crate::preflight::inspect_macos_toolchain;

    let state = inspect_macos_toolchain();
    let mut fixes = Vec::new();
    if !state.clt_ok {
        fixes.push(DoctorFix {
            key: "macos-xcode-clt".to_string(),
            automated: true,
            description: fix_text("doctor-fix-xcode-clt"),
            command_hint: Some(
                "Prefer automated `softwareupdate` CLT install; falls back to `xcode-select --install` (may show a system dialog). Full Xcode.app still requires the App Store.".to_string(),
            ),
        });
    }
    if state.openssl_prefix.is_none() {
        fixes.push(DoctorFix {
            key: "macos-openssl-brew".to_string(),
            automated: true,
            description: fix_text("doctor-fix-openssl-brew"),
            command_hint: Some(if state.brew_available {
                format!("brew install {}", BREW_PACKAGES.join(" "))
            } else {
                format!(
                    "Install Homebrew from https://brew.sh then run: brew install {}",
                    BREW_PACKAGES.join(" ")
                )
            }),
        });
    }
    fixes
}

pub fn apply_doctor_fixes(ctx: &AppContext) -> Result<DoctorFixOutcome, EnchiError> {
    apply_doctor_fixes_with_options(ctx, DoctorOptions::default())
}

pub fn apply_doctor_fixes_with_options(
    ctx: &AppContext,
    options: DoctorOptions,
) -> Result<DoctorFixOutcome, EnchiError> {
    let plan = doctor_fix_plan_with_options(ctx, options);
    let has_package_fix = plan.iter().any(|f| {
        matches!(
            f.key.as_str(),
            BUILD_PACKAGES_FIX | "termux-compile-deps" | "macos-xcode-clt" | "macos-openssl-brew"
        )
    });
    let has_powershell_7_fix = plan
        .iter()
        .any(|f| f.key == "install-powershell-7" && f.automated);
    let has_windows_store_alias_fix = plan
        .iter()
        .any(|f| f.key == "windows-store-alias-stubs" && f.automated);
    let manual = plan
        .into_iter()
        .filter(|item| !item.automated)
        .collect::<Vec<_>>();
    let mut applied = Vec::new();

    if has_powershell_7_fix {
        let message = install_powershell_7()?;
        applied.push(message);
    }

    for path in [
        ctx.root.clone(),
        ctx.root.join("bin"),
        ctx.shims_dir(),
        ctx.versions_dir(),
        ctx.cache_dir(),
    ] {
        if !path.exists() {
            std::fs::create_dir_all(&path).map_err(|error| {
                EnchiError::Io(format!(
                    "enchi: failed to create {}: {error}",
                    path.display()
                ))
            })?;
        }
    }
    applied.push(format!(
        "Ensured the managed directory layout exists under {}",
        ctx.root.display()
    ));

    if has_windows_store_alias_fix {
        match super::helpers::remove_windows_store_python_alias_stubs(ctx) {
            Ok(removed) if removed.is_empty() => applied.push(format!(
                "No Microsoft Store python.exe / python3.exe stubs were present to remove. {}",
                fix_text("doctor-fix-store-alias-settings")
            )),
            Ok(removed) => applied.push(format!(
                "Removed Store python alias stub(s): {}. {}",
                removed
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                fix_text("doctor-fix-store-alias-settings")
            )),
            Err(error) => applied.push(format!(
                "Could not remove Store python alias stubs ({error}). {}",
                fix_text("doctor-fix-store-alias-settings")
            )),
        }
    }

    applied.extend(repair_interrupted_installs(ctx));
    applied.push(rehash_shims(ctx)?.describe());

    // Last, so that a cancelled password prompt does not cost the repairs above.
    if has_package_fix {
        let required = missing_build_packages().is_some_and(|rest| !rest.essential.is_empty());
        match install_build_packages() {
            Ok(message) => applied.push(message),
            Err(error) if required => {
                return Err(EnchiError::Io(format!(
                    "enchi: could not install the packages Python needs: {error}"
                )));
            }
            Err(error) => applied.push(format!(
                "Could not install the recommended packages ({error}); Python still builds without them"
            )),
        }
    }

    Ok(DoctorFixOutcome { applied, manual })
}

pub fn install_powershell_7() -> Result<String, EnchiError> {
    if cfg!(not(windows)) {
        return Err(EnchiError::Io(
            "enchi: winget PowerShell 7 install is only available on Windows".to_string(),
        ));
    }

    let output = std::process::Command::new("winget")
        .args([
            "install",
            "--id",
            "Microsoft.PowerShell",
            "-e",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ])
        .output()
        .map_err(|error| {
            EnchiError::Io(format!(
                "enchi: winget is required to install PowerShell 7: {error}"
            ))
        })?;
    if output.status.success() {
        Ok("Installed PowerShell 7 (pwsh) via winget (Microsoft.PowerShell). Restart the terminal to refresh PATH.".to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(EnchiError::Io(format!(
            "enchi: winget failed to install PowerShell 7 (exit {}): {stderr}",
            output.status
        )))
    }
}

fn non_windows_manual_dependency_fixes(ctx: &AppContext, platform: &str) -> Vec<DoctorFix> {
    let directories = ctx
        .path_env
        .as_ref()
        .map(env::split_paths)
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let missing_shell =
        search_path_entries(&directories, "sh", path_ext_for_platform(ctx, platform)).is_none()
            && search_path_entries(&directories, "bash", path_ext_for_platform(ctx, platform))
                .is_none();
    let missing_make =
        search_path_entries(&directories, "make", path_ext_for_platform(ctx, platform)).is_none()
            && search_path_entries(&directories, "gmake", path_ext_for_platform(ctx, platform))
                .is_none();
    let missing_compiler =
        search_path_entries(&directories, "cc", path_ext_for_platform(ctx, platform)).is_none()
            && search_path_entries(&directories, "clang", path_ext_for_platform(ctx, platform))
                .is_none()
            && search_path_entries(&directories, "gcc", path_ext_for_platform(ctx, platform))
                .is_none();

    if !(missing_shell || missing_make || missing_compiler) {
        return Vec::new();
    }

    let command_hint = "Install a POSIX shell, make, a C compiler, and development headers for OpenSSL, zlib and libffi".to_string();

    vec![DoctorFix {
        key: format!("{platform}-source-build-deps-manual"),
        automated: false,
        description: fix_text_arg("doctor-fix-source-deps", "platform", platform),
        command_hint: Some(command_hint),
    }]
}

fn interrupted_install_fixes(ctx: &AppContext) -> Vec<DoctorFix> {
    let (unsure, repairable): (Vec<_>, Vec<_>) = interrupted(&ctx.versions_dir())
        .into_iter()
        .partition(|(_, leftover)| *leftover == Leftover::Unsure);
    let mut fixes = Vec::new();
    if !repairable.is_empty() {
        let versions = repairable
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
            .join(", ");
        fixes.push(DoctorFix {
            key: "interrupted-installs".to_string(),
            automated: true,
            description: fix_text_arg("doctor-fix-interrupted-installs", "versions", versions),
            command_hint: None,
        });
    }
    fixes.extend(unsure.into_iter().map(|(name, _)| DoctorFix {
        key: format!("unsure-install-{name}"),
        automated: false,
        description: fix_text_arg("doctor-fix-unsure-install", "versions", &name),
        command_hint: Some(format!("enchi install --force {name}")),
    }));
    fixes
}

/// Remove what cannot be finished, then finish the rest. A failure is reported, not fatal.
fn repair_interrupted_installs(ctx: &AppContext) -> Vec<String> {
    let versions_dir = ctx.versions_dir();
    let mut applied = discard_interrupted(&versions_dir)
        .into_iter()
        .map(|name| format!("Removed what an interrupted install of {name} left behind"))
        .collect::<Vec<_>>();
    for (name, leftover) in interrupted(&versions_dir) {
        let Leftover::Finishable(plan) = leftover else {
            continue;
        };
        applied.push(match install_runtime_plan(ctx, &plan, false) {
            Ok(_) => format!("Finished the interrupted install of {name}"),
            Err(error) => format!("Could not finish installing {name}: {error}"),
        });
    }
    applied
}

fn selection_manual_fixes(ctx: &AppContext) -> Vec<DoctorFix> {
    let selected = resolve_selected_versions(ctx, false);
    selected
        .missing
        .into_iter()
        .filter(|value| value.contains("/envs/") || value.contains("\\envs\\"))
        .map(|value| DoctorFix {
            key: format!("missing-managed-venv-{value}"),
            automated: false,
            description: fix_text_arg("doctor-fix-missing-venv", "value", &value),
            command_hint: Some(format!(
                "Use `enchi venv list`, `enchi venv info {value}`, or update `.python-version` with `enchi venv use <name>`"
            )),
        })
        .collect()
}
