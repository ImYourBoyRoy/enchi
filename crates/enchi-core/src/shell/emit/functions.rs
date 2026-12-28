// ./crates/enchi-core/src/shell/emit/functions.rs
//! Shell-function wrapper emitters and command-line rendering helpers.

use std::path::Path;

use crate::shell::types::ShellKind;

use super::quotes::{cmd_quote, fish_single_quote, ps_single_quote, sh_single_quote};

pub(crate) fn render_shell_function(shell: ShellKind, exe_path: &str) -> Vec<String> {
    match shell {
        ShellKind::Pwsh => render_pwsh_shell_function(exe_path),
        // CMD re-parses a macro's arguments, which breaks quoted ones such as `-c "print(1)"`,
        // so `enchi` keeps running the program itself and only the commands that change the
        // prompt's environment get macros of their own.
        ShellKind::Cmd => ["shell", "activate", "deactivate"]
            .iter()
            .map(|command| {
                format!(
                    "doskey enchi-{command}=for /f \"delims=\" %i in ('\"{exe_path}\" sh-cmd -- {command} $*') do %i"
                )
            })
            .collect(),
        ShellKind::Fish => render_fish_shell_function(exe_path),
        _ => render_posix_shell_function(exe_path),
    }
}

pub(crate) fn render_cmd_exec_line(exe_path: &Path, args: &[String]) -> String {
    let mut parts = vec![format!("\"{}\"", exe_path.display())];
    parts.extend(args.iter().map(|arg| cmd_quote(arg)));
    parts.join(" ")
}

