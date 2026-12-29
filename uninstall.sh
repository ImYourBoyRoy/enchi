#!/usr/bin/env sh
# ./uninstall.sh
# Purpose: Remote-friendly uninstaller for Enchi (formerly pyenv-native) on Linux, macOS, and Termux.
#   Runs the installed binary's `enchi self-uninstall`, which removes the program files, shims, and
#   the shell-profile block it added.
# How to run: curl -fsSL <release>/uninstall.sh | sh -s -- --remove-root
#             sh ./uninstall.sh [--install-root <dir>] [--remove-root] [--remove-shell-profile-block <bool>]
# Inputs:
#   --install-root <dir>   Install to remove (default: $ENCHI_ROOT, else ~/.enchi,
#                          else an existing pyenv-native install at ~/.pyenv)
#   --remove-root          Also delete installed Pythons, virtual environments, and caches.
#                          Without it those are kept.
#   --remove-shell-profile-block <bool>   Pass false to leave shell integration in place.
# Notes: Needs the installed enchi binary, 1.0.0 or later (older ones can delete more than they
#   installed; update first). This script contains no uninstall logic of its own.

set -eu

INSTALL_ROOT="${ENCHI_ROOT:-}"
REMOVE_ROOT="false"
KEEP_INTEGRATION="false"

fail() { printf 'enchi: %s\n' "$*" >&2; exit 1; }

while [ "$#" -gt 0 ]; do
  case "$1" in
    --install-root) [ "$#" -ge 2 ] || fail "--install-root requires a value"; INSTALL_ROOT="$2"; shift 2 ;;
    --remove-root) REMOVE_ROOT="true"; shift ;;
    --remove-shell-profile-block)
      [ "$#" -ge 2 ] || fail "--remove-shell-profile-block requires a value"
      case "$(printf '%s' "$2" | tr '[:upper:]' '[:lower:]')" in
        0|false|no|off) KEEP_INTEGRATION="true" ;;
        1|true|yes|on) KEEP_INTEGRATION="false" ;;
        *) fail "invalid boolean '$2' for --remove-shell-profile-block" ;;
      esac
      shift 2
      ;;
    -h|--help) sed -n '2,/^set -eu/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) fail "unknown option '$1'" ;;
  esac
done

# Find the install to remove: the first of ~/.enchi and ~/.pyenv that holds a binary.
if [ -z "$INSTALL_ROOT" ]; then
  for candidate in "${HOME}/.enchi" "${HOME}/.pyenv"; do
    if [ -x "${candidate}/bin/enchi" ]; then
      INSTALL_ROOT="$candidate"
      break
    fi
  done
  [ -n "$INSTALL_ROOT" ] || INSTALL_ROOT="${HOME}/.enchi"
fi

case "$INSTALL_ROOT" in
  "~") INSTALL_ROOT="$HOME" ;;
  "~/"*) INSTALL_ROOT="$HOME${INSTALL_ROOT#\~}" ;;
esac

ENCHI_BIN="${INSTALL_ROOT}/bin/enchi"
[ -x "$ENCHI_BIN" ] || fail "no Enchi install found at ${INSTALL_ROOT} (missing ${ENCHI_BIN}). Pass --install-root, or remove the shell-profile block by hand."

# Versions before 1.0.0 delete whole folders, which can take your own files with them.
case "$(env ENCHI_ROOT="$INSTALL_ROOT" "$ENCHI_BIN" self-uninstall --help 2>/dev/null)" in
  *--remove-data*) ;;
  *) fail "${ENCHI_BIN} is too old to uninstall safely. Run \`${ENCHI_BIN} self-update\` first, then run this again." ;;
esac

set -- self-uninstall --yes
[ "$REMOVE_ROOT" = "false" ] || set -- "$@" --remove-data
[ "$KEEP_INTEGRATION" = "false" ] || set -- "$@" --keep-shell-integration
exec env ENCHI_ROOT="$INSTALL_ROOT" "$ENCHI_BIN" "$@"
