# Enchi CLI Guide

Enchi is a native Rust Python manager inspired by `pyenv`. It is designed to provide familiar workflows while removing shell and platform limitations, especially on Windows.

> [!NOTE]
> **Status: Actively Maturing**
> The CLI core is the most tested part of the ecosystem. It is stable on Windows, Linux, and macOS. On Android it runs in Termux and compiles Python on the phone.

## Command Reference

`enchi --help` prints the dozen commands people use most and fits a small laptop screen. `enchi --help --full` (also `enchi help --all`) prints every command, wrapped to the terminal's width and shown in a pager when it is taller than the screen. `enchi help <command>` explains one command.

```text
SELECTION:
  use                Use a Python version or venv here, installing it first if needed
  global             Set or show the global Python version
  local              Set or show the local directory Python version
  shell              Set or show the shell-specific Python version
  latest             Print the latest installed or known version matching the prefix
  version            Show the current Python version and its origin
  version-name       Show the current Python version
  version-origin     Explain how the current Python version is set
  prefix             Display paths where the given Python versions are installed

PROVISIONING:
  install            Install Python versions from native providers
  available          List installable Python versions from native providers
  versions           List all Python versions available to enchi
  upgrade            Move installed runtimes to the newest patch release (and their venvs)
  uninstall          Uninstall a specific Python version

ENVIRONMENT:
  venv               Create, inspect, and assign managed virtual environments
  pip                List, check, install, and update packages for a runtime or venv

INTERFACE:
  init               Configure the shell environment for enchi
  gui                Launch the Enchi GUI dashboard
  rehash             Rehash enchi shims (installs executables across all versions)
  shims              List existing enchi shims
  prompt             Print a concise prompt string for the current environment
  exec               Run an executable with the selected Python version
  completions        Print command completion script

DIAGNOSTICS & CONFIG:
  doctor             Diagnose PATH, shims, and install prerequisites
  preflight          Platform intelligence and install-readiness preflight
  environment        Alias for preflight (OS/toolchain facts for agents and users)
  status             Show the comprehensive environment status (versions, origins, venvs)
  config             Get, set, or show Enchi configuration
  root               Display the root directory where versions and shims are kept
  which              Display the full path to an executable
  whence             List all Python versions that contain the given executable
  version-file       Detect the file that sets the current enchi version
  version-file-read  Read the contents of a .python-version file

MAINTENANCE:
  self-install       Install or repair Enchi from a release bundle
  self-update        Update Enchi from GitHub Releases
  self-uninstall     Uninstall Enchi from your system
  agent-skills       Install the Enchi skill for coding assistants
  migrate            Bring over a pyenv-native or pyenv install (shows a plan first)

SUPPORT:
  help               Display help for a command
  commands           List all available enchi commands
  hooks              List executable hooks for a given command
```

## Core Commands

### Version Selection

- `enchi use <version|venv>` — Select a version for this folder, installing it first if it is missing. `-g`/`--global` makes it the default everywhere. Without a version it installs what the nearest `.python-version` asks for.
- `enchi global [version]` — Set or show the global Python version.
- `enchi local [version]` — Set or show the project-local Python version (via `.python-version`).
- `enchi shell [version]` — Set or show the shell-specific Python version.

### Installation

