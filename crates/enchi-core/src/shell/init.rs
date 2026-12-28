// ./crates/enchi-core/src/shell/init.rs
//! Init parsing and shell bootstrap rendering for PATH setup, shell detection, and helper
//! function emission.

use std::fs;

use crate::context::AppContext;
use crate::error::EnchiError;

use super::emit::{
    ps_single_quote, render_shell_function, shell_emit_forget_paths, shell_emit_set_shell,
};
use super::helpers::io_error;
use super::types::{InitCommandOptions, InitMode, ShellKind};

pub(super) fn parse_init_args(
    ctx: &AppContext,
    args: &[String],
) -> Result<InitCommandOptions, String> {
    let mut mode = InitMode::Help;
    let mut shell = None;
    let mut no_push_path = false;
    let mut no_rehash = false;

    for arg in args {
        match arg.as_str() {
            "-" => mode = InitMode::Print,
            "--path" => mode = InitMode::Path,
            "--detect-shell" => mode = InitMode::DetectShell,
            "--no-push-path" => no_push_path = true,
            "--no-rehash" => no_rehash = true,
            value if value.starts_with('-') => {
                return Err(format!("enchi: unknown init option `{value}`"));
            }
            value => {
                shell = Some(
                    ShellKind::parse(value)
                        .ok_or_else(|| format!("enchi: unsupported shell `{value}`"))?,
                );
            }
        }
    }

    Ok(InitCommandOptions {
        mode,
        shell: shell.unwrap_or_else(|| detect_shell(ctx)),
        no_push_path,
        no_rehash,
    })
}

pub(super) fn effective_shell(ctx: &AppContext) -> ShellKind {
    detect_shell(ctx)
}

pub(super) fn ensure_init_dirs(ctx: &AppContext) -> Result<(), EnchiError> {
    fs::create_dir_all(ctx.shims_dir()).map_err(io_error)?;
    fs::create_dir_all(ctx.versions_dir()).map_err(io_error)?;
    Ok(())
}

pub(super) fn render_init_help(shell: ShellKind) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => vec![
            "# Load Enchi automatically by appending".to_string(),
            "# the following to $PROFILE.CurrentUserCurrentHost:".to_string(),
            String::new(),
            "$__enchi_init = (enchi init - pwsh) -join \"`n\"".to_string(),
            "if ($__enchi_init) { Invoke-Expression $__enchi_init }".to_string(),
            String::new(),
            "# Restart your shell for the changes to take effect.".to_string(),
        ],
        ShellKind::Cmd => vec![
            "REM For CMD, initialize Enchi in each session with:".to_string(),
            "FOR /F \"delims=\" %i IN ('enchi init - cmd') DO %i".to_string(),
            String::new(),
            "REM This adds shims to PATH and installs the `enchi-shell`, `enchi-activate` and `enchi-deactivate` macros."
                .to_string(),
        ],
        ShellKind::Fish => vec![
            "# Load Enchi automatically by evaluating the generated init script:".to_string(),
            "enchi init - fish | source".to_string(),
            String::new(),
            "# Restart your shell for the changes to take effect.".to_string(),
        ],
        _ => vec![
            "# Load Enchi automatically by evaluating the generated init script:".to_string(),
            format!("eval \"$(enchi init - {})\"", shell.canonical_name()),
            String::new(),
            "# Restart your shell for the changes to take effect.".to_string(),
        ],
    }
}

