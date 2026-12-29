# ./uninstall.ps1
<#
.SYNOPSIS
Remote-friendly uninstaller for Enchi (formerly pyenv-native) on Windows.

.DESCRIPTION
Runs the installed `enchi.exe self-uninstall` (1.0.0 or later), which removes the program files, shims, user PATH entries, and the PowerShell profile block it
added. This script contains no uninstall logic of its own.

.PARAMETER InstallRoot
Install to remove (default: $env:ENCHI_ROOT, else ~\.enchi, else an existing
pyenv-native install at ~\.pyenv).

.PARAMETER RemoveRoot
Also delete installed Pythons, virtual environments, and caches. Without it those are kept.

.PARAMETER RemoveShellProfileBlock
Pass 'false' to leave shell integration (profiles, PATH) in place.

.EXAMPLE
irm https://github.com/imyourboyroy/enchi/releases/latest/download/uninstall.ps1 -OutFile $env:TEMP\enchi-uninstall.ps1; & $env:TEMP\enchi-uninstall.ps1 -RemoveRoot
#>

param(
    [string]$InstallRoot,
    [switch]$RemoveRoot,
    [string]$RemoveShellProfileBlock = 'true'
)

$ErrorActionPreference = 'Stop'

function Find-Binary {
    param([string]$Root)
    $candidate = Join-Path $Root 'bin\enchi.exe'
    if (Test-Path -LiteralPath $candidate) { return $candidate }
    return $null
}

if (-not $InstallRoot) {
    $InstallRoot = $env:ENCHI_ROOT
}
if (-not $InstallRoot) {
    # The first of ~\.enchi and ~\.pyenv that holds a binary; ~\.enchi when neither does.
    $InstallRoot = Join-Path $HOME '.enchi'
    foreach ($candidate in (Join-Path $HOME '.enchi'), (Join-Path $HOME '.pyenv')) {
        if (Find-Binary $candidate) { $InstallRoot = $candidate; break }
    }
}

$enchi = Find-Binary $InstallRoot
if (-not $enchi) {
    throw "No Enchi install found at '$InstallRoot' (missing $(Join-Path $InstallRoot 'bin\enchi.exe')). Pass -InstallRoot, or remove the PATH and profile entries by hand."
}

# Versions before 1.0.0 delete whole folders, which can take your own files with them.
$env:ENCHI_ROOT = $InstallRoot
$help = (& $enchi self-uninstall --help) -join "`n"
if ($help -notmatch '--remove-data') {
    throw "$enchi is too old to uninstall safely. Run '$enchi self-update' first, then run this again."
}

$arguments = @('self-uninstall', '--yes')
if ($RemoveRoot) { $arguments += '--remove-data' }
switch ($RemoveShellProfileBlock.Trim().ToLowerInvariant()) {
    { $_ -in '0', 'false', 'no', 'off' } { $arguments += '--keep-shell-integration' }
    { $_ -in '1', 'true', 'yes', 'on' } { }
    default { throw "Invalid boolean '$RemoveShellProfileBlock' for -RemoveShellProfileBlock." }
}

& $enchi @arguments
if ($LASTEXITCODE -ne 0) { throw "self-uninstall failed (exit code $LASTEXITCODE)." }
