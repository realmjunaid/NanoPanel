#!/usr/bin/env bash
# NanoPanel installer for Ubuntu 24.04. Run as root:
#   sudo ./scripts/install.sh [--port 8443] [--allow-ip 100.64.0.0/10 ...]
# Build first with `make release` (or copy prebuilt binaries into ./target/release).
set -euo pipefail

PRODUCT="NanoPanel"
PORT=8443
ALLOW=()
SRC="$(cd "$(dirname "$0")/.." && pwd)"
BIN_DIR="$SRC/target/release"

while [ $# -gt 0 ]; do
  case "$1" in
    --port) PORT="$2"; shift 2 ;;
    --allow-ip) ALLOW+=("$2"); shift 2 ;;
    --bin-dir) BIN_DIR="$2"; shift 2 ;;
    -h|--help) sed -n '2,4p' "$0"; exit 0 ;;
    *) echo "Unknown option: $1" >&2; exit 1 ;;
  esac
done

say()  { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m!!\033[0m %s\n' "$*"; }
die()  { printf '\033[1;31mError:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || die "run as root (sudo)."
[[ "$PORT" =~ ^[0-9]+$ ]] && [ "$PORT" -ge 1024 ] && [ "$PORT" -le 65535 ] || die "--port must be 1024-65535."
for ip in "${ALLOW[@]}"; do
  [[ "$ip" =~ ^[0-9a-fA-F:./]+$ ]] || die "invalid --allow-ip value: $ip"
done
. /etc/os-release
if [ "${ID:-}" != "ubuntu" ] || [ "${VERSION_ID:-}" != "24.04" ]; then
  warn "$PRODUCT is built for Ubuntu 24.04; this is ${PRETTY_NAME:-unknown}. Continuing anyway."
fi
for b in nanopanel nanopanel-agent; do
  [ -x "$BIN_DIR/$b" ] || die "$BIN_DIR/$b not found. Run 'make release' first."
done
command -v systemctl >/dev/null || die "systemd is required."
command -v openssl >/dev/null || { say "Installing openssl"; apt-get update -qq && apt-get install -y -qq openssl; }

say "Creating the 'nanopanel' service user"
if ! id nanopanel >/dev/null 2>&1; then
  useradd --system --home-dir /var/lib/nanopanel --no-create-home --shell /usr/sbin/nologin nanopanel
fi

say "Creating directories"
install -d -m 0750 -o root -g nanopanel /etc/nanopanel /etc/nanopanel/tls
install -d -m 0700 -o nanopanel -g nanopanel /var/lib/nanopanel

say "Installing binaries to /usr/local/bin"
systemctl stop nanopanel.service nanopanel-agent.service 2>/dev/null || true
install -m 0755 "$BIN_DIR/nanopanel" /usr/local/bin/nanopanel
install -m 0755 "$BIN_DIR/nanopanel-agent" /usr/local/bin/nanopanel-agent

if [ ! -f /etc/nanopanel/tls/cert.pem ]; then
  say "Creating a self-signed TLS certificate for the panel"
  HOST="$(hostname -f 2>/dev/null || hostname)"
  SAN="DNS:$HOST,DNS:localhost,IP:127.0.0.1"
  for a in $(hostname -I 2>/dev/null); do SAN="$SAN,IP:$a"; done
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 \
    -subj "/CN=$HOST" -addext "subjectAltName=$SAN" \
    -keyout /etc/nanopanel/tls/key.pem -out /etc/nanopanel/tls/cert.pem 2>/dev/null
  chown root:nanopanel /etc/nanopanel/tls/key.pem /etc/nanopanel/tls/cert.pem
  chmod 0640 /etc/nanopanel/tls/key.pem
  chmod 0644 /etc/nanopanel/tls/cert.pem
fi

if [ ! -f /etc/nanopanel/config.toml ]; then
  say "Writing /etc/nanopanel/config.toml"
  {
    echo "# $PRODUCT configuration"
    echo "listen = \"0.0.0.0:$PORT\""
    echo 'data_dir = "/var/lib/nanopanel"'
    echo 'agent_socket = "/run/nanopanel/agent.sock"'
    echo 'tls_cert = "/etc/nanopanel/tls/cert.pem"'
    echo 'tls_key = "/etc/nanopanel/tls/key.pem"'
    printf 'allowed_ips = ['
    first=1
    for ip in "${ALLOW[@]}"; do
      [ $first = 1 ] || printf ', '
      printf '"%s"' "$ip"; first=0
    done
    echo ']'
  } > /etc/nanopanel/config.toml
  chown root:nanopanel /etc/nanopanel/config.toml
  chmod 0640 /etc/nanopanel/config.toml
else
  say "Keeping existing /etc/nanopanel/config.toml"
fi

say "Installing systemd services"
install -m 0644 "$SRC/templates/systemd/nanopanel-agent.service" /etc/systemd/system/nanopanel-agent.service
install -m 0644 "$SRC/templates/systemd/nanopanel.service" /etc/systemd/system/nanopanel.service
systemctl daemon-reload
systemctl enable --now nanopanel-agent.service
systemctl enable --now nanopanel.service

say "Waiting for the panel to start"
for _ in $(seq 1 30); do
  curl -fsk "https://127.0.0.1:$PORT/api/setup/status" >/dev/null 2>&1 && break
  sleep 1
done
curl -fsk "https://127.0.0.1:$PORT/api/setup/status" >/dev/null || die "the panel did not start. See: journalctl -u nanopanel -n 50"

if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  if [ ${#ALLOW[@]} -gt 0 ]; then
    for ip in "${ALLOW[@]}"; do ufw allow from "$ip" to any port "$PORT" proto tcp >/dev/null; done
    say "UFW: port $PORT opened only for: ${ALLOW[*]}"
  else
    warn "UFW is active and port $PORT is NOT opened. Use Tailscale, or re-run with --allow-ip YOUR.IP."
  fi
fi

IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
echo
say "$PRODUCT is running."
echo "  Open:        https://${IP:-your-server-ip}:$PORT  (accept the self-signed certificate)"
if [ -f /var/lib/nanopanel/setup-token ]; then
  echo "  Setup token: $(cat /var/lib/nanopanel/setup-token)"
fi
echo "  Logs:        journalctl -u nanopanel -u nanopanel-agent -f"
echo "  Smoke test:  sudo $SRC/scripts/smoke.sh"
if [ ${#ALLOW[@]} -eq 0 ]; then
  warn "No IP allowlist set. Keep port $PORT closed to the internet (Tailscale or firewall)."
fi
