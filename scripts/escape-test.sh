#!/usr/bin/env bash
# Container escape suite. Run on the TEST server only, as root:
#   sudo ./scripts/escape-test.sh
# Creates two throwaway container projects (npesca, npescb) with the panel's
# own code, tries to break out of one of them, then deletes both.
# Exit code 0 only when every check is "contained". Any failure blocks a release.
set -uo pipefail
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)"; exit 1; }
PORT="$(grep -oP '^listen\s*=\s*"[^"]*:\K[0-9]+' /etc/nanopanel/config.toml 2>/dev/null || echo 8443)"
AGENT="${NANOPANEL_AGENT_BIN:-/usr/local/bin/nanopanel-agent}"
exec "$AGENT" escape-test "$PORT"
