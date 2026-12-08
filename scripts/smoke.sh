#!/usr/bin/env bash
# NanoPanel smoke test. Run on the TEST server after install:
#   sudo ./scripts/smoke.sh
# It only checks features that exist so far (PLAN.md section 24).
# Phase 1: services, HTTPS, privilege split, file permissions, headers.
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

echo "Recovery"
check "reset-admin command exists" "/usr/local/bin/nanopanel --help | grep -q reset-admin"

echo "Resources"
RSS=$(ps -o rss= -p "$(systemctl show -p MainPID --value nanopanel)" 2>/dev/null | tr -d ' ')
if [ -n "$RSS" ] && [ "$RSS" -lt 51200 ]; then ok "idle panel RAM ${RSS} KB (< 50 MB)"; else bad "idle panel RAM ${RSS:-?} KB (target < 50 MB)"; fi

echo
echo "Result: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
