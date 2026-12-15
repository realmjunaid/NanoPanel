#!/usr/bin/env bash
# NanoPanel installer for Ubuntu 24.04. Run as root:
#   sudo ./scripts/install.sh [--port 8443] [--allow-ip 100.64.0.0/10 ...]
#   add --with-ols [--php "74 82 83"] for WordPress/Laravel (OpenLiteSpeed + lsphp)
#   add --with-mariadb for databases (can also be installed later from the panel)
# Build first with `make release` (or copy prebuilt binaries into ./target/release).
set -euo pipefail

PRODUCT="NanoPanel"
PORT=8443
ALLOW=()
WITH_OLS=0
WITH_MARIADB=0
PHP_VERSIONS="83"
SRC="$(cd "$(dirname "$0")/.." && pwd)"
BIN_DIR="$SRC/target/release"

while [ $# -gt 0 ]; do
  case "$1" in
    --port) PORT="$2"; shift 2 ;;
    --allow-ip) ALLOW+=("$2"); shift 2 ;;
    --bin-dir) BIN_DIR="$2"; shift 2 ;;
    --with-ols) WITH_OLS=1; shift ;;
    --with-mariadb) WITH_MARIADB=1; shift ;;
    --php) PHP_VERSIONS="$2"; shift 2 ;;   # e.g. "74 82 83"
    -h|--help) sed -n '2,5p' "$0"; exit 0 ;;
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

say "Installing Nginx"
if ! command -v nginx >/dev/null; then
  apt-get update -qq
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq nginx curl
fi
# unknown host names get no answer instead of the Nginx welcome page
rm -f /etc/nginx/sites-enabled/default
cat > /etc/nginx/conf.d/00-nanopanel-default.conf <<'NGX'
# Managed by NanoPanel: drop requests for host names no site owns.
server {
    listen 80 default_server;
    listen [::]:80 default_server;
    server_name _;
    return 444;
}
NGX
nginx -t -q && systemctl enable --now nginx >/dev/null && systemctl reload nginx

