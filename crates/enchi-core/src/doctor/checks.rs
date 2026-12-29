// ./crates/enchi-core/src/doctor/checks.rs
//! Doctor check collection for PATH health, selection health, and platform prerequisites.

use std::env;
use std::path::{Path, PathBuf};

use crate::context::AppContext;
use crate::executable::find_system_python_command;
use crate::install::interrupted;
use crate::migrate::Machine;
use crate::runtime::search_path_entries;
use crate::version::{SelectedVersions, resolve_selected_versions};

use super::helpers::{
    find_windows_store_python_alias_in, path_contains, path_ext_for_platform, paths_equal,
    store_alias_path_env, windows_store_alias_precedes_shims_in,
};
use super::types::{DoctorCheck, DoctorOptions, DoctorStatus};

fn i18n(id: &str) -> String {
    crate::i18n::lookup(id)
}

fn interrupted_install_check(versions_dir: &Path) -> Option<DoctorCheck> {
    let versions = interrupted(versions_dir)
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    (!versions.is_empty()).then(|| DoctorCheck {
        name: "interrupted-installs".to_string(),
        status: DoctorStatus::Warn,
        detail: i18n_args(
            "doctor-interrupted-installs",
            &[("versions", versions.join(", "))],
        ),
    })
}

fn i18n_args(id: &str, pairs: &[(&str, String)]) -> String {
    let mut args = std::collections::HashMap::new();
    for (key, value) in pairs {
        args.insert((*key).to_string(), value.clone());
    }
    crate::i18n::lookup_with_args(id, &args)
}

pub fn collect_checks(ctx: &AppContext) -> Vec<DoctorCheck> {
    collect_checks_with_options(ctx, DoctorOptions::default())
}

pub fn collect_checks_with_options(ctx: &AppContext, options: DoctorOptions) -> Vec<DoctorCheck> {
    collect_checks_for_platform(ctx, env::consts::OS, options)
}

pub(super) fn collect_checks_for_platform(
    ctx: &AppContext,
    platform: &str,
    options: DoctorOptions,
) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();
    let exe_dir = ctx.bin_dir();
    let shims_dir = ctx.shims_dir();
    let versions_dir = ctx.versions_dir();
    let desktop_profiles_ok = options.desktop_session
        && options
            .profiles_configured
            .unwrap_or_else(super::helpers::user_shell_profiles_configured);

    checks.push(DoctorCheck {
        name: "root-directory".to_string(),
        status: if ctx.root.exists() {
            DoctorStatus::Ok
        } else {
            DoctorStatus::Warn
        },
        detail: path_detail(
            ctx.root.exists(),
            "doctor-root-ok",
            "doctor-root-missing",
            &ctx.root,
        ),
    });

    checks.push(path_membership_check(
        "bin-on-path",
        path_contains(ctx.path_env.as_ref(), &exe_dir),
        desktop_profiles_ok,
        &exe_dir,
        "doctor-bin-on-path",
        "doctor-bin-on-path-desktop",
    ));

    checks.push(path_membership_check(
        "shims-on-path",
        path_contains(ctx.path_env.as_ref(), &shims_dir),
        desktop_profiles_ok,
        &shims_dir,
        "doctor-shims-on-path",
        "doctor-shims-on-path-desktop",
    ));

    checks.push(DoctorCheck {
        name: "versions-directory".to_string(),
        status: if versions_dir.is_dir() {
            DoctorStatus::Ok
        } else {
            DoctorStatus::Info
        },
        detail: {
            let mut args = std::collections::HashMap::new();
            args.insert("path".to_string(), versions_dir.display().to_string());
            crate::i18n::lookup_with_args("doctor-versions-dir", &args)
        },
    });

    let selected = resolve_selected_versions(ctx, false);
    let selected_detail = if selected.versions.is_empty() {
        i18n("doctor-no-selected-versions")
    } else {
        i18n_args(
            "doctor-selected-versions",
            &[
                ("versions", selected.versions.join(" ")),
                ("origin", selected.origin.to_string()),
            ],
        )
    };
    checks.push(DoctorCheck {
        name: "selected-version".to_string(),
        status: if selected.missing.is_empty() {
            DoctorStatus::Info
        } else {
            DoctorStatus::Warn
        },
        detail: selected_detail,
    });

    checks.extend(migrate_checks(
        ctx,
        crate::migrate::default_new_root().as_deref(),
        &Machine::current(),
    ));

    if platform == "windows" {
        checks.extend(pyenv_win_conflict_checks(ctx));
        checks.push(windows_store_alias_check(ctx, options.desktop_session));
        checks.push(windows_powershell_7_check(ctx));
    } else {
        checks.extend(non_windows_source_build_checks(ctx, platform));
        checks.extend(termux_compile_environment_checks());
        if platform == "macos" {
            checks.extend(macos_toolchain_checks());
        }
        if platform == "android" || super::helpers::is_termux_environment() {
            checks.extend(android_termux_readiness_checks());
        }
    }

    checks.extend(selected_env_checks(&selected));
    checks.extend(interrupted_install_check(&versions_dir));
    checks.push(shim_launcher_integrity_check(ctx));
    checks.push(functional_shim_check(ctx, &selected));
    checks.push(plugin_path_search_check(ctx));
    checks.extend(set_aside_check(ctx));

    checks
}

