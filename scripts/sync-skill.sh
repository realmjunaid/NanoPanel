#!/usr/bin/env bash
# Copy the nanopanel Agent Skill (skills/nanopanel) into a checkout of the
# standalone skill repo (github.com/realmjunaid/NanoPanel-Skill), so it can be
# committed and pushed there. skills/nanopanel in this repo is the source.
#
#   git clone https://github.com/realmjunaid/NanoPanel-Skill ../NanoPanel-Skill
#   scripts/sync-skill.sh ../NanoPanel-Skill
#   cd ../NanoPanel-Skill && git add -A && git commit -m "Sync from NanoPanel" && git push
set -euo pipefail

dest="${1:?usage: scripts/sync-skill.sh <path to NanoPanel-Skill checkout>}"
root="$(cd "$(dirname "$0")/.." && pwd)"
src="$root/skills/nanopanel"

[ -d "$dest/.git" ] || { echo "not a git checkout: $dest" >&2; exit 1; }

rm -rf "$dest/references"
cp -R "$src/." "$dest/"
cp "$root/LICENSE" "$dest/LICENSE"
printf '* text=auto eol=lf\n' > "$dest/.gitattributes"
echo "Copied $src into $dest"