- `enchi install --list` — List all installable Python versions, including explicitly labeled alpha, beta, and release-candidate builds.
- `enchi install <version>` — Download and install a specific Python version.
- `enchi upgrade [--check] [--no-venvs] [--no-packages] [--no-repin] [--remove-old] [--json] [versions-or-lines...]` — Move installed CPython runtimes to the newest patch of the same `major.minor` line (for example `3.14.1` to `3.14.10`). Installs the new patch, **carries the old patch's own installed packages over** (exact versions, then lower bounds, `pip check` must pass; `--no-packages` skips this), migrates the managed venvs that used the old one (same `pip check`-gated path as `venv upgrade`), and only then rewrites matching global/local version-file lines. If the old patch holds something a snapshot cannot reproduce faithfully (a local build such as `torch+cu126`, a URL/VCS or editable install) or the restore fails, the packages are not carried, the new runtime is left clean, the pins and the old runtime stay where they are, and the item is reported as partial: a pin must never move to a runtime without its packages. It never crosses a minor line (use `venv upgrade` for 3.14 to 3.15), skips PyPy, free-threaded and pre-release installs, and keeps the old runtime unless `--remove-old` is given and nothing depends on it. If Enchi has built an OpenSSL 3.5 of its own for an old release (see [A build that fails](INSTRUCTIONS.md#a-build-that-fails)), it is moved to the newest 3.5 patch release too. `--check` (alias `--dry-run`) only reports. Project `.venv` directories and `.python-version` files in other folders are not touched.
- `enchi migrate [--from <dir>] [--to <dir>] [--apply] [--rollback] [--cleanup] [--no-compat-link] [--no-cache] [--skip <name>] [--json]` — Prints a plan unless `--apply` is given. For a pyenv-native folder (`~/.pyenv`) it moves to `~/.enchi`: runtimes are reinstalled, managed venvs rebuilt and checked with `pip check`, settings and the cache copied, the shell rewired last, and the old folder kept as `<root>.pre-enchi` behind a link; `--rollback` undoes it and `--cleanup` removes the backup. For a pyenv or pyenv-win install it makes the same CPython/PyPy versions and environments in Enchi and only reads pyenv (`--from` points at an unusual location). See docs/MIGRATING.md.
- `enchi uninstall <version>` — Remove an installed version.

### Names from other tools

| You type | Enchi runs |
| --- | --- |
| `enchi list`, `enchi ls` | `enchi versions` |
| `enchi search` | `enchi available` |
| `enchi remove`, `enchi rm` | `enchi uninstall` |
| `enchi run` | `enchi exec` |

A mistyped command is answered with the closest one.

### Introspection

- `enchi version` — Show the current active Python version and its origin.
- `enchi versions` — List all installed Python versions.
- `enchi which <command>` — Show the full path to an executable (e.g., `pip`).
- `enchi whence <command>` — List all Python versions that contain the given executable.

## Automation: `--json` and `--dry-run`

The commands you would script accept `--json`; shell-integration commands (`init`, `shell`, `activate`, `exec`, `completions`) print what the shell needs and have no JSON form. Commands with a natural data shape print it directly (`status`, `doctor`, `versions`, `available`, `venv list|info`, `pip list|outdated|check|update-all`, `upgrade`). Everything else prints one result document:

```json
{
  "schema": "enchi.result/1",
  "command": "uninstall",
  "ok": true,
  "exit_code": 0,
  "dry_run": false,
  "data": { },
  "output": ["enchi: 3.12.0 uninstalled"],
  "errors": []
}
```

- `ok` and `exit_code` match the process exit status; stderr stays empty in JSON mode, so parse stdout only.
- `output` is the text the command would have printed; `data` carries typed values where there are any (`root` and `which` give `path`, `global`/`local` give `versions`, `prefix` gives `paths`, `config get` gives `value`).
- **Machine mode never prompts.** A destructive command (`uninstall`, `venv delete`, `venv upgrade`) refuses with a clear error unless you pass `--force` (or use `--dry-run`); `self-update` and `self-uninstall` need `--yes`.
- **Deleting environments is asked for by name.** `uninstall` refuses a runtime that managed venvs are built on; `--force` only skips the prompt, and `--remove-venvs` deletes those venvs and their packages. A venv that holds other files, and a runtime with environments inside it (`versions/<v>/envs`), are never deleted.
- `--dry-run` validates and prints what would happen without changing anything, on `install`, `uninstall`, `upgrade` (`--check`), `venv create|delete|rename|upgrade`, `pip install|update|update-all`, `self-install` and `self-uninstall` (including `self-uninstall --system` on macOS). A dry run applies the same safety checks as the real command, so a plan that succeeds is one the real command accepts.

