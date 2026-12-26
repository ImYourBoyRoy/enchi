#!/data/data/com.termux/files/usr/bin/bash
# ./scripts/smoke-termux.sh
# Purpose: prove Enchi works inside Termux: HTTPS, doctor --fix, a real CPython build, shims,
#   a managed venv, pip, and the Termux package names Enchi prints.
# How to run (inside Termux, on a phone or in the termux/termux-docker image):
#   bash scripts/smoke-termux.sh <dir with enchi and enchi-mcp> [version]
# Inputs: a directory holding Android builds of enchi and enchi-mcp; the Python version to build
#   (default 3, the newest release).
# Outputs: one "ok" line per check; exits non-zero at the first failure.
# Notes: installs into a throwaway root under $TMPDIR and removes it afterwards; missing Termux
#   packages are really installed. Building CPython takes minutes: KEEP=1 keeps the root, and
#   WORK=<that directory> runs the checks again on it without rebuilding.
set -euo pipefail

BUNDLE="$(cd "${1:?usage: smoke-termux.sh <binary-dir> [version]}" && pwd)"
VERSION="${2:-3}"
case "${PREFIX:-}" in *com.termux*) ;; *) echo "run this inside Termux" >&2; exit 2 ;; esac

if [ -n "${WORK:-}" ]; then KEEP=1; else WORK="$(mktemp -d "${TMPDIR:-$PREFIX/tmp}/enchi-smoke-XXXXXX")"; fi
cleanup() { [ "${KEEP:-0}" = 1 ] && echo "kept $WORK" || rm -rf "$WORK"; }
trap cleanup EXIT
export HOME="$WORK/home" ENCHI_ROOT="$WORK/root"
unset PYENV_ROOT PYENV_VERSION ENCHI_VERSION
mkdir -p "$HOME" "$WORK/project"

ok() { echo "ok   $*"; }
fail() { echo "FAIL $*" >&2; exit 1; }

# Self-install from a bundle, as install.sh does.
"$BUNDLE/enchi" self-install --source-dir "$BUNDLE" --install-root "$ENCHI_ROOT" --shell bash --yes >"$WORK/install.log" 2>&1 \
  || { cat "$WORK/install.log"; fail "self-install"; }
export PATH="$ENCHI_ROOT/shims:$ENCHI_ROOT/bin:$PATH"
enchi version-name >/dev/null && enchi-mcp guide >/dev/null
ok "self-install"

# HTTPS needs a certificate source that works without Android's Java runtime.
rm -rf "$ENCHI_ROOT/cache"
enchi available 3 | grep -q '3\.' || fail "could not list versions over HTTPS"
ok "HTTPS to python.org"

# `doctor --fix` must install packages by the names Termux really uses.
enchi doctor --fix --force >"$WORK/doctor.log" 2>&1 \
  || { cat "$WORK/doctor.log"; fail "doctor --fix"; }
! enchi doctor | grep '^\[WARN\] termux-' || fail "doctor still reports missing Termux packages"
ok "doctor --fix"

cd "$WORK/project"
enchi use "$VERSION" >"$WORK/use.log" 2>&1 || { tail -40 "$WORK/use.log"; fail "enchi use $VERSION"; }
[ -f .python-version ] || fail "enchi use did not write .python-version"
hash -r
[ "$(command -v python)" = "$ENCHI_ROOT/shims/python" ] || fail "python is $(command -v python), not the shim"
found="$(python --version)" || fail "the python shim does not run"
ok "enchi use $VERSION -> $found"

# Each of these is a module CPython silently leaves out when a library or configure answer is wrong.
python - <<'PY' || fail "standard library check"
import bz2, ctypes, curses, dbm, hashlib, lzma, multiprocessing, readline, sqlite3, ssl, subprocess, sys, time, urllib.request, uuid, zlib
from multiprocessing import shared_memory
multiprocessing.Lock()
block = shared_memory.SharedMemory(create=True, size=16)
block.close(); block.unlink()
assert subprocess.check_output("echo shell", shell=True) == b"shell\n"
assert time.strftime("%Y") and sqlite3.connect(":memory:").execute("select 1").fetchone() == (1,)
if sys.version_info >= (3, 14):
    import compression.zstd
urllib.request.urlopen("https://pypi.org/simple/pip/", timeout=30).read(1)
PY
ok "standard library, processes and HTTPS from Python"

# A program that pip installs must work at once, and terminals opening together must stay quiet.
pip install -q --disable-pip-version-check cowsay || fail "pip install through the shim"
hash -r
cowsay -t moo | grep -q moo || fail "a command installed by pip has no working shim"
for n in 1 2 3 4 5 6; do
  bash --norc -c 'eval "$(enchi init - bash)"' >"$WORK/start.$n" 2>&1 &
done
wait
[ -z "$(cat "$WORK"/start.*)" ] || { cat "$WORK"/start.*; fail "opening terminals printed something"; }
enchi rehash | grep -q 'up to date' || fail "the shims were not up to date"
ok "shims"

enchi venv create smoke >"$WORK/venv.log" 2>&1 || { tail -20 "$WORK/venv.log"; fail "venv create"; }
enchi venv list | grep -q smoke || fail "venv not listed"
"$(enchi venv info smoke --json | python -c 'import json,sys; print(json.load(sys.stdin)["python_path"])')" -m pip install -q packaging \
  || fail "pip install inside the venv"
ok "managed venv and pip"

enchi venv delete --force smoke >/dev/null
if [ "${KEEP:-0}" != 1 ]; then
  enchi uninstall --force "$(enchi latest "$VERSION")" >/dev/null
  ok "uninstall"
fi
echo "All Termux checks passed."