pub(super) fn render_detect_shell(shell: ShellKind) -> Vec<String> {
    let (profile, rc) = match shell {
        ShellKind::Pwsh => (
            "$PROFILE.CurrentUserCurrentHost",
            "$PROFILE.CurrentUserCurrentHost",
        ),
        ShellKind::Cmd => (
            "HKCU\\Software\\Microsoft\\Command Processor\\AutoRun",
            "HKCU\\Software\\Microsoft\\Command Processor\\AutoRun",
        ),
        ShellKind::Bash => ("~/.bash_profile", "~/.bashrc"),
        ShellKind::Zsh => ("~/.zprofile", "~/.zshrc"),
        ShellKind::Fish => ("~/.config/fish/config.fish", "~/.config/fish/config.fish"),
        ShellKind::Sh => ("~/.profile", "~/.profile"),
    };

    vec![
        format!("ENCHI_SHELL_DETECT={}", shell.canonical_name()),
        format!("ENCHI_PROFILE_DETECT={profile}"),
        format!("ENCHI_RC_DETECT={rc}"),
    ]
}

pub(super) fn render_init_print(ctx: &AppContext, options: &InitCommandOptions) -> Vec<String> {
    let mut lines = render_init_path(ctx, options);
    lines.extend(shell_emit_set_shell(options.shell));
    lines.extend(render_shell_function(
        options.shell,
        &ctx.cli_exe_path().display().to_string(),
    ));
    lines
}

pub(super) fn render_init_path(ctx: &AppContext, options: &InitCommandOptions) -> Vec<String> {
    let shims = ctx.shims_dir().display().to_string();
    let mut lines = match options.shell {
        ShellKind::Pwsh => render_pwsh_path_lines(&shims, options.no_push_path),
        ShellKind::Cmd => render_cmd_path_lines(&shims, options.no_push_path),
        ShellKind::Fish => render_fish_path_lines(&shims, options.no_push_path),
        _ => render_sh_path_lines(&shims, options.no_push_path),
    };

    if !options.no_rehash {
        lines.extend(shell_emit_forget_paths(options.shell));
    }
    lines
}

fn detect_shell(ctx: &AppContext) -> ShellKind {
    ctx.env_shell
        .as_deref()
        .and_then(ShellKind::parse)
        .or({
            if cfg!(windows) {
                Some(ShellKind::Pwsh)
            } else {
                Some(ShellKind::Bash)
            }
        })
        .unwrap_or(ShellKind::Pwsh)
}

fn render_pwsh_path_lines(shims: &str, no_push_path: bool) -> Vec<String> {
    let quoted = ps_single_quote(shims);
    if no_push_path {
        vec![
            format!("$__enchi_shims = '{quoted}'"),
            "$Env:_ENCHI_SHELL_INIT_SHIMS = $__enchi_shims".to_string(),
            "$__enchi_path = if ($Env:PATH) { $Env:PATH -split [System.IO.Path]::PathSeparator } else { @() }".to_string(),
            "if (-not ($__enchi_path | Where-Object { $_ -and ($_ -ieq $__enchi_shims) })) {"
                .to_string(),
            "  $Env:PATH = (@($__enchi_shims) + $__enchi_path) -join [System.IO.Path]::PathSeparator".to_string(),
            "}".to_string(),
            "Remove-Variable __enchi_shims, __enchi_path -ErrorAction SilentlyContinue".to_string(),
        ]
    } else {
        vec![
            format!("$__enchi_shims = '{quoted}'"),
            "$__enchi_path = if ($Env:PATH) { @($Env:PATH -split [System.IO.Path]::PathSeparator | Where-Object { $_ }) } else { @() }".to_string(),
            "if (-not ($Env:VIRTUAL_ENV -and ($__enchi_path -icontains $__enchi_shims))) {".to_string(),
            "  $__enchi_path = @($__enchi_path | Where-Object { $_ -ine $__enchi_shims })".to_string(),
            "  $Env:PATH = (@($__enchi_shims) + $__enchi_path) -join [System.IO.Path]::PathSeparator".to_string(),
            "}".to_string(),
            "$Env:_ENCHI_SHELL_INIT_SHIMS = $__enchi_shims".to_string(),
            "Remove-Variable __enchi_shims, __enchi_path -ErrorAction SilentlyContinue".to_string(),
        ]
    }
}

