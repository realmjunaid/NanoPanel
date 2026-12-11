#!/usr/bin/env bash
# NanoPanel smoke test. Run on the TEST server after install:
#   sudo ./scripts/smoke.sh
# It only checks features that exist so far (PLAN.md section 24).
# Phases 1-3: services, HTTPS, privilege split, permissions, headers,
# web server, SSL tooling.
set -uo pipefail

PORT="$(grep -oP '^listen\s*=\s*"[^"]*:\K[0-9]+' /etc/nanopanel/config.toml 2>/dev/null || echo 8443)"
URL="https://127.0.0.1:$PORT"
PASS=0; FAIL=0
ok()   { printf '  \033[32mPASS\033[0m %s\n' "$1"; PASS=$((PASS+1)); }
bad()  { printf '  \033[31mFAIL\033[0m %s\n' "$1"; FAIL=$((FAIL+1)); }
check(){ if eval "$2" >/dev/null 2>&1; then ok "$1"; else bad "$1"; fi; }
mode() { stat -c '%a %U:%G' "$1" 2>/dev/null; }

[ "$(id -u)" = 0 ] || { echo "run as root (sudo)"; exit 1; }
echo "NanoPanel smoke test (phase 1) on $URL"

echo "Services"
check "nanopanel-agent.service is running" "systemctl is-active --quiet nanopanel-agent"
check "nanopanel.service is running" "systemctl is-active --quiet nanopanel"
check "web panel runs as 'nanopanel', not root" "[ \"\$(ps -o user= -p \$(systemctl show -p MainPID --value nanopanel))\" = nanopanel ]"
check "root agent runs as root" "[ \"\$(ps -o user= -p \$(systemctl show -p MainPID --value nanopanel-agent))\" = root ]"

echo "HTTPS"
check "panel answers over HTTPS" "curl -fsk $URL/api/setup/status | grep -q needs_setup"
check "plain HTTP is refused" "! curl -fs --max-time 3 http://127.0.0.1:$PORT/api/setup/status"
check "frontend is served" "curl -fsk $URL/ | grep -q '<div id=\"root\">'"
H="$(curl -sk -D - -o /dev/null $URL/api/setup/status)"
for h in content-security-policy x-frame-options x-content-type-options strict-transport-security; do
  check "header $h present" "grep -qi '^$h:' <<<\"\$H\""
done
check "API rejects writes without CSRF header" "[ \"\$(curl -sk -o /dev/null -w '%{http_code}' -X POST -H 'content-type: application/json' -d '{}' $URL/api/auth/login)\" = 403 ]"
check "API requires login" "[ \"\$(curl -sk -o /dev/null -w '%{http_code}' $URL/api/server/stats)\" = 401 ]"

echo "Privilege split and permissions"
check "agent socket is 660 root:nanopanel" "[ \"\$(mode /run/nanopanel/agent.sock)\" = '660 root:nanopanel' ]"
check "data dir is 700 nanopanel" "[ \"\$(mode /var/lib/nanopanel)\" = '700 nanopanel:nanopanel' ]"
check "master key is 600 nanopanel" "[ \"\$(mode /var/lib/nanopanel/master.key)\" = '600 nanopanel:nanopanel' ]"
check "database is 600 nanopanel" "[ \"\$(mode /var/lib/nanopanel/nanopanel.db)\" = '600 nanopanel:nanopanel' ]"
check "TLS key is 640 root:nanopanel" "[ \"\$(mode /etc/nanopanel/tls/key.pem)\" = '640 root:nanopanel' ]"
check "other users cannot use the agent socket" "! sudo -u nobody python3 -c 'import socket;s=socket.socket(socket.AF_UNIX);s.connect(\"/run/nanopanel/agent.sock\")'"
check "panel user can reach the agent" "sudo -u nanopanel python3 -c 'import socket,struct,json;s=socket.socket(socket.AF_UNIX);s.connect(\"/run/nanopanel/agent.sock\");b=json.dumps({\"cmd\":\"ping\"}).encode();s.sendall(struct.pack(\">I\",len(b))+b);n=struct.unpack(\">I\",s.recv(4))[0];assert b\"pong\" in s.recv(n)'"
check "agent rejects unknown commands" "sudo -u nanopanel python3 -c 'import socket,struct,json;s=socket.socket(socket.AF_UNIX);s.connect(\"/run/nanopanel/agent.sock\");b=json.dumps({\"cmd\":\"exec\",\"line\":\"id\"}).encode();s.sendall(struct.pack(\">I\",len(b))+b);n=struct.unpack(\">I\",s.recv(4))[0];assert b\"error\" in s.recv(n)'"

echo "Web server and SSL"
check "nginx is running" "systemctl is-active --quiet nginx"
check "nginx config is valid" "nginx -t -q"
check "unknown hosts get no site (444)" "[ \"\$(curl -s -o /dev/null -w '%{http_code}' -H 'Host: not-a-site.invalid' http://127.0.0.1/)\" = 000 ]"
check "certbot installed" "command -v certbot"
check "certbot renewal timer active" "systemctl is-active --quiet certbot.timer"
check "renewal hook reloads nginx" "[ -x /etc/letsencrypt/renewal-hooks/deploy/nanopanel-reload-nginx ]"
check "ACME webroot exists" "[ -d /var/lib/nanopanel-acme/.well-known/acme-challenge ]"
check "cgroup v2 is mounted (resource limits)" "[ -f /sys/fs/cgroup/cgroup.controllers ]"
check "memory and cpu controllers are on" "grep -qw memory /sys/fs/cgroup/cgroup.controllers && grep -qw cpu /sys/fs/cgroup/cgroup.controllers"
check "systemd-run available (app builds)" "[ -x /usr/bin/systemd-run ]"
check "python3 venv works" "python3 -c 'import venv, ensurepip'"
check "runtimes folder exists" "[ -d /opt/nanopanel/runtimes ]"
check "uploads folder is 700 nanopanel" "[ \"\$(mode /var/lib/nanopanel/uploads)\" = '700 nanopanel:nanopanel' ]"
check "deploy logs are root-only" "[ \"\$(mode /var/log/nanopanel/deploys)\" = '700 root:root' ]"
check "backups folder is root-only" "[ \"\$(mode /var/backups/nanopanel)\" = '700 root:root' ]"
if [ -x /usr/local/lsws/bin/lswsctrl ]; then
  check "OpenLiteSpeed listens on 127.0.0.1:8088 only" "ss -ltn | grep -q '127.0.0.1:8088' && ! ss -ltn | grep -qE '(\\*|0.0.0.0):8088'"
  check "OLS WebAdmin not public" "! ss -ltn | grep -qE '(\\*|0.0.0.0):7080'"
fi

if command -v mariadb >/dev/null; then
  echo "MariaDB"
  check "MariaDB is running" "systemctl is-active --quiet mariadb"
  check "MariaDB listens on 127.0.0.1 only" "! ss -ltn | grep -qE '(\\*|0.0.0.0|\\[::\\]):3306'"
  check "root uses socket auth (no password login)" "mariadb -uroot -N -e 'SELECT 1' >/dev/null"
  check "anonymous users removed" "[ \"\$(mariadb -uroot -N -e \"SELECT COUNT(*) FROM mysql.user WHERE User=''\")\" = 0 ]"
  check "NanoPanel tuning file present" "[ -f /etc/mysql/mariadb.conf.d/90-nanopanel.cnf ]"
  check "WP-CLI is owned by root" "[ ! -e /opt/nanopanel/runtimes/wp-cli.phar ] || [ \"\$(stat -c %U /opt/nanopanel/runtimes/wp-cli.phar)\" = root ]"
fi

echo "Files, cron, logs"
check "setpriv available (file manager drops to the site user)" "[ -x /usr/bin/setpriv ]"
check "kernel 6 or newer (openat2 for the file manager)" "[ \"\$(uname -r | cut -d. -f1)\" -ge 6 ]"
check "agent binary runnable by site users" "[ \"\$(stat -c %a /usr/local/bin/nanopanel-agent)\" = 755 ]"
check "file helper refuses root" "! /usr/local/bin/nanopanel-agent fsop /tmp '{\"op\":\"list\",\"path\":\"\"}' 2>/dev/null"
check "file helper works as nobody" "setpriv --reuid=nobody --regid=nogroup --clear-groups /usr/local/bin/nanopanel-agent fsop /tmp '{\"op\":\"list\",\"path\":\"\"}' >/dev/null"
check "nginx logs folder exists" "[ -d /var/log/nginx ]"
check "no leftover cron units of deleted projects" "( for f in /etc/systemd/system/np-*-cron-*.timer; do [ -e \"\$f\" ] || continue; n=\$(basename \"\$f\" | sed 's/^np-\\(.*\\)-cron-.*/\\1/'); [ -f /etc/nanopanel/sites/\$n.json ] || exit 1; done )"

echo "Recovery"
check "reset-admin command exists" "/usr/local/bin/nanopanel --help | grep -q reset-admin"

if [ -x /usr/bin/podman ]; then
  echo "Containers (rootless Podman)"
  check "root Podman API socket is off" "! systemctl is-active --quiet podman.socket && ! systemctl is-active --quiet podman.service"
  check "root Podman API socket is masked" "[ \"\$(systemctl is-enabled podman.socket 2>/dev/null)\" = masked ]"
  check "limits are delegated to project users" "grep -q 'Delegate=cpu cpuset io memory pids' /etc/systemd/system/user@.service.d/50-nanopanel-delegate.conf"
  if [ -f /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
    check "AppArmor user namespace restriction is still ON" "[ \"\$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns)\" = 1 ]"
    check "an AppArmor profile allows userns for podman only" "grep -rlq 'userns' \$(grep -rl '/usr/bin/podman' /etc/apparmor.d/ 2>/dev/null) /dev/null"
  fi
  check "container firewall table is loaded" "nft list table inet nanopanel_containers >/dev/null"
  check "container firewall loads at boot" "systemctl is-enabled --quiet nanopanel-netguard.service"
  check "container definitions are root-owned" "[ ! -d /etc/containers/systemd/users ] || [ -z \"\$(find /etc/containers/systemd/users ! -user root)\" ]"
  check "no project user has a login shell" "! awk -F: '\$1 ~ /^np_/ && \$7 !~ /nologin/' /etc/passwd | grep -q ."
  check "project homes are private (700)" "for h in /home/np_*; do [ -d \"\$h\" ] || continue; [ -e /etc/containers/systemd/users/\$(stat -c %u \"\$h\") ] || continue; [ \"\$(stat -c %a \"\$h\")\" = 700 ] || exit 1; done"
  if [ -x "$(dirname "$0")/escape-test.sh" ]; then
    echo "Container escape suite (any failure blocks a release)"
    if "$(dirname "$0")/escape-test.sh"; then ok "escape suite passed"; else bad "escape suite FAILED"; fi
  fi
fi

echo "Resources"
RSS=$(ps -o rss= -p "$(systemctl show -p MainPID --value nanopanel)" 2>/dev/null | tr -d ' ')
if [ -n "$RSS" ] && [ "$RSS" -lt 51200 ]; then ok "idle panel RAM ${RSS} KB (< 50 MB)"; else bad "idle panel RAM ${RSS:-?} KB (target < 50 MB)"; fi

echo
echo "Result: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
