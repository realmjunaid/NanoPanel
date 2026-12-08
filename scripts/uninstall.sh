#!/usr/bin/env bash
# Removes NanoPanel services and binaries. Data in /var/lib/nanopanel and
# config in /etc/nanopanel are kept unless --purge is given.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
systemctl disable --now nanopanel.service nanopanel-agent.service 2>/dev/null || true
rm -f /etc/systemd/system/nanopanel.service /etc/systemd/system/nanopanel-agent.service
systemctl daemon-reload
rm -f /usr/local/bin/nanopanel /usr/local/bin/nanopanel-agent
if [ "${1:-}" = "--purge" ]; then
  read -r -p "Delete /var/lib/nanopanel and /etc/nanopanel permanently? Type 'delete': " a
  [ "$a" = "delete" ] && rm -rf /var/lib/nanopanel /etc/nanopanel && userdel nanopanel 2>/dev/null || true
fi
echo "NanoPanel removed."
