#!/usr/bin/env bash
# Packs the ccss packages into a directory, as they ship: @ccss-lang/runtime,
# @ccss-lang/codemirror, @ccss-lang/vite-plugin and @ccss-lang/compiler, and a platform
# package (@ccss-lang/compiler-<platform>) for each binary given. pnpm packs them, so
# each package's publishConfig applies and its prepack runs (its build, the LICENSE, the binary's
# checks). A binary is in its package's directory only while it's packed: one left there would be
# the one the repository's own builds resolve, ahead of target/release.
#
# usage: tools/pack.sh <out dir> [<platform>=<binary>]...
#   platform: linux-x64-gnu, linux-arm64-gnu, darwin-x64 or darwin-arm64
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$1"
OUT=$(cd "$1" && pwd)
shift
trap 'rm -rf "$REPO"/packages/platforms/*/bin' EXIT
packages=(runtime lang-ccss vite-plugin ccss)
for given in "$@"; do
  platform=${given%%=*}
  [ -d "$REPO/packages/platforms/$platform" ] || { echo "pack: no platform package $platform" >&2; exit 2; }
  mkdir -p "$REPO/packages/platforms/$platform/bin"
  cp "${given#*=}" "$REPO/packages/platforms/$platform/bin/ccss"
  chmod +x "$REPO/packages/platforms/$platform/bin/ccss"
  packages+=("platforms/$platform")
done
log=$(mktemp)
for pkg in "${packages[@]}"; do
  (cd "$REPO/packages/$pkg" && pnpm pack --pack-destination "$OUT") > "$log" 2>&1 || {
    cat "$log"
    echo "pack: pnpm pack in packages/$pkg failed" >&2
    exit 1
  }
  echo "$(tail -1 "$log")"
done
rm -f "$log"
