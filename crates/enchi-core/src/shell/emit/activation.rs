// ./crates/enchi-core/src/shell/emit/activation.rs
//! Virtual-environment activation and deactivation emitters for supported shells.

use crate::shell::types::ShellKind;

use super::quotes::{fish_single_quote, ps_double_quote, ps_single_quote, sh_single_quote};

pub(crate) fn shell_emit_activate(
    shell: ShellKind,
    version_value: &str,
    venv_path: &str,
    bin_path: &str,
) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => vec![
            "$Env:ENCHI_VERSION_OLD = $Env:ENCHI_VERSION".to_string(),
            format!("$Env:ENCHI_VERSION = \"{}\"", ps_double_quote(version_value)),
            "if (Test-Path Env:_ENCHI_VIRTUAL_PATH_OLD) { $Env:PATH = $Env:_ENCHI_VIRTUAL_PATH_OLD }".to_string(),
            "$Env:_ENCHI_VIRTUAL_ENV_OLD = $Env:VIRTUAL_ENV".to_string(),
            format!("$Env:VIRTUAL_ENV = '{}'", ps_single_quote(venv_path)),
            "$Env:_ENCHI_VIRTUAL_PATH_OLD = $Env:PATH".to_string(),
            format!(
                "$Env:PATH = '{}' + [System.IO.Path]::PathSeparator + $Env:PATH",
                ps_single_quote(bin_path)
            ),
        ],
        ShellKind::Cmd => vec![
            "set \"ENCHI_VERSION_OLD=%ENCHI_VERSION%\"".to_string(),
            format!("set \"ENCHI_VERSION={version_value}\""),
            "if defined _ENCHI_VIRTUAL_PATH_OLD set \"PATH=%_ENCHI_VIRTUAL_PATH_OLD%\"".to_string(),
            "set \"_ENCHI_VIRTUAL_ENV_OLD=%VIRTUAL_ENV%\"".to_string(),
            format!("set \"VIRTUAL_ENV={venv_path}\""),
            "set \"_ENCHI_VIRTUAL_PATH_OLD=%PATH%\"".to_string(),
            format!("set \"PATH={bin_path};%PATH%\""),
        ],
        ShellKind::Fish => vec![
            "set -gu ENCHI_VERSION_OLD \"$ENCHI_VERSION\"".to_string(),
            format!("set -gx ENCHI_VERSION \"{version_value}\""),
            "if set -q _ENCHI_VIRTUAL_PATH_OLD".to_string(),
            "  set -gx PATH (string split ':' -- $_ENCHI_VIRTUAL_PATH_OLD)".to_string(),
            "end".to_string(),
            "set -gu _ENCHI_VIRTUAL_ENV_OLD \"$VIRTUAL_ENV\"".to_string(),
            format!("set -gx VIRTUAL_ENV '{}'", fish_single_quote(venv_path)),
            "set -gx _ENCHI_VIRTUAL_PATH_OLD (string join ':' -- $PATH)".to_string(),
            format!("set -gx PATH '{}' $PATH", fish_single_quote(bin_path)),
        ],
        _ => vec![
            "ENCHI_VERSION_OLD=\"${ENCHI_VERSION-}\"".to_string(),
            format!("export ENCHI_VERSION=\"{version_value}\""),
            "if [ -n \"${_ENCHI_VIRTUAL_PATH_OLD+x}\" ]; then PATH=\"$_ENCHI_VIRTUAL_PATH_OLD\"; fi".to_string(),
            "_ENCHI_VIRTUAL_ENV_OLD=\"${VIRTUAL_ENV-}\"".to_string(),
            format!("export VIRTUAL_ENV='{}'", sh_single_quote(venv_path)),
            "export _ENCHI_VIRTUAL_PATH_OLD=\"$PATH\"".to_string(),
            format!("export PATH='{}':\"$PATH\"", sh_single_quote(bin_path)),
        ],
    }
}