if [ "$WITH_OLS" = 1 ]; then
  for v in $PHP_VERSIONS; do [[ "$v" =~ ^(74|80|81|82|83|84)$ ]] || die "unsupported PHP version: $v"; done
  if [ ! -x /usr/local/lsws/bin/lswsctrl ]; then
    say "Adding the LiteSpeed repository"
    TMP_REPO="$(mktemp)"
    curl -fsSL https://repo.litespeed.sh -o "$TMP_REPO" || die "could not download the LiteSpeed repo script"
    bash "$TMP_REPO" >/dev/null
    rm -f "$TMP_REPO"
    say "Installing OpenLiteSpeed"
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq openlitespeed
  fi
  for v in $PHP_VERSIONS; do
    say "Installing PHP $v (lsphp$v)"
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "lsphp$v" "lsphp$v-common" "lsphp$v-mysql" || die "lsphp$v install failed"
    for ext in curl intl imagick redis; do
      DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "lsphp$v-$ext" >/dev/null 2>&1 || warn "optional lsphp$v-$ext not available"
    done
  done
  say "Locking down OpenLiteSpeed (loopback only, admin console local only)"
  CONF=/usr/local/lsws/conf/httpd_config.conf
  [ -f "$CONF.nanopanel-orig" ] || cp -p "$CONF" "$CONF.nanopanel-orig"
  # remove the stock public listener on *:8088 and the Example vhost
  awk '
    /^listener[ \t]+Default[ \t]*(\{|$)/ {skip=1; if ($0 !~ /\{/) next}
    /^virtualhost[ \t]+Example[ \t]*(\{|$)/ {skip=1; if ($0 !~ /\{/) next}
    skip && /^\}/ {skip=0; next}
    !skip
  ' "$CONF" > "$CONF.new" && mv "$CONF.new" "$CONF"
  # real client IP: trust X-Forwarded-For only from 127.0.0.1 (Nginx)
  if grep -q '^useIpInProxyHeader' "$CONF"; then
    sed -i 's/^useIpInProxyHeader.*/useIpInProxyHeader        2/' "$CONF"
  else
    sed -i '0,/^serverName/s//useIpInProxyHeader        2\n&/' "$CONF"
  fi
  sed -i '/^accessControl/,/^}/ s/^\(\s*allow\s\+\)ALL\s*$/\1ALL, 127.0.0.1T/' "$CONF"
  ADMIN=/usr/local/lsws/admin/conf/admin_config.conf
  [ -f "$ADMIN" ] && sed -i 's/^\(\s*address\s\+\)\*:7080/\1127.0.0.1:7080/' "$ADMIN"
  chown lsadm:nogroup "$CONF" 2>/dev/null || true
  /usr/local/lsws/bin/openlitespeed -t >/dev/null 2>&1 || warn "openlitespeed -t reported a problem; check $CONF"
  systemctl enable --now lsws >/dev/null 2>&1 || systemctl enable --now lshttpd >/dev/null 2>&1 || true
  /usr/local/lsws/bin/lswsctrl restart >/dev/null
fi
install -d -m 0700 -o root -g root /var/backups/nanopanel /etc/nanopanel/sites

say "Installing ufw, fail2ban and unattended-upgrades (turned on from the Server page)"
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq ufw fail2ban unattended-upgrades || warn "ufw/fail2ban not installed: the Server page cannot manage them"

say "Installing rclone (off-server backups to S3, Google Drive or a mounted disk)"
command -v rclone >/dev/null || DEBIAN_FRONTEND=noninteractive apt-get install -y -qq rclone || warn "rclone not installed: off-server backups will not work"

say "Installing certbot (Let's Encrypt) with automatic renewal"
if ! command -v certbot >/dev/null; then
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq certbot python3-certbot-dns-cloudflare
fi
install -d -m 0755 -o root -g root /var/lib/nanopanel-acme /var/lib/nanopanel-acme/.well-known /var/lib/nanopanel-acme/.well-known/acme-challenge
install -d -m 0755 /etc/letsencrypt/renewal-hooks/deploy
cat > /etc/letsencrypt/renewal-hooks/deploy/nanopanel-reload-nginx <<'HOOK'
#!/bin/sh
# NanoPanel: load renewed certificates
nginx -t -q && systemctl reload nginx
HOOK
chmod 0755 /etc/letsencrypt/renewal-hooks/deploy/nanopanel-reload-nginx
systemctl enable --now certbot.timer >/dev/null 2>&1 || warn "certbot.timer not found; renewals must be scheduled manually"

# --- Node.js / Python apps and bots ------------------------------------------
say "Installing app runtimes support (python3-venv, xz-utils)"
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq python3 python3-venv python3-pip xz-utils curl ca-certificates
# Node.js versions are downloaded (checksum-verified) on first use into:
install -d -m 0755 -o root -g root /opt/nanopanel /opt/nanopanel/runtimes
install -d -m 0700 -o root -g root /opt/nanopanel/update
install -d -m 0700 -o root -g root /var/log/nanopanel /var/log/nanopanel/deploys

say "Creating the 'nanopanel' service user"
if ! id nanopanel >/dev/null 2>&1; then
  useradd --system --home-dir /var/lib/nanopanel --no-create-home --shell /usr/sbin/nologin nanopanel
fi

say "Creating directories"
install -d -m 0750 -o root -g nanopanel /etc/nanopanel /etc/nanopanel/tls
install -d -m 0700 -o nanopanel -g nanopanel /var/lib/nanopanel
# Phase 4: app deploys (zip uploads written by the panel, read by the agent)
install -d -m 0700 -o nanopanel -g nanopanel /var/lib/nanopanel/uploads

if [ "$WITH_MARIADB" = 1 ]; then
  say "Installing MariaDB (127.0.0.1 only)"
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq mariadb-server mariadb-client
  RAM_MB=$(( $(awk '/MemTotal/ {print $2}' /proc/meminfo) / 1024 ))
  if   [ "$RAM_MB" -le 1200 ]; then POOL=128;  CONN=100
  elif [ "$RAM_MB" -le 2500 ]; then POOL=256;  CONN=100
  elif [ "$RAM_MB" -le 5000 ]; then POOL=512;  CONN=200
  else                              POOL=1024; CONN=300; fi
  # same settings the panel writes (crates/core/src/mariadb.rs)
  cat > /etc/mysql/mariadb.conf.d/90-nanopanel.cnf <<CNF
# Managed by NanoPanel
# nanopanel: connections per database user = 10
[mysqld]
bind-address = 127.0.0.1
skip-name-resolve
innodb_buffer_pool_size = ${POOL}M
# room to grow the buffer pool without a restart (ignored by versions without it)
loose_innodb_buffer_pool_size_max = 2048M
max_connections = ${CONN}
max_allowed_packet = 64M
wait_timeout = 300
slow_query_log = OFF
slow_query_log_file = /var/log/mysql/mariadb-slow.log
long_query_time = 2.000
tmp_table_size = 32M
max_heap_table_size = 32M
innodb_flush_log_at_trx_commit = 1
performance_schema = OFF
character-set-server = utf8mb4
collation-server = utf8mb4_unicode_ci
CNF
  systemctl enable mariadb >/dev/null && systemctl restart mariadb
fi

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