fn render_pwsh_shell_function(exe_path: &str) -> Vec<String> {
    vec![
        "function Join-EnchiWindowsArguments {".to_string(),
        "  param([string[]]$EnchiArgs)".to_string(),
        "  $parts = foreach ($arg in $EnchiArgs) {".to_string(),
        "    if ($null -eq $arg) { '\"\"'; continue }".to_string(),
        "    if ($arg.Length -eq 0) { '\"\"'; continue }".to_string(),
        "    if ($arg -notmatch '[\\s\"]') { $arg; continue }".to_string(),
        "    $escaped = $arg -replace '(\\\\*)\"', '$1$1\\\"'".to_string(),
        "    $escaped = $escaped -replace '(\\\\+)$', '$1$1'".to_string(),
        "    '\"' + $escaped + '\"'".to_string(),
        "  }".to_string(),
        "  return ($parts -join ' ')".to_string(),
        "}".to_string(),
        "function Invoke-EnchiCaptured {".to_string(),
        "  param([string]$EnchiExe, [string[]]$EnchiArgs)".to_string(),
        "  $psi = [System.Diagnostics.ProcessStartInfo]::new()".to_string(),
        "  $psi.FileName = $EnchiExe".to_string(),
        "  $psi.UseShellExecute = $false".to_string(),
        "  $psi.RedirectStandardOutput = $true".to_string(),
        "  $psi.RedirectStandardError = $true".to_string(),
        "  $psi.WorkingDirectory = (Get-Location).Path".to_string(),
        "  if ($psi.PSObject.Properties.Name -contains 'ArgumentList' -and $null -ne $psi.ArgumentList) {".to_string(),
        "    foreach ($arg in $EnchiArgs) { [void]$psi.ArgumentList.Add([string]$arg) }".to_string(),
        "  } else {".to_string(),
        "    $psi.Arguments = Join-EnchiWindowsArguments $EnchiArgs".to_string(),
        "  }".to_string(),
        "  $process = [System.Diagnostics.Process]::Start($psi)".to_string(),
        "  $stdout = $process.StandardOutput.ReadToEnd()".to_string(),
        "  $stderr = $process.StandardError.ReadToEnd()".to_string(),
        "  $process.WaitForExit()".to_string(),
        "  $global:LASTEXITCODE = $process.ExitCode".to_string(),
        "  if ($stderr.Length -gt 0) { [Console]::Error.Write($stderr) }".to_string(),
        "  if ($stdout.Length -eq 0) { return @() }".to_string(),
        "  return ($stdout.TrimEnd() -split \"`r?`n\")".to_string(),
        "}".to_string(),
        "function Invoke-EnchiPassthrough {".to_string(),
        "  param([string]$EnchiExe, [string[]]$EnchiArgs)".to_string(),
        "  $psi = [System.Diagnostics.ProcessStartInfo]::new()".to_string(),
        "  $psi.FileName = $EnchiExe".to_string(),
        "  $psi.UseShellExecute = $false".to_string(),
        "  $psi.WorkingDirectory = (Get-Location).Path".to_string(),
        "  if ($psi.PSObject.Properties.Name -contains 'ArgumentList' -and $null -ne $psi.ArgumentList) {".to_string(),
        "    foreach ($arg in $EnchiArgs) { [void]$psi.ArgumentList.Add([string]$arg) }".to_string(),
        "  } else {".to_string(),
        "    $psi.Arguments = Join-EnchiWindowsArguments $EnchiArgs".to_string(),
        "  }".to_string(),
        "  $psi.RedirectStandardOutput = $false".to_string(),
        "  $psi.RedirectStandardError = $false".to_string(),
        "  $process = [System.Diagnostics.Process]::Start($psi)".to_string(),
        "  $process.WaitForExit()".to_string(),
        "  $global:LASTEXITCODE = $process.ExitCode".to_string(),
        "  return $process.ExitCode".to_string(),
        "}".to_string(),
        "function Invoke-EnchiExpression {".to_string(),
        "  param([string[]]$ShellCmds)".to_string(),
        "  if ($null -eq $ShellCmds -or $ShellCmds.Count -eq 0) { return }".to_string(),
        "  $expr = (($ShellCmds | Where-Object { $null -ne $_ }) -join \"`n\").Trim()".to_string(),
        "  if ($expr.Length -gt 0) { Invoke-Expression $expr }".to_string(),
        "}".to_string(),
        "function enchi {".to_string(),
        format!("  $enchiExe = '{}'", ps_single_quote(exe_path)),
        "  if ($args.Count -eq 0) {".to_string(),
        "    Invoke-EnchiPassthrough $enchiExe @() | Out-Null".to_string(),
        "    return".to_string(),
        "  }".to_string(),
        "  $command = $args[0]".to_string(),
        "  $arguments = if ($args.Count -gt 1) { @($args[1..($args.Count - 1)]) } else { @() }".to_string(),
        "  switch ($command) {".to_string(),
        "    'shell' {".to_string(),
        "      $shellCmds = Invoke-EnchiCaptured $enchiExe (@('sh-shell', '--') + @($arguments))".to_string(),
        "      if ($LASTEXITCODE -eq 0) { Invoke-EnchiExpression $shellCmds }".to_string(),
        "    }".to_string(),
        "    'activate' {".to_string(),
        "      $shellCmds = Invoke-EnchiCaptured $enchiExe (@('sh-activate', '--') + @($arguments))".to_string(),
        "      if ($LASTEXITCODE -eq 0) { Invoke-EnchiExpression $shellCmds }".to_string(),
        "    }".to_string(),
        "    'deactivate' {".to_string(),
        "      $shellCmds = Invoke-EnchiCaptured $enchiExe (@('sh-deactivate', '--') + @($arguments))".to_string(),
        "      if ($LASTEXITCODE -eq 0) { Invoke-EnchiExpression $shellCmds }".to_string(),
        "    }".to_string(),
        // init / virtualenv-init must return stdout on the PowerShell success stream.
        // Invoke-EnchiPassthrough inherits the console, so `(enchi init - pwsh)` captures
        // nothing and `iex` fails with "empty string" once this function shadows enchi.exe
        // (duplicate profile lines, nested inits, or re-sourcing $PROFILE).
        "    { $_ -in @('init', 'virtualenv-init') } {".to_string(),
        "      $output = Invoke-EnchiCaptured $enchiExe (@([string]$command) + @($arguments))".to_string(),
        "      if ($output.Count -gt 0) { $output }".to_string(),
        "    }".to_string(),
        "    default {".to_string(),
        "      Invoke-EnchiPassthrough $enchiExe (@([string]$command) + @($arguments)) | Out-Null".to_string(),
        "    }".to_string(),
        "  }".to_string(),
        "}".to_string(),
    ]
}

fn render_fish_shell_function(exe_path: &str) -> Vec<String> {
    let script = r#"function enchi
  if contains -- "$argv[1]" shell activate deactivate; and not contains -- "$argv[2]" -h --help
    set -l enchi_output ('@EXE@' sh-$argv[1] -- $argv[2..-1])
    or return $status
    test (count $enchi_output) -eq 0; or string join \n -- $enchi_output | source
  else
    '@EXE@' $argv
  end
end"#;
    script_lines(script, &fish_single_quote(exe_path))
}

fn render_posix_shell_function(exe_path: &str) -> Vec<String> {
    let script = r#"enchi() {
  case "${1-}:${2-}" in
    *:-h|*:--help) ;;
    shell:*|activate:*|deactivate:*)
      __enchi_command="sh-$1"
      shift
      __enchi_output="$('@EXE@' "$__enchi_command" -- "$@")" || return $?
      [ -z "$__enchi_output" ] || eval "$__enchi_output"
      set -- "$?"
      unset __enchi_command __enchi_output
      return "$1"
      ;;
  esac
  '@EXE@' "$@"
  set -- "$?"
  hash -r 2>/dev/null || true
  return "$1"
}"#;
    script_lines(script, &sh_single_quote(exe_path))
}

fn script_lines(script: &str, quoted_exe: &str) -> Vec<String> {
    script
        .lines()
        .map(|line| line.replace("@EXE@", quoted_exe))
        .collect()
}
