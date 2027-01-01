#!/usr/bin/env bash
# A release build of the ccss binary as a platform package ships it; prints the binary's path.
# On Linux it's linked against glibc 2.17's symbol versions (cargo-zigbuild, which needs zig), so
# it runs on any glibc from 2.17 (packages/ccss/index.js's GLIBC_FLOOR); on macOS it's a plain
# release build. The home directory's and the checkout's paths are remapped out of the file names
# in its panic messages.
#
# usage: tools/release-build.sh <platform> <target dir>
#   platform: linux-x64-gnu, linux-arm64-gnu, darwin-x64 or darwin-arm64
set -euo pipefail
REPO=$(cd "$(dirname "$0")/.." && pwd)
case "$1" in
  linux-x64-gnu) triple=x86_64-unknown-linux-gnu ;;
  linux-arm64-gnu) triple=aarch64-unknown-linux-gnu ;;
  darwin-x64) triple=x86_64-apple-darwin ;;
  darwin-arm64) triple=aarch64-apple-darwin ;;
  *) echo "release-build: no platform $1" >&2; exit 2 ;;
esac
export RUSTFLAGS="--remap-path-prefix=$HOME=~ --remap-path-prefix=$REPO=ccss"
export CARGO_TARGET_DIR=$2
build=(--release --locked --quiet -p ccss --bin ccss --manifest-path "$REPO/Cargo.toml")
rustup target add "$triple" >/dev/null 2>&1 || true
case "$1" in
  linux-*) cargo zigbuild "${build[@]}" --target "$triple.2.17" >&2 ;;
  *) cargo build "${build[@]}" --target "$triple" >&2 ;;
esac
echo "$CARGO_TARGET_DIR/$triple/release/ccss"