- Colour is added to human output only on an interactive terminal. Pipes, redirects and `--json` always get plain text, and `NO_COLOR` (or `CLICOLOR=0`, or `TERM=dumb`) turns it off everywhere.

Combine them for agents: `enchi uninstall 3.12.10 --dry-run --json`, then the same line with `--force` instead of `--dry-run`.
## Native Power Features

### Managed Virtual Environments (`venv`)

Enchi has built-in, first-class support for managed venvs.

- `enchi venv create [version] <name>` — Create a named venv under the managed root. Without a version it uses the Python selected in this folder.
- `enchi venv list` — List all managed venvs.
- `enchi venv info <spec>` — Show details for a managed venv.
- `enchi venv use <name>` — Assign local (default) or global selection to a managed venv spec. This writes a version file; it does not activate a shell session.
- `enchi venv rename <spec> <new-name>` — Rename a managed venv.
- `enchi venv delete <spec>` — Remove a managed venv.
- `enchi venv upgrade <spec> <new_runtime>` — Migrate a managed venv to another installed runtime. A prefix such as `3.15` resolves to the newest installed `3.15.x`. Snapshots `pip freeze --all` requirements, tries exact restoration first, then retries ordinary version pins as lower bounds when the target Python rejects them. Direct/VCS/editable requirements remain intact. The staged environment must pass `pip check`; only then is the old environment removed and the replacement activated. `--force` only skips the prompt. A venv of the same name already on the new runtime is left alone unless you add `--replace` (it is kept as a rollback until the migration succeeds). A venv that holds files of yours besides the environment is never deleted or replaced. Use `--set-local` to write the final managed-venv spec into the current directory's `.python-version`.
- `enchi local <version>/envs/<name>` — Bind a project to a managed venv by writing it to `.python-version`.

### Pip Package Management & Diagnostics (`pip`)

Enchi includes a conflict-safe `pip` integration. `list`, `outdated` and `check` use the version or venv selected in this folder when no target is given.

* `enchi pip list [target] [--json]` — List installed third-party libraries and versions inside a runtime version or managed venv target.
* `enchi pip outdated [target] [--json]` — Check PyPI for available upgrades. JSON objects are `{name, version, latest_version}`.
* `enchi pip check [target] [--json]` — Run `pip check` for broken requirements.
* `enchi pip precheck <target> -r <requirements>` — Statically resolve a local file or HTTPS URL and report conflicts before install. Pip option lines (`-r`, `--index-url`, …) and unparseable versions fail closed.
* `enchi pip analyze <target> [dir]` — Scan Python sources for third-party imports missing from the target environment.
* `enchi pip install <target> [-r requirements.txt]` — Idempotently install packages from a local file path or remote HTTPS URL (GitHub blob paths are translated to raw). `http://` is rejected.
* `enchi pip update <target> [--all] [packages...]` — Upgrade named packages, optional `name==version` pins, or every outdated package with `--all`. Outdated `pip` is upgraded first. `--all` fails closed if the outdated scan cannot run.

```text
enchi pip outdated 3.14.7/envs/api --json
enchi pip update 3.14.7/envs/api certifi cryptography
enchi pip update 3.14.7/envs/api certifi==2026.7.22
enchi pip update --all 3.14.7/envs/api
```

`pip_outdated` JSON is `{name, version, latest_version}`. There is no "submit this JSON blob" command: copy names or pins into `pip update`, or use `--all`.

* `enchi pip update-all [--dry-run] [--runtimes | --venvs] [--allow-conflicts] [--include-held] [--json] [only...]` — Update outdated packages in every installed runtime and managed venv in one pass (or only the runtimes, venv specs, or venv names you list). After each environment, `pip check` runs; if the update left more broken requirements than before, the touched packages are pinned back and that environment is reported as `rolled back` (the rest continue). Exit code is non-zero if any environment failed or was rolled back. Progress goes to stderr, results to stdout. **Held back by default:** a package whose installed version has a local label (`torch 2.14.1+cu126`: a build from another index, chosen on purpose, such as a CUDA build for an older GPU) and the dependencies such a package pins to an exact version. PyPI's newest `torch` is a different CUDA build and `pip check` cannot tell, so these are listed as `held back` and left alone; `--include-held` updates them anyway, and `enchi pip update <target> <package>` updates one explicitly. `enchi pip update --all` holds the same set.

