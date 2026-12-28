#!/usr/bin/env bash
# ./scripts/smoke-shells.sh
# Purpose: Smoke-test POSIX shell integration for Enchi using bash and a temporary portable root.
# How to run: bash ./scripts/smoke-shells.sh [path-to-enchi]
# Inputs: Optional path to a built enchi binary. Defaults to ./target/debug/enchi relative to the repo root.
# Outputs/side effects: Creates a temporary workspace, evaluates `enchi init - bash`, and verifies that the `enchi` shell wrapper resolves `shell 3.13.12` correctly and that eight shells starting at once print nothing.
# Notes: Intended for CI smoke coverage of bash shell integration and dotted-version forwarding on Linux/macOS.

set -eu

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)"
ENCHI_EXE_INPUT="${1:-${REPO_ROOT}/target/debug/enchi}"
SMOKE_ROOT="${REPO_ROOT}/.tmp-shell-smoke-posix"
ENCHI_ROOT_PATH="${SMOKE_ROOT}/.enchi"
WORK_DIR="${SMOKE_ROOT}/work"

case "$ENCHI_EXE_INPUT" in
  /*) ENCHI_EXE="$ENCHI_EXE_INPUT" ;;
  *) ENCHI_EXE="${REPO_ROOT}/${ENCHI_EXE_INPUT#./}" ;;
esac

rm -rf "$SMOKE_ROOT"
mkdir -p "${ENCHI_ROOT_PATH}/versions/3.13.12" "$WORK_DIR"

export ENCHI_ROOT="$ENCHI_ROOT_PATH"
cd "$WORK_DIR"
eval "$("$ENCHI_EXE" init --no-rehash - bash)"

# The init code defines the `enchi` wrapper and nothing under another tool's name.
[ "$(type -t enchi 2>/dev/null)" = function ] || { printf 'The init code must define an enchi shell function\n' >&2; exit 1; }
[ "$(type -t pyenv 2>/dev/null)" != function ] || { printf 'The init code must not define a pyenv shell function\n' >&2; exit 1; }
enchi shell 3.13.12
RESULT="$(enchi version-name)"
[ "$RESULT" = "3.13.12" ] || { printf 'Expected version-name to resolve to 3.13.12 but found %s\n' "$RESULT" >&2; exit 1; }

# Terminals that open together (an editor restoring its session) must all start silently.
mkdir -p "${ENCHI_ROOT_PATH}/versions/3.13.12/bin"
for name in python pip black pytest; do
  printf '#!/bin/sh\necho %s\n' "$name" > "${ENCHI_ROOT_PATH}/versions/3.13.12/bin/$name"
  chmod +x "${ENCHI_ROOT_PATH}/versions/3.13.12/bin/$name"
done
rm -rf "${ENCHI_ROOT_PATH}/shims"
pids=""
for n in 1 2 3 4 5 6 7 8; do
  bash --norc -c 'eval "$("$1" init - bash)"' _ "$ENCHI_EXE" > "${SMOKE_ROOT}/start.$n" 2>&1 &
  pids="$pids $!"
done
for pid in $pids; do wait "$pid"; done
noise="$(cat "${SMOKE_ROOT}"/start.*)"
[ -z "$noise" ] || { printf 'Opening terminals printed:\n%s\n' "$noise" >&2; exit 1; }
[ -x "${ENCHI_ROOT_PATH}/shims/black" ] || { printf 'The shims were not created\n' >&2; exit 1; }

printf 'Bash shell smoke test passed.\n'