/// Copies that a forced reinstall set aside and, being cut off, never removed or restored.
fn set_aside_check(ctx: &AppContext) -> Option<DoctorCheck> {
    let folders = |dir: PathBuf| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
    };
    let parked: Vec<String> = std::iter::once(ctx.versions_dir())
        .chain(folders(crate::venv_paths::managed_venvs_root(ctx)))
        .flat_map(folders)
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(".replaced-"))
        })
        .map(|path| path.display().to_string())
        .collect();
    (!parked.is_empty()).then(|| DoctorCheck {
        name: "set-aside-copies".to_string(),
        status: DoctorStatus::Warn,
        detail: crate::i18n::lookup_with_args(
            "doctor-set-aside-copies",
            &std::collections::HashMap::from([("paths".to_string(), parked.join(", "))]),
        ),
    })
}

fn macos_toolchain_checks() -> Vec<DoctorCheck> {
    use crate::preflight::inspect_macos_toolchain;

    let state = inspect_macos_toolchain();
    vec![
        DoctorCheck {
            name: "macos-xcode-clt".to_string(),
            status: if state.clt_ok {
                DoctorStatus::Ok
            } else {
                DoctorStatus::Warn
            },
            detail: state.clt_detail,
        },
        DoctorCheck {
            name: "macos-openssl".to_string(),
            status: if state.openssl_prefix.is_some() {
                DoctorStatus::Ok
            } else {
                DoctorStatus::Warn
            },
            detail: state.openssl_detail,
        },
    ]
}

fn android_termux_readiness_checks() -> Vec<DoctorCheck> {
    use crate::preflight::inspect_android_toolchain;

    let state = inspect_android_toolchain();
    vec![
        DoctorCheck {
            name: "android-termux-prefix".to_string(),
            status: if state.prefix.is_some() {
                DoctorStatus::Ok
            } else {
                DoctorStatus::Warn
            },
            detail: state
                .prefix
                .as_ref()
                .map(|path| format!("Termux PREFIX at {}", path.display()))
                .unwrap_or_else(|| state.detail.clone()),
        },
        DoctorCheck {
            name: "android-source-build-readiness".to_string(),
            status: if state.ready {
                DoctorStatus::Ok
            } else {
                DoctorStatus::Warn
            },
            detail: state.detail,
        },
    ]
}

fn termux_compile_environment_checks() -> Vec<DoctorCheck> {
    use crate::preflight::{
        RequirementKind, TERMUX_REQUIREMENTS, is_termux_environment, resolve_termux_prefix,
    };

    if !is_termux_environment() {
        return Vec::new();
    }
    let Some(prefix) = resolve_termux_prefix() else {
        return Vec::new();
    };
    TERMUX_REQUIREMENTS
        .iter()
        .map(|requirement| {
            let found = requirement.is_met(&prefix);
            let detail = match (requirement.kind, found) {
                (RequirementKind::Tool, true) => {
                    format!("{} available in {}", requirement.name, prefix.display())
                }
                (_, true) => i18n_args(
                    "doctor-termux-lib-ok",
                    &[("lib", requirement.package.to_string())],
                ),
                (_, false) => i18n_args(
                    "doctor-termux-lib-missing",
                    &[("lib", requirement.package.to_string())],
                ),
            };
            DoctorCheck {
                name: requirement.check_name(),
                status: if found {
                    DoctorStatus::Ok
                } else {
                    DoctorStatus::Warn
                },
                detail,
            }
        })
        .collect()
}