fn render_cmd_path_lines(shims: &str, no_push_path: bool) -> Vec<String> {
    let mut lines = vec![format!("set \"__ENCHI_SHIMS={shims}\"")];
    if no_push_path {
        lines.extend([
            "set \"__ENCHI_PATH_CHECK=;%PATH%;\"".to_string(),
            "if /I \"%__ENCHI_PATH_CHECK:;%__ENCHI_SHIMS%;=%\"==\"%__ENCHI_PATH_CHECK%\" set \"PATH=%__ENCHI_SHIMS%;%PATH%\"".to_string(),
            "set \"_ENCHI_SHELL_INIT_SHIMS=%__ENCHI_SHIMS%\"".to_string(),
            "set \"__ENCHI_PATH_CHECK=\"".to_string(),
        ]);
    } else {
        lines.extend([
            "if /I not \"%_ENCHI_SHELL_INIT_SHIMS%\"==\"%__ENCHI_SHIMS%\" set \"PATH=%__ENCHI_SHIMS%;%PATH%\"".to_string(),
            "set \"_ENCHI_SHELL_INIT_SHIMS=%__ENCHI_SHIMS%\"".to_string(),
        ]);
    }
    lines.push("set \"__ENCHI_SHIMS=\"".to_string());
    lines
}

fn render_sh_path_lines(shims: &str, no_push_path: bool) -> Vec<String> {
    if no_push_path {
        return vec![
            "case \":${PATH}:\" in".to_string(),
            format!("  *\":{shims}:\"*) ;;"),
            format!("  *) export PATH=\"{shims}:${{PATH}}\" ;;"),
            "esac".to_string(),
            format!("export _ENCHI_SHELL_INIT_SHIMS=\"{shims}\""),
        ];
    }
    // Move the shims to the front, wherever earlier startup files left them. This cannot be
    // skipped because an outer shell already did it: a login shell may have rebuilt PATH since
    // (macOS `path_helper`, /etc/profile). An active venv is meant to stay ahead of the shims.
    vec![
        "case \"${VIRTUAL_ENV:+venv}:${PATH}:\" in".to_string(),
        format!("  venv*\":{shims}:\"*) ;;"),
        "  *)".to_string(),
        "    __enchi_path=\":${PATH}:\"".to_string(),
        format!(
            "    while case \"$__enchi_path\" in *\":{shims}:\"*) true ;; *) false ;; esac; do"
        ),
        format!(
            "      __enchi_path=\"${{__enchi_path%%:{shims}:*}}:${{__enchi_path#*:{shims}:}}\""
        ),
        "    done".to_string(),
        "    __enchi_path=\"${__enchi_path#:}\"".to_string(),
        "    __enchi_path=\"${__enchi_path%:}\"".to_string(),
        format!("    export PATH=\"{shims}${{__enchi_path:+:$__enchi_path}}\""),
        "    unset __enchi_path".to_string(),
        "    ;;".to_string(),
        "esac".to_string(),
        format!("export _ENCHI_SHELL_INIT_SHIMS=\"{shims}\""),
    ]
}

fn render_fish_path_lines(shims: &str, no_push_path: bool) -> Vec<String> {
    if no_push_path {
        vec![
            format!("if not contains -- '{shims}' $PATH"),
            format!("  set -gx PATH '{shims}' $PATH"),
            "end".to_string(),
            format!("set -gx _ENCHI_SHELL_INIT_SHIMS '{shims}'"),
        ]
    } else {
        vec![
            format!("if not set -q VIRTUAL_ENV; or not contains -- '{shims}' $PATH"),
            format!("  while set -l __enchi_i (contains -i -- '{shims}' $PATH)"),
            "    set -e PATH[$__enchi_i]".to_string(),
            "  end".to_string(),
            format!("  set -gx PATH '{shims}' $PATH"),
            "end".to_string(),
            format!("set -gx _ENCHI_SHELL_INIT_SHIMS '{shims}'"),
        ]
    }
}
