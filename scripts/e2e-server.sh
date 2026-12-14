#!/usr/bin/env bash
# Starts a throwaway NanoPanel (plain HTTP, temp data dir) plus root agent
# for the Playwright end-to-end tests. Not for production.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIR="${NANOPANEL_E2E_DIR:-$(mktemp -d)}"
PORT="${NANOPANEL_E2E_PORT:-18443}"
# stop app processes left over from an earlier run (they would hold the ports)
for c in /proc/[0-9]*/cwd; do
  case "$(readlink "$c" 2>/dev/null)" in "$DIR"/*) kill "$(basename "$(dirname "$c")")" 2>/dev/null || true ;; esac
done
rm -rf "$DIR" && mkdir -p "$DIR"
cat > "$DIR/config.toml" <<CFG
listen = "127.0.0.1:$PORT"
data_dir = "$DIR/data"
agent_socket = "$DIR/run/agent.sock"
insecure_http = true
uploads_dir = "$DIR/sys/uploads"
github_api = "http://127.0.0.1:18555"
metrics_interval_secs = 2
public_ips = ["203.0.113.7"]
temp_domain_ssl = false
CFG
cd "$ROOT"
cargo build -q -p nanopanel-web-api -p nanopanel-root-agent
./target/debug/nanopanel-agent --socket "$DIR/run/agent.sock" --panel-user "$(id -un)" --test-sandbox "$DIR/sys" &
AGENT=$!
trap 'kill $AGENT 2>/dev/null || true' EXIT
# web-api refuses to run as root; in a root-only CI container use a throwaway user
if [ "$(id -u)" = 0 ]; then
  id np-e2e >/dev/null 2>&1 || useradd -r -M -s /usr/sbin/nologin np-e2e
  # give the agent socket to the test user's group
  for _ in 1 2 3 4 5 6 7 8 9 10; do [ -S "$DIR/run/agent.sock" ] && break; sleep 0.2; done
  # after the agent made its sandbox folders (the panel writes uploads there)
  chown -R np-e2e "$DIR"
  kill $AGENT; wait $AGENT 2>/dev/null || true
  ./target/debug/nanopanel-agent --socket "$DIR/run/agent.sock" --panel-user np-e2e --test-sandbox "$DIR/sys" &
  AGENT=$!
  sleep 0.5
  exec setpriv --reuid=np-e2e --regid="$(id -g np-e2e)" --clear-groups ./target/debug/nanopanel serve --config "$DIR/config.toml"
fi
./target/debug/nanopanel serve --config "$DIR/config.toml"
