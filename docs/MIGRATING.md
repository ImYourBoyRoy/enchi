# Coming from pyenv-native or pyenv

Enchi is the new name of pyenv-native. **Enchi 1.0 no longer installs, ships, or calls anything named
`pyenv`.** What remains is the way in: `enchi migrate` brings an existing pyenv-native or pyenv setup
across, after showing you a plan.

## Updating from pyenv-native

A pyenv-native install updates through version 0.10.0, which still publishes the old file names:

```text
pyenv self-update --tag v0.10.0
enchi self-update
```

- **Run both commands.** Releases from 1.0.0 publish only `enchi-*` files, so a plain
  `pyenv self-update` on an old install reports that it cannot find its download.
- **macOS `.pkg` installs** cannot update themselves: open `enchi-macos-<arch>.pkg` from the latest
  release. It removes the old `pyenv` commands and `Pyenv Native.app`.
- **`.deb` / `.rpm` installs:** install the `enchi` package; it replaces `pyenv-native`.
- **Windows:** run `enchi-windows-<arch>-setup.exe`; it upgrades the install it finds.
- **PyPI:** `pip install enchi`, then `enchi-bootstrap install --github-repo imyourboyroy/enchi`.
  The `pyenv-native` package stops at 0.10.0.

## What changes in 1.0

Update anything of your own that uses the left column.

| Before | Now |
| --- | --- |
| `pyenv ...` | `enchi ...` (there is no `pyenv` command, shell function or alias) |
| `pyenv-mcp` in MCP configs | `enchi-mcp` (run `enchi-mcp print-config`) |
| `pyenv shell` / `activate` in CMD | `enchi-shell` / `enchi-activate` |
| `PYENV_ROOT`, `PYENV_VERSION`, `PYENV_*` | `ENCHI_ROOT`, `ENCHI_VERSION`, `ENCHI_*` |
| `PYENV_NATIVE_RELEASE_BASE_URL` | `ENCHI_RELEASE_BASE_URL` |
| `PYENV_NATIVE_BOOTSTRAP_*` | `ENCHI_BOOTSTRAP_*` |
| Plugin commands `pyenv-<name>` | `enchi-<name>` |
| Hook folders `pyenv.d` | `enchi.d` (the update renames `<root>/pyenv.d`) |
| `install.python_build_path` | removed (see below) |

- **Hooks** run as plain scripts. Calls to the old helper functions (`before_install`,
  `after_install`, `before_uninstall`, `after_uninstall`) must be removed from them.
- **Enchi installs CPython and PyPy.** It no longer drives pyenv's `python-build`, so other
  families (Anaconda, GraalPy, Jython and so on) cannot be installed. Ones you already have keep
  working.
- **Shell profile:** `enchi init` writes the new block. Delete any `pyenv init` lines of your own.

## Your pyenv-native folder (`~/.pyenv`)

An install that lives in `~/.pyenv` keeps working there. Nothing moves until you ask.
`enchi doctor` reminds you, and the desktop app offers it on the Dashboard.

```text
enchi migrate                 # the plan: what is reinstalled, rebuilt, copied or left behind, and why
enchi migrate --apply         # do it
enchi migrate --rollback      # undo it: restore the old folder and point the shell back at it
enchi migrate --cleanup       # reclaim the space once you are happy
```

- **Runtimes are installed again** in `~/.enchi` (a source build bakes its path into itself) and
  **managed venvs are rebuilt** from a snapshot of their packages; each must pass `pip check`.
  `config.toml`, hooks and the download cache are copied (`--no-cache` skips the cache). The shell
  profile and shims are pointed at the new folder last.
- **Nothing is deleted.** The old folder is renamed to `~/.pyenv.pre-enchi` and `~/.pyenv` becomes a
  link (a junction on Windows) to `~/.enchi`, so hard-coded paths keep working.
  `--no-compat-link` leaves the old folder where it is instead.
- **What cannot be rebuilt stays.** A venv with a package from another index (a CUDA build of
  PyTorch, say) or an editable or VCS install is reported and left, and then the old folder is not
  renamed. `--skip <runtime or venv>` leaves things behind on purpose.
- **Windows may need a second run.** Windows cannot rename the folder the running program is in, so
  the first `--apply` can stop one step short and say so. Open a new terminal and run
  `enchi migrate --apply` again to finish.
- **`--cleanup` deletes only what was replaced:** the old programs and downloads, and each runtime
  and environment that is now in `~/.enchi`. A runtime whose added packages could not be copied, or
  that has environments inside it (`versions/<v>/envs`), is kept. So are settings, hooks, plugins,
  skipped items, an environment with files of yours in it, and anything else: they stay in
  `~/.pyenv.pre-enchi` for you to delete.
- **After `--cleanup` there is no `--rollback`:** what was moved now exists only in `~/.enchi`.
- **A fixed storage path blocks the move.** If `config.toml` sets `storage.versions_dir` or
  `storage.cache_dir` to an absolute path, remove it or make it relative first.
- **Safe to interrupt.** Running `enchi migrate --apply` again resumes. If an item fails, the old
  folder and your shell profile are untouched.

## Importing from pyenv or pyenv-win

If you have pyenv (bash) or pyenv-win, Enchi can make the same Python versions and virtual
environments of its own. **It only reads the other install**: nothing there is moved, edited or
deleted, and nothing happens until you confirm.

```text
enchi migrate                  # the plan
enchi migrate --apply          # do it
enchi migrate --from <dir>     # if your pyenv is somewhere unusual
```

- CPython and PyPy versions are installed again, with the packages you had added to them.
- pyenv-virtualenv environments are rebuilt as managed venvs. A `.python-version` file that names
  one needs the form `<runtime>/envs/<name>`.
- Your global version is taken over if Enchi does not have one yet.
- Remove pyenv yourself once you are happy, including its lines in your shell profile.

`enchi self-install` never installs into a pyenv folder.

## What stays the same

- Version selection: shell, then local `.python-version`, then parent directories, then global, then
  system. Your `.python-version` files work as they are.
- Shims, the managed venv layout, and live CPython catalogs from python.org.
- Checksums (`.sha256` for every file, `SHA256SUMS` for the release) and build-provenance
  attestations.

## Troubleshooting

- `enchi: command not found` after an update: open a new terminal.
- `pyenv: command not found`: that is expected in 1.0; use `enchi`.
- Two folders, `~/.pyenv` and `~/.enchi`: `enchi migrate` shows what is only in the old one.
