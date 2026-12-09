#!/usr/bin/env bash
# Build a release for the panel's self-update:
#   dist/nanopanel-<version>-linux-<arch>.tar.gz   (nanopanel, nanopanel-agent, VERSION)
#   dist/latest.json                                (version, file name, SHA-256, notes)
# Upload both to the same folder on an https server and put the address of
# latest.json in Settings > Panel updates.
#
#   ./scripts/package.sh [--notes "What changed"] [--skip-build]
set -euo pipefail
cd "$(dirname "$0")/.."

NOTES=""
BUILD=1
while [ $# -gt 0 ]; do
  case "$1" in
    --notes) NOTES="$2"; shift 2 ;;
    --skip-build) BUILD=0; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
ARCH="$(uname -m)"
[ -n "$VERSION" ] || { echo "no version in Cargo.toml" >&2; exit 1; }

if [ "$BUILD" = 1 ]; then
  (cd frontend && npm ci && npm run build)
  cargo build --release -p nanopanel-web-api -p nanopanel-root-agent
fi

OUT="dist"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
install -m 0755 target/release/nanopanel "$STAGE/nanopanel"
install -m 0755 target/release/nanopanel-agent "$STAGE/nanopanel-agent"
strip "$STAGE/nanopanel" "$STAGE/nanopanel-agent" 2>/dev/null || true
echo "$VERSION" > "$STAGE/VERSION"

mkdir -p "$OUT"
FILE="nanopanel-$VERSION-linux-$ARCH.tar.gz"
tar --owner=0 --group=0 -czf "$OUT/$FILE" -C "$STAGE" nanopanel nanopanel-agent VERSION
SUM="$(sha256sum "$OUT/$FILE" | cut -d' ' -f1)"
python3 - "$OUT/latest.json" "$VERSION" "$FILE" "$SUM" "$NOTES" <<'PY'
import json, sys
path, version, file, sha, notes = sys.argv[1:]
json.dump({"version": version, "url": file, "sha256": sha, "notes": notes}, open(path, "w"), indent=2)
PY
echo "Release $VERSION: $OUT/$FILE"
echo "  sha256 $SUM"
echo "  manifest $OUT/latest.json"