fn selected_env_checks(selected: &SelectedVersions) -> Vec<DoctorCheck> {
    selected
        .missing
        .iter()
        .filter(|value| value.contains("/envs/") || value.contains("\\envs\\"))
        .map(|value| DoctorCheck {
            name: "managed-venv-selection".to_string(),
            status: DoctorStatus::Warn,
            detail: i18n_args("doctor-venv-missing", &[("value", value.clone())]),
        })
        .collect()
}

fn shim_launcher_integrity_check(ctx: &AppContext) -> DoctorCheck {
    let cli = ctx.cli_exe_path();
    let shims_dir = ctx.shims_dir();

    if !cli.is_file() {
        return DoctorCheck {
            name: "shim-launcher-integrity".to_string(),
            status: DoctorStatus::Warn,
            detail: i18n_args("doctor-cli-missing", &[("path", cli.display().to_string())]),
        };
    }

    #[cfg(windows)]
    {
        let companion = ctx.root.join("bin").join("enchi-gui.exe");
        let shim = shims_dir.join("python.exe");
        if shim.is_file()
            && companion.is_file()
            && files_are_identical(&shim, &companion).unwrap_or(false)
        {
            return DoctorCheck {
                name: "shim-launcher-integrity".to_string(),
                status: DoctorStatus::Warn,
                detail: i18n("doctor-shim-gui-copy"),
            };
        }

        if shim.is_file() && !files_are_identical(&shim, &cli).unwrap_or(false) {
            return DoctorCheck {
                name: "shim-launcher-integrity".to_string(),
                status: DoctorStatus::Warn,
                detail: i18n_args(
                    "doctor-shim-mismatch",
                    &[
                        ("shim", shim.display().to_string()),
                        ("cli", cli.display().to_string()),
                    ],
                ),
            };
        }
    }

    #[cfg(not(windows))]
    {
        let shim = shims_dir.join("python");
        if let Ok(contents) = std::fs::read_to_string(&shim)
            && contents.contains("enchi-gui")
        {
            return DoctorCheck {
                name: "shim-launcher-integrity".to_string(),
                status: DoctorStatus::Warn,
                detail: i18n("doctor-shim-gui-ref"),
            };
        }

        if shim.is_file() && !contents_embed_cli_launcher(&shim, &cli).unwrap_or(true) {
            return DoctorCheck {
                name: "shim-launcher-integrity".to_string(),
                status: DoctorStatus::Warn,
                detail: i18n_args(
                    "doctor-shim-mismatch",
                    &[
                        ("shim", shim.display().to_string()),
                        ("cli", cli.display().to_string()),
                    ],
                ),
            };
        }
    }

    DoctorCheck {
        name: "shim-launcher-integrity".to_string(),
        status: DoctorStatus::Ok,
        detail: i18n_args(
            "doctor-shim-launchers-ok",
            &[("path", cli.display().to_string())],
        ),
    }
}

#[cfg(windows)]
fn files_are_identical(lhs: &Path, rhs: &Path) -> Result<bool, std::io::Error> {
    let lhs_meta = lhs.metadata()?;
    let rhs_meta = rhs.metadata()?;
    if lhs_meta.len() != rhs_meta.len() {
        return Ok(false);
    }
    Ok(std::fs::read(lhs)? == std::fs::read(rhs)?)
}

#[cfg(not(windows))]
fn contents_embed_cli_launcher(shim: &Path, cli: &Path) -> Result<bool, std::io::Error> {
    let contents = std::fs::read_to_string(shim)?;
    Ok(contents.contains(&cli.display().to_string()))
}

fn python_shim_path(shims_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        for name in ["python.exe", "python.cmd", "python.bat"] {
            let candidate = shims_dir.join(name);
            if candidate.exists() {
                return candidate;
            }
        }
        shims_dir.join("python.exe")
    } else {
        shims_dir.join("python")
    }
}