### Install, Update & Uninstall

- `enchi self-install` — Install the `enchi`, `enchi-mcp`, and (when present) `enchi-gui` binaries that sit next to this executable into a portable root; wire up the shell profile (one delimited block), Windows user PATH, shims, and desktop launcher; run sanity checks. Re-run from an installed copy to repair shell integration. Key options: `--install-root`, `--shell`, `--update-shell-profile <bool>`, `--add-to-user-path <bool>`, `--refresh-shims <bool>`, `--yes`, `--force`, `--lang`.
- `enchi self-update [--check] [--yes] [--force] [--tag vX.Y.Z]` — Download and verify the release bundle, then run its `self-install` to swap binaries in place.
- `enchi agent-skills [--agent <name|all>] [--scope user|project] [--repo-url <url>]` — Install the Enchi skill for Cursor, Kiro, Copilot, Gemini CLI, Antigravity, Claude Code, and more. The skill is compiled into the binary, so no clone or network is needed; URL-based agents use the public repository (or `--repo-url`).
- `enchi self-uninstall [--yes] [--remove-data] [--keep-shell-integration] [--dry-run]` — Remove Enchi, its shell-profile block, and Windows PATH entries. Installed Pythons, virtual environments, caches and settings stay unless you add `--remove-data`. Only files Enchi can identify as its own are deleted; hooks, plugins and anything else are kept and listed.

### Diagnostics & Self-Healing

- `enchi doctor` — Run a suite of health checks to verify your installation, PATH, and platform prerequisites.
  - **Android/Termux Auditing:** On Termux environments, the doctor will automatically audit the state of required compiler toolchains (`clang`, `make`, `pkg-config`) and system header libraries (`libffi`, `openssl`, `readline`, `ncurses`) and Termux's `libandroid-posix-semaphore` (without it `multiprocessing` cannot create locks).
- `enchi doctor --fix` — Attempt to automatically resolve common configuration issues and self-heal missing Termux build dependencies via automated package installation (`pkg install ...`). On Linux and macOS it installs the system packages Python needs to compile (apt, dnf, yum, pacman, zypper, apk, or Homebrew); `enchi install` offers the same before a build. On Windows, `--fix` (and GUI Self-Healing) removes App Installer `python.exe` / `python3.exe` stubs from `%LOCALAPPDATA%\Microsoft\WindowsApps` when those stubs sit ahead of enchi shims. That is the functional fix; Windows does not expose a public API to flip the Settings toggles. Turning **App Installer python.exe** and **python3.exe** off in Settings is optional and only prevents Windows from recreating the stubs. Windows 11: Settings > Apps > Advanced app settings > App execution aliases (`ms-settings:advanced-apps`). Windows 10: Settings > Apps > App execution aliases.
- `enchi preflight` / `enchi environment` — Report OS, toolchain, and source-build readiness before compiling Python.

## Shell Integration

To enable shims and the `enchi` shell function, add the following to your shell profile:

### Windows (PowerShell Profile)

```powershell
$__enchi_init = (enchi init - pwsh) -join "`n"
if ($__enchi_init) { Invoke-Expression $__enchi_init }
```

### Bash (`~/.bashrc`)

```bash
eval "$(enchi init - bash)"
```

### Zsh (`~/.zshrc`)

```bash
eval "$(enchi init - zsh)"
```

### Fish (`~/.config/fish/config.fish`)

```fish
enchi init - fish | source
```

---

For the full technical details on how shims and version resolution work, see [ARCHITECTURE.md](./ARCHITECTURE.md).