pub(crate) fn shell_emit_deactivate(shell: ShellKind) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => vec![
            "if (Test-Path Env:_ENCHI_VIRTUAL_PATH_OLD) { $Env:PATH = $Env:_ENCHI_VIRTUAL_PATH_OLD; Remove-Item Env:_ENCHI_VIRTUAL_PATH_OLD -ErrorAction SilentlyContinue }".to_string(),
            "if (Test-Path Env:_ENCHI_VIRTUAL_ENV_OLD) {".to_string(),
            "  $oldVirtualEnv = $Env:_ENCHI_VIRTUAL_ENV_OLD".to_string(),
            "  if ([string]::IsNullOrEmpty($oldVirtualEnv)) { Remove-Item Env:VIRTUAL_ENV -ErrorAction SilentlyContinue } else { $Env:VIRTUAL_ENV = $oldVirtualEnv }".to_string(),
            "  Remove-Item Env:_ENCHI_VIRTUAL_ENV_OLD -ErrorAction SilentlyContinue".to_string(),
            "} else { Remove-Item Env:VIRTUAL_ENV -ErrorAction SilentlyContinue }".to_string(),
            "if (Test-Path Env:ENCHI_VERSION_OLD) {".to_string(),
            "  $oldEnchiVersion = $Env:ENCHI_VERSION_OLD".to_string(),
            "  if ([string]::IsNullOrEmpty($oldEnchiVersion)) { Remove-Item Env:ENCHI_VERSION -ErrorAction SilentlyContinue } else { $Env:ENCHI_VERSION = $oldEnchiVersion }".to_string(),
            "  Remove-Item Env:ENCHI_VERSION_OLD -ErrorAction SilentlyContinue".to_string(),
            "} else { Remove-Item Env:ENCHI_VERSION -ErrorAction SilentlyContinue }".to_string(),
        ],
        ShellKind::Cmd => vec![
            "if defined _ENCHI_VIRTUAL_PATH_OLD set \"PATH=%_ENCHI_VIRTUAL_PATH_OLD%\"".to_string(),
            "set \"_ENCHI_VIRTUAL_PATH_OLD=\"".to_string(),
            "if defined _ENCHI_VIRTUAL_ENV_OLD (set \"VIRTUAL_ENV=%_ENCHI_VIRTUAL_ENV_OLD%\") else set \"VIRTUAL_ENV=\"".to_string(),
            "set \"_ENCHI_VIRTUAL_ENV_OLD=\"".to_string(),
            "if defined ENCHI_VERSION_OLD (set \"ENCHI_VERSION=%ENCHI_VERSION_OLD%\") else set \"ENCHI_VERSION=\"".to_string(),
            "set \"ENCHI_VERSION_OLD=\"".to_string(),
        ],
        ShellKind::Fish => vec![
            "if set -q _ENCHI_VIRTUAL_PATH_OLD".to_string(),
            "  set -gx PATH (string split ':' -- $_ENCHI_VIRTUAL_PATH_OLD)".to_string(),
            "  set -e _ENCHI_VIRTUAL_PATH_OLD".to_string(),
            "end".to_string(),
            "if set -q _ENCHI_VIRTUAL_ENV_OLD".to_string(),
            "  if test -n \"$_ENCHI_VIRTUAL_ENV_OLD\"".to_string(),
            "    set -gx VIRTUAL_ENV \"$_ENCHI_VIRTUAL_ENV_OLD\"".to_string(),
            "  else".to_string(),
            "    set -e VIRTUAL_ENV".to_string(),
            "  end".to_string(),
            "  set -e _ENCHI_VIRTUAL_ENV_OLD".to_string(),
            "else".to_string(),
            "  set -e VIRTUAL_ENV".to_string(),
            "end".to_string(),
            "if set -q ENCHI_VERSION_OLD".to_string(),
            "  if test -n \"$ENCHI_VERSION_OLD\"".to_string(),
            "    set -gx ENCHI_VERSION \"$ENCHI_VERSION_OLD\"".to_string(),
            "  else".to_string(),
            "    set -e ENCHI_VERSION".to_string(),
            "  end".to_string(),
            "  set -e ENCHI_VERSION_OLD".to_string(),
            "else".to_string(),
            "  set -e ENCHI_VERSION".to_string(),
            "end".to_string(),
        ],
        _ => vec![
            "if [ -n \"${_ENCHI_VIRTUAL_PATH_OLD+x}\" ]; then export PATH=\"$_ENCHI_VIRTUAL_PATH_OLD\"; unset _ENCHI_VIRTUAL_PATH_OLD; fi".to_string(),
            "if [ -n \"${_ENCHI_VIRTUAL_ENV_OLD+x}\" ]; then".to_string(),
            "  if [ -n \"$_ENCHI_VIRTUAL_ENV_OLD\" ]; then export VIRTUAL_ENV=\"$_ENCHI_VIRTUAL_ENV_OLD\"; else unset VIRTUAL_ENV; fi".to_string(),
            "  unset _ENCHI_VIRTUAL_ENV_OLD".to_string(),
            "else".to_string(),
            "  unset VIRTUAL_ENV".to_string(),
            "fi".to_string(),
            "if [ -n \"${ENCHI_VERSION_OLD+x}\" ]; then".to_string(),
            "  if [ -n \"$ENCHI_VERSION_OLD\" ]; then export ENCHI_VERSION=\"$ENCHI_VERSION_OLD\"; else unset ENCHI_VERSION; fi".to_string(),
            "  unset ENCHI_VERSION_OLD".to_string(),
            "else".to_string(),
            "  unset ENCHI_VERSION".to_string(),
            "fi".to_string(),
        ],
    }
}