fn plugin_path_search_check(ctx: &AppContext) -> DoctorCheck {
    if ctx.config.plugins.search_path {
        DoctorCheck {
            name: "plugin-path-search".to_string(),
            status: DoctorStatus::Info,
            detail: crate::i18n::lookup("doctor-plugin-path-search-on"),
        }
    } else {
        DoctorCheck {
            name: "plugin-path-search".to_string(),
            status: DoctorStatus::Ok,
            detail: crate::i18n::lookup("doctor-plugin-path-search-off"),
        }
    }
}

/// Offer `enchi migrate` for a root that is not at the default location, and warn about a
/// migration that was started and not finished. Never more than informational for the offer:
/// moving a root is optional and is never pushed.
pub(super) fn migrate_checks(
    ctx: &AppContext,
    new_root: Option<&Path>,
    machine: &Machine,
) -> Vec<DoctorCheck> {
    let Some(to) = new_root else {
        return Vec::new();
    };
    let status = crate::migrate::migration_status_on(ctx, to, machine);
    if let Some(record) = status.record.as_ref().filter(|record| record.unfinished()) {
        return vec![DoctorCheck {
            name: "migrate-unfinished".to_string(),
            status: DoctorStatus::Warn,
            detail: crate::i18n::lookup_with_args(
                "doctor-migrate-unfinished",
                &std::collections::HashMap::from([
                    ("to".to_string(), to.display().to_string()),
                    ("phase".to_string(), record.phase.as_str().to_string()),
                ]),
            ),
        }];
    }
    if status.offer {
        // A pyenv-native folder should be moved; another project's pyenv is only worth a mention.
        let (name, level, message) = match status.kind {
            crate::migrate::MigrationKind::Move => (
                "migrate-available",
                DoctorStatus::Warn,
                "doctor-migrate-available",
            ),
            crate::migrate::MigrationKind::Import => (
                "import-available",
                DoctorStatus::Info,
                "doctor-import-available",
            ),
        };
        return vec![DoctorCheck {
            name: name.to_string(),
            status: level,
            detail: crate::i18n::lookup_with_args(
                message,
                &std::collections::HashMap::from([
                    ("path".to_string(), status.from.display().to_string()),
                    ("to".to_string(), status.to.display().to_string()),
                ]),
            ),
        }];
    }
    Vec::new()
}

fn path_detail(ok: bool, ok_id: &str, missing_id: &str, path: &Path) -> String {
    let mut args = std::collections::HashMap::new();
    args.insert("path".to_string(), path.display().to_string());
    crate::i18n::lookup_with_args(if ok { ok_id } else { missing_id }, &args)
}

fn path_membership_check(
    name: &str,
    on_path: bool,
    desktop_profiles_ok: bool,
    path: &Path,
    warn_id: &str,
    desktop_id: &str,
) -> DoctorCheck {
    let mut args = std::collections::HashMap::new();
    args.insert("path".to_string(), path.display().to_string());
    let (status, id) = if on_path {
        (DoctorStatus::Ok, warn_id)
    } else if desktop_profiles_ok {
        (DoctorStatus::Info, desktop_id)
    } else {
        (DoctorStatus::Warn, warn_id)
    };
    DoctorCheck {
        name: name.to_string(),
        status,
        detail: crate::i18n::lookup_with_args(id, &args),
    }
}

