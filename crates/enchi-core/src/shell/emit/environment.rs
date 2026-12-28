// ./crates/enchi-core/src/shell/emit/environment.rs
//! Environment-variable and rehash emitters for shell-scoped version management.

use super::quotes::{ps_double_quote, ps_single_quote};
use crate::shell::types::ShellKind;

pub(crate) fn shell_emit_set_shell(shell: ShellKind) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => vec![format!("$Env:ENCHI_SHELL=\"{}\"", shell.canonical_name())],
        ShellKind::Cmd => vec![format!("set \"ENCHI_SHELL={}\"", shell.canonical_name())],
        ShellKind::Fish => vec![format!("set -gx ENCHI_SHELL {}", shell.canonical_name())],
        _ => vec![format!("export ENCHI_SHELL={}", shell.canonical_name())],
    }
}

pub(crate) fn shell_emit_show_current(shell: ShellKind) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => vec!["Write-Output $Env:ENCHI_VERSION".to_string()],
        ShellKind::Cmd => vec!["echo %ENCHI_VERSION%".to_string()],
        _ => vec!["echo \"$ENCHI_VERSION\"".to_string()],
    }
}

pub(crate) fn shell_emit_unset(shell: ShellKind) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => vec![
            "$Env:ENCHI_VERSION_OLD = $Env:ENCHI_VERSION".to_string(),
            "Remove-Item Env:ENCHI_VERSION -ErrorAction SilentlyContinue".to_string(),
        ],
        ShellKind::Cmd => vec![
            "set \"ENCHI_VERSION_OLD=%ENCHI_VERSION%\"".to_string(),
            "set \"ENCHI_VERSION=\"".to_string(),
        ],
        ShellKind::Fish => vec![
            "set -gu ENCHI_VERSION_OLD \"$ENCHI_VERSION\"".to_string(),
            "set -e ENCHI_VERSION".to_string(),
        ],
        _ => vec![
            "ENCHI_VERSION_OLD=\"${ENCHI_VERSION-}\"".to_string(),
            "unset ENCHI_VERSION".to_string(),
        ],
    }
}

pub(crate) fn shell_emit_revert(shell: ShellKind) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => vec![
            "if (Test-Path Env:ENCHI_VERSION_OLD) {".to_string(),
            "  $enchiVersionOld = $Env:ENCHI_VERSION_OLD".to_string(),
            "  $Env:ENCHI_VERSION_OLD = $Env:ENCHI_VERSION".to_string(),
            "  if ([string]::IsNullOrEmpty($enchiVersionOld)) {".to_string(),
            "    Remove-Item Env:ENCHI_VERSION -ErrorAction SilentlyContinue".to_string(),
            "  } else {".to_string(),
            "    $Env:ENCHI_VERSION = $enchiVersionOld".to_string(),
            "  }".to_string(),
            "} else {".to_string(),
            "  Write-Error \"enchi: Env:ENCHI_VERSION_OLD is not set\"".to_string(),
            "  return $false".to_string(),
            "}".to_string(),
        ],
        ShellKind::Cmd => vec![
            "if not defined ENCHI_VERSION_OLD echo enchi: ENCHI_VERSION_OLD is not set & exit /b 1"
                .to_string(),
            "set \"__ENCHI_VERSION_SWAP=%ENCHI_VERSION%\"".to_string(),
            "set \"ENCHI_VERSION=%ENCHI_VERSION_OLD%\"".to_string(),
            "set \"ENCHI_VERSION_OLD=%__ENCHI_VERSION_SWAP%\"".to_string(),
            "set \"__ENCHI_VERSION_SWAP=\"".to_string(),
        ],
        ShellKind::Fish => vec![
            "if set -q ENCHI_VERSION_OLD".to_string(),
            "  if [ -n \"$ENCHI_VERSION_OLD\" ]".to_string(),
            "    set ENCHI_VERSION_OLD_ \"$ENCHI_VERSION\"".to_string(),
            "    set -gx ENCHI_VERSION \"$ENCHI_VERSION_OLD\"".to_string(),
            "    set -gu ENCHI_VERSION_OLD \"$ENCHI_VERSION_OLD_\"".to_string(),
            "    set -e ENCHI_VERSION_OLD_".to_string(),
            "  else".to_string(),
            "    set -gu ENCHI_VERSION_OLD \"$ENCHI_VERSION\"".to_string(),
            "    set -e ENCHI_VERSION".to_string(),
            "  end".to_string(),
            "else".to_string(),
            "  echo \"enchi: ENCHI_VERSION_OLD is not set\" >&2".to_string(),
            "  false".to_string(),
            "end".to_string(),
        ],
        _ => vec![
            "if [ -n \"${ENCHI_VERSION_OLD+x}\" ]; then".to_string(),
            "  if [ -n \"$ENCHI_VERSION_OLD\" ]; then".to_string(),
            "    ENCHI_VERSION_OLD_=\"$ENCHI_VERSION\"".to_string(),
            "    export ENCHI_VERSION=\"$ENCHI_VERSION_OLD\"".to_string(),
            "    ENCHI_VERSION_OLD=\"$ENCHI_VERSION_OLD_\"".to_string(),
            "    unset ENCHI_VERSION_OLD_".to_string(),
            "  else".to_string(),
            "    ENCHI_VERSION_OLD=\"$ENCHI_VERSION\"".to_string(),
            "    unset ENCHI_VERSION".to_string(),
            "  fi".to_string(),
            "else".to_string(),
            "  echo \"enchi: ENCHI_VERSION_OLD is not set\" >&2".to_string(),
            "  false".to_string(),
            "fi".to_string(),
        ],
    }
}

pub(crate) fn shell_emit_set(shell: ShellKind, version_value: &str) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => vec![
            "$Env:ENCHI_VERSION_OLD = $Env:ENCHI_VERSION".to_string(),
            format!(
                "$Env:ENCHI_VERSION = \"{}\"",
                ps_double_quote(version_value)
            ),
        ],
        ShellKind::Cmd => vec![
            "set \"ENCHI_VERSION_OLD=%ENCHI_VERSION%\"".to_string(),
            format!("set \"ENCHI_VERSION={version_value}\""),
        ],
        ShellKind::Fish => vec![
            "set -gu ENCHI_VERSION_OLD \"$ENCHI_VERSION\"".to_string(),
            format!("set -gx ENCHI_VERSION \"{version_value}\""),
        ],
        _ => vec![
            "ENCHI_VERSION_OLD=\"${ENCHI_VERSION-}\"".to_string(),
            format!("export ENCHI_VERSION=\"{version_value}\""),
        ],
    }
}

pub(crate) fn shell_emit_rehash(shell: ShellKind, exe_path: &str) -> Vec<String> {
    let mut lines = match shell {
        ShellKind::Pwsh => vec![format!("& '{}' rehash", ps_single_quote(exe_path))],
        _ => vec![format!("\"{exe_path}\" rehash")],
    };
    lines.extend(shell_emit_forget_paths(shell));
    lines
}

/// Make the shell look commands up again. Only the Bourne family remembers where they were.
pub(crate) fn shell_emit_forget_paths(shell: ShellKind) -> Vec<String> {
    match shell {
        ShellKind::Pwsh | ShellKind::Cmd | ShellKind::Fish => Vec::new(),
        ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => {
            vec!["hash -r 2>/dev/null || true".to_string()]
        }
    }
}
