#!/usr/bin/env bash
# Build a Laravel-for-Rust project for Linux and pack the zip you upload in
# NanoPanel (Project -> Deploy). Run it inside Ubuntu (for example WSL):
#
#   scripts/build-laravel-rust.sh "/mnt/e/My Project/Laravel-Rust site/laravel-store" [out.zip]
#
# The zip holds the program, public/, resources/ and a storage/ skeleton.
# It never contains .env, .git, node_modules or target/. Put the settings in
# the project's Environment tab on the panel. Needs: cargo, a C compiler, python3.
set -euo pipefail

SRC="${1:?usage: build-laravel-rust.sh <project folder> [out.zip]}"
[ -f "$SRC/Cargo.toml" ] || { echo "no Cargo.toml in $SRC" >&2; exit 1; }
SRC="$(cd "$SRC" && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

NAME="$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$SRC/Cargo.toml" | head -1)"
[ -n "$NAME" ] || { echo "could not read the package name from Cargo.toml" >&2; exit 1; }
OUT="${2:-$(dirname "$SRC")/$NAME-linux-x86_64.zip}"
WORK="${NP_BUILD_DIR:-$HOME/np-laravel-rust-build/$NAME}"

echo "==> Copy the source to $WORK (without target, .env, .git, node_modules)"
mkdir -p "$WORK/src-copy"
rm -rf "$WORK/src-copy"
mkdir -p "$WORK/src-copy"
tar -C "$SRC" --exclude=./target --exclude=./node_modules --exclude=./.env --exclude=./.git -cf - . | tar -C "$WORK/src-copy" -xf -
# the Windows-only linker settings of a local config must not leak into the Linux build
rm -f "$WORK/src-copy/.cargo/config.local.toml"

echo "==> cargo build --release (first build takes a few minutes)"
cd "$WORK/src-copy"
CARGO_TARGET_DIR="$WORK/target" cargo build --release --locked
BIN="$WORK/target/release/$NAME"
[ -x "$BIN" ] || { echo "the program $BIN was not built" >&2; exit 1; }

echo "==> Pack $OUT"
python3 - "$BIN" "$WORK/src-copy" "$OUT" "$NAME" <<'PY'
import os, sys, zipfile
bin_path, src, out, name = sys.argv[1:5]
tmp = out + ".tmp"
with zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as z:
    zi = zipfile.ZipInfo(name)
    zi.external_attr = (0o755 | 0o100000) << 16
    zi.compress_type = zipfile.ZIP_DEFLATED
    with open(bin_path, "rb") as f:
        z.writestr(zi, f.read())
    for top in ("public", "resources"):
        for root, dirs, files in os.walk(os.path.join(src, top)):
            dirs[:] = [d for d in dirs if d != "node_modules"]
            for fn in files:
                p = os.path.join(root, fn)
                z.write(p, os.path.relpath(p, src))
    for d in ("storage/app", "storage/logs", "storage/framework"):
        z.writestr(d + "/.gitkeep", "")
os.replace(tmp, out)
print("%s  %.1f MB" % (out, os.path.getsize(out) / 1e6))
PY
echo "==> Done. Upload it in NanoPanel: Project -> Deploy."