fn functional_shim_check(ctx: &AppContext, selected: &SelectedVersions) -> DoctorCheck {
    let python_shim = python_shim_path(&ctx.shims_dir());
    // Before the first install there is no shim, and `enchi rehash` could not make one.
    let only_system = selected.versions.iter().all(|version| version == "system");
    if only_system && !python_shim.exists() {
        return DoctorCheck {
            name: "functional-shim-check".to_string(),
            status: DoctorStatus::Info,
            detail: i18n("doctor-func-skip-no-version"),
        };
    }

    if !selected.missing.is_empty() {
        return DoctorCheck {
            name: "functional-shim-check".to_string(),
            status: DoctorStatus::Info,
            detail: i18n("doctor-func-skip-missing"),
        };
    }

    if !python_shim.exists() {
        return DoctorCheck {
            name: "functional-shim-check".to_string(),
            status: DoctorStatus::Warn,
            detail: i18n("doctor-func-shim-missing"),
        };
    }

    use crate::process::EnchiCommandExt;
    let output = std::process::Command::new(&python_shim)
        .headless()
        .arg("--version")
        .env("ENCHI_ROOT", &ctx.root)
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let mut version_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if version_str.is_empty() {
                version_str = String::from_utf8_lossy(&out.stderr).trim().to_string();
            }
            let version_str = version_str.lines().next().unwrap_or("unknown").to_string();
            DoctorCheck {
                name: "functional-shim-check".to_string(),
                status: DoctorStatus::Ok,
                detail: i18n_args("doctor-func-ok", &[("version", version_str)]),
            }
        }
        Ok(out) => {
            let error = String::from_utf8_lossy(&out.stderr).trim().to_string();
            DoctorCheck {
                name: "functional-shim-check".to_string(),
                status: DoctorStatus::Warn,
                detail: i18n_args(
                    "doctor-func-failed",
                    &[("status", out.status.to_string()), ("error", error)],
                ),
            }
        }
        Err(e) => DoctorCheck {
            name: "functional-shim-check".to_string(),
            status: DoctorStatus::Warn,
            detail: i18n_args(
                "doctor-func-launch-failed",
                &[
                    ("path", python_shim.display().to_string()),
                    ("error", e.to_string()),
                ],
            ),
        },
    }
}

fn pyenv_win_conflict_checks(ctx: &AppContext) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();

    let exe_dir = ctx.bin_dir();
    let shims_dir = ctx.shims_dir();

    if let Some(path_env) = ctx.path_env.as_ref() {
        let entries: Vec<PathBuf> = env::split_paths(path_env).collect();
        let native_bin_pos = entries
            .iter()
            .position(|entry| paths_equal(entry, &exe_dir));
        let native_shims_pos = entries
            .iter()
            .position(|entry| paths_equal(entry, &shims_dir));

        let pyenv_win_pos = entries.iter().position(|entry| {
            let s = entry.to_string_lossy().to_ascii_lowercase();
            s.contains("pyenv-win")
                && (s.ends_with("bin")
                    || s.ends_with("bin\\")
                    || s.ends_with("bin/")
                    || s.ends_with("shims")
                    || s.ends_with("shims\\")
                    || s.ends_with("shims/"))
        });

        if let Some(pw_pos) = pyenv_win_pos {
            let shadowed = native_bin_pos.is_none_or(|nb| pw_pos < nb)
                || native_shims_pos.is_none_or(|ns| pw_pos < ns);
            if shadowed {
                checks.push(DoctorCheck {
                    name: "pyenv-win-path-conflict".to_string(),
                    status: DoctorStatus::Warn,
                    detail: i18n_args(
                        "doctor-pyenv-win-path",
                        &[("path", entries[pw_pos].display().to_string())],
                    ),
                });
            }
        }
    }

    checks
}

fn windows_store_alias_check(ctx: &AppContext, desktop_session: bool) -> DoctorCheck {
    let path_env = store_alias_path_env(ctx, desktop_session);
    if let Some(alias) = find_windows_store_python_alias_in(path_env.as_deref()) {
        let intercepts =
            windows_store_alias_precedes_shims_in(&ctx.shims_dir(), path_env.as_deref());
        let (status, detail) = if intercepts {
            (
                DoctorStatus::Warn,
                i18n_args(
                    "doctor-store-alias",
                    &[("path", alias.display().to_string())],
                ),
            )
        } else {
            (
                DoctorStatus::Info,
                i18n_args(
                    "doctor-store-alias-shadowed",
                    &[("path", alias.display().to_string())],
                ),
            )
        };
        return DoctorCheck {
            name: "system-python".to_string(),
            status,
            detail,
        };
    }

    let (status, detail) = match find_system_python_command(ctx) {
        Some(path) => (
            DoctorStatus::Info,
            i18n_args(
                "doctor-system-python",
                &[("path", path.display().to_string())],
            ),
        ),
        None => (DoctorStatus::Info, i18n("doctor-no-system-python")),
    };
    DoctorCheck {
        name: "system-python".to_string(),
        status,
        detail,
    }
}

