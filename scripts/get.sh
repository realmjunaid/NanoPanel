#!/usr/bin/env bash
# NanoPanel one-line installer for Ubuntu 24.04:
#
#   curl -fsSL https://raw.githubusercontent.com/realmjunaid/NanoPanel/main/scripts/get.sh | sudo bash
#
# Options are passed on to scripts/install.sh, for example:
#   ... | sudo bash -s -- --with-ols --php "83" --with-mariadb --port 8443
#
# It downloads the latest release from GitHub, checks its SHA-256, gets the
# matching install scripts, and runs the installer. Nothing is built here.
set -euo pipefail

REPO="realmjunaid/NanoPanel"
BASE="https://github.com/$REPO/releases/latest/download"

say()  { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
die()  { printf '\033[1;31mError:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || die "run as root: curl -fsSL https://raw.githubusercontent.com/$REPO/main/scripts/get.sh | sudo bash"
[ "$(uname -m)" = "x86_64" ] || die "only x86_64 (amd64) servers have a ready-made release for now."
command -v curl >/dev/null || { apt-get update -qq && apt-get install -y -qq curl ca-certificates; }
command -v python3 >/dev/null || { apt-get update -qq && apt-get install -y -qq python3; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cd "$TMP"

say "Finding the latest NanoPanel release"
curl -fsSL --proto '=https' -o latest.json "$BASE/latest.json" || die "could not download $BASE/latest.json"
read -r VERSION FILE SHA < <(python3 -c 'import json; m = json.load(open("latest.json")); print(m["version"], m["url"], m["sha256"])')
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "bad version in latest.json"
[[ "$FILE" =~ ^nanopanel-[0-9.]+-linux-x86_64\.tar\.gz$ ]] || die "bad file name in latest.json"
[[ "$SHA" =~ ^[0-9a-f]{64}$ ]] || die "bad checksum in latest.json"

say "Downloading NanoPanel $VERSION"
curl -fsSL --proto '=https' -o "$FILE" "$BASE/$FILE"
echo "$SHA  $FILE" | sha256sum -c --quiet - || die "checksum mismatch: the download is damaged or changed"
mkdir bin && tar -xzf "$FILE" -C bin --no-same-owner nanopanel nanopanel-agent VERSION
[ "$(cat bin/VERSION)" = "$VERSION" ] || die "VERSION in the archive does not match"

say "Getting the install scripts for $VERSION"
curl -fsSL --proto '=https' -o src.tar.gz "https://github.com/$REPO/archive/refs/tags/v$VERSION.tar.gz"
mkdir src && tar -xzf src.tar.gz -C src --strip-components=1

# keep the scripts for later (smoke test, re-running the installer)
install -d -m 0755 /opt/nanopanel
rm -rf /opt/nanopanel/source && cp -a src /opt/nanopanel/source

bash /opt/nanopanel/source/scripts/install.sh --bin-dir "$TMP/bin" "$@"
