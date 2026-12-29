# Enchi — Agent Instructions

Repo-local rules for AI agents working on **Enchi** or using it to manage Python on a workstation/project.

## Read first (in order)

1. `README.md` — product overview and install entry points
2. `docs/INSTRUCTIONS.md` — full install, shell init, workflows, troubleshooting
3. `docs/MCP.md` — **agent-facing** MCP tools and recommended tool order
4. `docs/CLI.md` — human CLI reference
5. `docs/ARCHITECTURE.md` — Rust crate layout when changing code
6. `docs/cursor-setup.md` — install this repo's Cursor skill

## Instruction precedence

1. Explicit user request
2. This `AGENTS.md`
3. `docs/MCP.md` for environment/runtime tasks (prefer MCP over shell guessing)
4. `README.md` / `docs/INSTRUCTIONS.md`
5. Tool defaults

## When working ON this repo (Rust / packaging)

- Supported platforms: **Windows**, **Linux**, and **macOS**. Exercise install and resolution on the OS you touch. Android is supported through Termux (ARM64 bundle, CPython built on the phone).
- Use `cargo xtask` for release/dev automation (`bundle`, `check`, `policy`, `package`, `python`, `release`, `sync-known-versions`, `version-check`, `set-version`, `doctor`, `gui`, `new-locale`, `install-hooks`) and `scripts/dev-cargo.ps1` for Windows target selection.
- Install, update, and uninstall logic lives in Rust (`crates/enchi-core/src/installer/`, exposed as `enchi self-install` / `self-update` / `self-uninstall`). `install.sh`/`install.ps1` only download, verify, and run it — do not add install logic to scripts.
- **Never delete a person's data.** Recursive deletes go through `crates/enchi-core/src/removal.rs` (`remove_tree`, `remove_venv`, `SetAside`); what Enchi may delete in an install root is listed in `installer/owned.rs`, and anything not listed stays. Delete only what can be identified as Enchi's, never a whole root, never through a link; replace by setting aside, not by deleting first. Do not call `fs::remove_dir_all` on a path a person could have put files in. A new delete needs a test with a user file next to it.
- Every install path must ship **both** `enchi` and `enchi-mcp` (release bundles are built by `cargo xtask bundle`).
- Enchi ships nothing named `pyenv`: no command, alias, shell function, variable, archive or package. pyenv and pyenv-native are only read or migrated, and only after the user sees a plan and confirms. Knowledge about other installs lives in `crates/enchi-core/src/pyenv.rs` and `migrate/`. The old name survives only where an upgrade needs it: package `Replaces`/`Obsoletes: pyenv-native`, the Windows setup and macOS package finding an old install, and reading old manifest/receipt files. Never install into a pyenv folder.
- Naming lives in `crates/enchi-core/src/brand.rs` and `xtask/src/brand.rs`. The GitHub repository is `imyourboyroy/enchi` (renamed from `pyenv-native`; old installs still reach it through the redirect, so never create another repository called `pyenv-native`). The name is one constant in each of those files, plus the defaults in `install.sh` (`DEFAULT_GITHUB_REPO`), `install.ps1` (`-GitHubRepo`), and `python-package/src/enchi_bootstrap/github.py`.
- System packages for building Python come only from `preflight/linux.rs` (Linux), `BREW_PACKAGES` (macOS) and `TERMUX_REQUIREMENTS`; install them only through `install_build_packages`, which never writes to a protocol's standard streams.
- Shims: starting a shell must print nothing and never fail because another one is starting. After anything that adds or removes commands, call `rehash_shims` or `rehash_after_change`. Every shell's init code defines an `enchi` function (`scripts/smoke-shells.sh`), except CMD, which gets `enchi-shell` / `enchi-activate` / `enchi-deactivate` macros because CMD re-parses a macro's arguments. A `system` lookup must skip every directory that holds Enchi shims (`holds_enchi_shim`), or it runs itself forever.
- Android rules: Termux package names come only from `TERMUX_REQUIREMENTS` (`crates/enchi-core/src/preflight/android.rs`); never assume `/tmp`, `/bin/sh`, or `/usr/bin/env` exists; use `enchi_core::current_exe()`, not `std::env::current_exe()` (Termux may start programs through Android's linker). Check changes with `scripts/smoke-termux.sh` inside Termux (CI job `termux-functional`).
- `enchi --help` must stay within 22 lines; `enchi --help --full` lists everything (`crates/enchi-cli/src/help.rs`). A new visible command needs an entry in its `SECTIONS`, a `CommandDoc`, and a `cli-<name>-about` message in every locale.
- Run `cargo test` in affected crates before claiming success.
- Do not break the version-selection precedence: shell → local `.python-version` → parents → global → system.
- Enchi installs CPython and PyPy only; there is no `python-build` backend.
- CPython install catalogs are live. Read `https://www.python.org/ftp/python/` (24h cache). The compiled `crates/enchi-core/data/known_versions.txt` is only the base seed. Publisher caches merge new names into `ENCHI_ROOT/cache/metadata/known_versions.txt` and do not rewrite the shipped seed. Windows CPython still uses NuGet, and PyPy still uses the PyPy version manifest.
- The install root is `ENCHI_ROOT`, a pyenv-native install's existing `~/.pyenv`, or `~/.enchi`. Managed venvs live under `<root>/venvs/<runtime>/<name>`; prefer `enchi venv` over ad-hoc `.venv` when documenting agent flows.

## When USING Enchi on another project

1. **Prefer `enchi-mcp` tools** when MCP is configured (`get_toolkit_guide` → `resolve_project_environment` → `ensure_runtime` → `ensure_project_venv`).
2. If MCP is unavailable, use CLI: `enchi use`, `enchi local`, `enchi install`, `enchi venv create`, `enchi which python`.
3. Never `pip install` into an unknown global Python without resolving the active interpreter first.
4. On Windows, use **PowerShell 7+ (`pwsh`)**; run `enchi doctor` when PATH/shim issues appear.
5. Orientation blob for smaller models: `enchi-mcp guide` (JSON).

## Verification before completion

- `enchi version` / `enchi which python` match intended runtime
- Project `.python-version` or managed venv spec is set when required
- `enchi doctor` clean or known warnings documented
- For code changes: `cargo test` passes in touched crates

## Do not

- Assume bash `pyenv` install docs apply (this is a separate native tool).
- Skip checksum verification on release bundles.
- Add secrets to docs or committed config.
- Use `pip install` globally as a substitute for `enchi install`.

## Cursor skill

Install (all agents): see [docs/agent-skills/README.md](docs/agent-skills/README.md)

```text
Install the agent skills from https://github.com/imyourboyroy/enchi
```

```bash
enchi agent-skills --agent all
```

Skill name: **enchi**