fn windows_powershell_7_check(ctx: &AppContext) -> DoctorCheck {
    if crate::plugin::powershell_7_available(ctx) {
        DoctorCheck {
            name: "powershell-7".to_string(),
            status: DoctorStatus::Ok,
            detail: i18n("doctor-pwsh-ok"),
        }
    } else {
        DoctorCheck {
            name: "powershell-7".to_string(),
            status: DoctorStatus::Warn,
            detail: i18n("doctor-pwsh-missing"),
        }
    }
}

fn non_windows_source_build_checks(ctx: &AppContext, platform: &str) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();

    checks.push(command_presence_check(
        ctx,
        "source-build-shell",
        &["sh", "bash"],
        "doctor-reason-shell",
        platform,
    ));
    checks.push(command_presence_check(
        ctx,
        "source-build-make",
        &["make", "gmake"],
        "doctor-reason-make",
        platform,
    ));
    checks.push(command_presence_check(
        ctx,
        "source-build-compiler",
        &["cc", "clang", "gcc"],
        "doctor-reason-compiler",
        platform,
    ));

    let pkg_config_status = command_presence_check(
        ctx,
        "source-build-pkg-config",
        &["pkg-config"],
        "doctor-reason-pkg-config",
        platform,
    );
    checks.push(DoctorCheck {
        status: match pkg_config_status.status {
            DoctorStatus::Warn => DoctorStatus::Info,
            status => status,
        },
        ..pkg_config_status
    });

    if platform == "linux" {
        checks.push(build_packages_check());
    }

    let toolchain_missing = checks
        .iter()
        .any(|check| check.status == DoctorStatus::Warn);
    checks.push(DoctorCheck {
        name: "source-build-readiness".to_string(),
        status: if toolchain_missing {
            DoctorStatus::Warn
        } else {
            DoctorStatus::Ok
        },
        detail: if toolchain_missing {
            i18n_args(
                "doctor-source-may-fail",
                &[("platform", platform.to_string())],
            )
        } else {
            i18n_args("doctor-source-ok", &[("platform", platform.to_string())])
        },
    });

    checks
}

fn build_packages_check() -> DoctorCheck {
    let (status, detail) = match crate::preflight::missing_build_packages() {
        None => (DoctorStatus::Ok, i18n("doctor-build-packages-ok")),
        Some(missing) => (
            if missing.essential.is_empty() {
                DoctorStatus::Info
            } else {
                DoctorStatus::Warn
            },
            i18n_args(
                "doctor-build-packages-missing",
                &[("packages", missing.all())],
            ),
        ),
    };
    DoctorCheck {
        name: "source-build-packages".to_string(),
        status,
        detail,
    }
}

fn command_presence_check(
    ctx: &AppContext,
    name: &str,
    commands: &[&str],
    missing_detail: &str,
    platform: &str,
) -> DoctorCheck {
    let directories = ctx
        .path_env
        .as_ref()
        .map(env::split_paths)
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

    for command in commands {
        if let Some(path) =
            search_path_entries(&directories, command, path_ext_for_platform(ctx, platform))
        {
            return DoctorCheck {
                name: name.to_string(),
                status: DoctorStatus::Ok,
                detail: i18n_args(
                    "doctor-command-ok",
                    &[
                        ("command", command.to_string()),
                        ("path", path.display().to_string()),
                    ],
                ),
            };
        }
    }

    DoctorCheck {
        name: name.to_string(),
        status: DoctorStatus::Warn,
        detail: i18n_args(
            "doctor-command-missing",
            &[
                ("reason", i18n(missing_detail)),
                ("commands", commands.join(", ")),
            ],
        ),
    }
}

#[cfg(test)]
mod python_shim_path_tests {
    use super::python_shim_path;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn prefers_python_exe_over_bat_on_windows() {
        let temp = TempDir::new().expect("tempdir");
        fs::write(temp.path().join("python.bat"), b"bat").expect("bat");
        fs::write(temp.path().join("python.exe"), b"exe").expect("exe");
        let name = python_shim_path(temp.path())
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        if cfg!(windows) {
            assert_eq!(name, "python.exe");
        } else {
            assert_eq!(name, "python");
        }
    }
}
