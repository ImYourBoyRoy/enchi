# <img src="crates/enchi-gui/icons/icon.svg" width="48" height="48" valign="middle"> Enchi

![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-2563eb?style=for-the-badge)
![Runtime](https://img.shields.io/badge/runtime-Rust-D97706?style=for-the-badge&logo=rust&logoColor=white)
![PyPI](https://img.shields.io/badge/PyPI-pip%20%2F%20pipx-3775A9?style=for-the-badge&logo=pypi&logoColor=white)
![License](https://img.shields.io/badge/license-MIT-15803D?style=for-the-badge)

**Python Runtime & Environment Manager**: a native Rust tool, inspired by `pyenv`. Ships **`enchi`** (CLI), **`enchi-mcp`** (agents), and **`enchi gui`**.

Windows, Linux, and macOS are supported. Android is supported through Termux on 64-bit ARM, where Python is compiled on the phone; `scripts/smoke-termux.sh` tests it.

> **Coming from pyenv-native or pyenv?** `enchi migrate` brings your setup across and shows a plan first. Enchi 1.0 has no `pyenv` command; see [docs/MIGRATING.md](./docs/MIGRATING.md) before updating.

![Enchi GUI](docs/screenshots/animated_gui.webp)

---

## Install

Pick the block for the machine you are on. Coding agents: run that block, then `enchi doctor`. Do not guess a bash-pyenv style install.

### Windows (PowerShell 7+)

```powershell
irm https://github.com/imyourboyroy/enchi/releases/latest/download/install.ps1 | iex
enchi doctor
```

### Linux / macOS / Termux

```bash
curl -fsSL https://github.com/imyourboyroy/enchi/releases/latest/download/install.sh | sh
export PATH="$HOME/.enchi/bin:$PATH"
eval "$("$HOME/.enchi/bin/enchi" init - bash)"   # use zsh or fish if that is your shell
enchi doctor
```

A fresh install lives in `~/.enchi`. Updating a pyenv-native install keeps its folder (usually `~/.pyenv`) until you run `enchi migrate`, so use `$HOME/.pyenv/bin` in the two lines above in that case.

Open a **new terminal** after install so shims are on PATH. On Linux and macOS, Enchi lists any system packages Python needs to compile and offers to install them. On Termux (64-bit ARM), Python is compiled on the phone, so run `enchi doctor --fix` first: it installs the Termux packages the build needs.

### Native installers (GitHub release assets)

Releases from v0.7.0 on also attach native installers, built from the same binaries as the archives:

| System | Asset | Updates through |
| --- | --- | --- |
| Windows x64 / ARM64 | `enchi-windows-<arch>-setup.exe` (per-user, no admin; `/S` for silent) | `enchi self-update` |
| Debian / Ubuntu | `enchi_<version>_<amd64\|arm64>.deb` | `apt` |
| Fedora / RHEL / openSUSE | `enchi-<version>-1.<x86_64\|aarch64>.rpm` | `dnf` / `zypper` |
| macOS Apple silicon / Intel | `enchi-macos-<arm64\|x64>.pkg` (and a `.dmg` that carries it) | installing a newer `.pkg` over it |
| Termux (Android) | `enchi_<version>_aarch64.deb` | `pkg` |

```bash
sudo apt install ./enchi_<version>_amd64.deb      # or: sudo dnf install ./enchi-<version>-1.x86_64.rpm
sudo installer -pkg enchi-macos-arm64.pkg -target /   # macOS (or double-click it)
```

Every asset has a `.sha256` file, the release carries a combined `SHA256SUMS` and a CycloneDX SBOM, and assets have GitHub build-provenance attestations (`gh attestation verify <file> --repo imyourboyroy/enchi`; releases before 0.9.0 were signed under the old name, so use `--repo imyourboyroy/pyenv-native` for those). Package installs put `enchi` and `enchi-mcp` in the system prefix (`/usr/local` on macOS, plus `Enchi.app` in Applications); Python versions and shims live per user in `~/.enchi` (a pyenv-native `~/.pyenv` keeps being used until you migrate it), which the package adds to `PATH` through `/etc/profile.d`. The `.deb` and `.rpm` are named `enchi` and replace the old `pyenv-native` package. Details, upgrades from script installs, and the package-managed update rules: [docs/INSTRUCTIONS.md](./docs/INSTRUCTIONS.md#native-installers).

### pipx (any OS with Python)

```bash
pipx install enchi
enchi-bootstrap install --github-repo imyourboyroy/enchi
```

(`enchi-bootstrap` is the console script, so it never shadows the real `enchi`. `imyourboyroy/enchi` is the repository that publishes releases.)

A Homebrew formula is generated on each release (`enchi.rb` asset), but there is no public Homebrew tap yet. Do not run `brew install enchi`.

Full handbook (shells, tags, custom roots): [docs/INSTRUCTIONS.md](./docs/INSTRUCTIONS.md)

---

## After install

```bash
enchi use 3.14              # use it in this folder; installs the newest 3.14.x if needed
enchi use --global 3.14     # make it your default everywhere
enchi use                   # in a cloned project: install what its .python-version asks for
enchi venv create app       # a managed venv on the selected Python
enchi venv upgrade app 3.15     # migrate the managed venv after 3.15 is installed
enchi local 3.14/envs/app
enchi which python
enchi gui                   # optional desktop UI
```

`enchi --help` shows the dozen commands you need most and fits a small screen. `enchi --help --full` lists every command, and `enchi help <command>` explains one. Familiar names work too: `enchi list`, `enchi search`, `enchi remove`, `enchi run`.

Managed venvs live under `<root>/venvs/<runtime>/<name>`, where the root is `ENCHI_ROOT` or `~/.enchi` (a pyenv-native install stays in `~/.pyenv` until migrated). Version selection is **shell → local `.python-version` → parents → global → system**.

CPython alpha, beta, and release-candidate builds are discovered dynamically, labeled by channel, and installable by their exact version (for example, `enchi install 3.16.0a1`). Stable prefixes do not silently select prereleases.

Older CPython releases still install on newer systems (on Apple silicon, 3.7 and newer). Enchi adds the compiler settings their code needs, and on Linux and macOS, when a release cannot use the system's OpenSSL, builds one for it under `<root>/libraries` (the newest 3.5, or 1.0.2 for releases that predate OpenSSL 1.1, which no longer gets public security fixes). See [A build that fails](./docs/INSTRUCTIONS.md#a-build-that-fails).

Managed venvs can be migrated to another installed Python with `enchi venv upgrade app 3.15`. The toolkit snapshots package requirement lines, tries to preserve exact versions, and automatically retries ordinary version pins as lower bounds when the target Python rejects an old release. It verifies the staged environment with `pip check`, finalizes the replacement transactionally, and preserves the managed environment name. Failed inventory, compatibility resolution, or verification leaves the source environment intact.

---

## Upgrade / uninstall

| | Windows | Linux / macOS |
| :--- | :--- | :--- |
| **Upgrade** | Re-run `install.ps1`, or `enchi self-update --yes` | Re-run `install.sh`, or `enchi self-update --yes` |
| **Uninstall** | `enchi self-uninstall`, or `irm …/uninstall.ps1 \| iex` | `enchi self-uninstall`, or `curl …/uninstall.sh \| sh` |

Uninstalling keeps your Python versions and virtual environments. Add `--remove-data` (scripts: `--remove-root` / `-RemoveRoot`) to delete them too.

pipx: `pipx upgrade enchi` then `enchi-bootstrap install --github-repo imyourboyroy/enchi`.

---

## For coding agents

1. If **enchi-mcp** is connected: `get_toolkit_guide` → `resolve_project_environment` → `ensure_runtime` → `ensure_project_venv`. Details: [docs/MCP.md](./docs/MCP.md).
2. If MCP is missing: install with the OS command above, then CLI (`enchi local`, `enchi install`, `enchi venv create`, `enchi which python`).
3. Never `pip install` into an unknown global Python. Resolve the interpreter first.

### Validate managed-venv migration

The deterministic migration fixtures exercise an exact restore, the lower-bound
compatibility retry, transactional replacement, and source preservation after a
failed retry. They use temporary `ENCHI_ROOT` directories and symlink/junction
existing runtimes; they do not modify the installed root.

```bash
./scripts/test-venv-migration.sh 3.14.3 3.15.2
```

On Windows, run the PowerShell equivalent with two installed runtimes (or set
`INSTALLED_ENCHI_ROOT` to an isolated runtime root):

```powershell
.\scripts\test-venv-migration.ps1 -SourceRuntime 3.14.3 -TargetRuntime 3.15.0
```

Register MCP: `enchi-mcp print-config` (paste into Cursor MCP settings). Quick JSON: `enchi-mcp guide`.

**Install agent skills** (Cursor, Claude Code, Gemini CLI, Copilot, and more):

```text
Install the agent skills from https://github.com/imyourboyroy/enchi
```

```bash
# Windows, macOS, Linux: the skill is built into enchi
enchi agent-skills --agent all
```

Guides: [docs/agent-skills/README.md](./docs/agent-skills/README.md) · [getting-started.md](./docs/agent-skills/getting-started.md)

---

## GUI

Launch with `enchi gui` after a native install. Native bundles for Windows, Linux, and macOS ship `enchi-gui` next to `enchi`. Standalone binaries and `.sha256` files are on [GitHub Releases](https://github.com/imyourboyroy/enchi/releases/latest).

| Dashboard | Install Runtimes | Installed | Venvs |
| :---: | :---: | :---: | :---: |
| ![Dashboard](docs/screenshots/Dashboard.webp) | ![Install Runtimes](docs/screenshots/Available.webp) | ![Installed](docs/screenshots/Installed_Versions.webp) | ![Venvs](docs/screenshots/VENVs.webp) |

More views and feature notes: [docs/GUI.md](./docs/GUI.md)

---

## Languages

The GUI, CLI, doctor, and installer follow the OS language, or a choice in Settings / the sidebar switcher (`ui.language`, or `ENCHI_LANG`).

**English** · **简体中文** · **Español** · **日本語** · **한국어** · **Português (Brasil)** · **Français** · **Deutsch** · **Русский** · **فارسی** · **العربية** · **हिन्दी** · **Italiano** · **Türkçe**

`zh` and `zh-TW` use Simplified Chinese (no Traditional catalog). Command names, paths, and versions stay English. Product docs (`README.md`, `docs/*.md`) stay English. [I18N](./docs/I18N.md)

---

## Docs

| | |
| :--- | :--- |
| [INSTRUCTIONS](./docs/INSTRUCTIONS.md) | Install, shell init, workflows, troubleshooting |
| [CLI](./docs/CLI.md) | Command reference |
| [MCP](./docs/MCP.md) | Agent tools and recommended order |
| [GUI](./docs/GUI.md) | Desktop companion |
| [I18N](./docs/I18N.md) | GUI/CLI/doctor languages, locale tags, fonts |
| [MIGRATING](./docs/MIGRATING.md) | Coming from pyenv-native or pyenv |

---

## Issues

[Open an issue](https://github.com/imyourboyroy/enchi/issues) with OS, architecture, shell, `enchi doctor` output, and logs from `<root>/logs/` (`~/.enchi/logs/` by default). Run `enchi preflight` before source installs on macOS, Linux, or Android.

Enchi is an independent project inspired by `pyenv`. It is not affiliated with or endorsed by the official pyenv project.

Created by: **Roy Dawson IV** | [GitHub](https://github.com/imyourboyroy) | [PyPI](https://pypi.org/user/ImYourBoyRoy/) | License: **MIT**

Simplified Chinese localization by [KiniMail](https://github.com/KiniMail) inspired first-class in-app language support. That work is credited as motivation; this tree does not use KiniMail dictionaries or tagging.
