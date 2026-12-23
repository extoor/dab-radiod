#!/bin/sh
# The static programs for Linux, both architectures from either (.cargo/config.toml):
#   dist/bin/radiod-linux-<amd64|arm64>                  for the image (Dockerfile)
#   dist/release/radiod_<version>_linux_<arch>.tar.gz    for the release (.goreleaser.yaml)
# The same sources and compiler give the same archives, byte for byte.
set -eu
cd "$(dirname "$0")/.."
version=$(cat VERSION)
rm -rf dist/bin dist/release
mkdir -p dist/bin dist/release
# the commit's time in the archives, not the clock's
when=$(git log -1 --format=%ct 2>/dev/null || echo 0)
for arch in amd64 arm64; do
  case $arch in
    amd64) target=x86_64-unknown-linux-musl ;;
    arm64) target=aarch64-unknown-linux-musl ;;
  esac
  cargo build --release --locked --target "$target"
  cp "target/$target/release/radiod" "dist/bin/radiod-linux-$arch"
  stage=dist/release/$arch
  mkdir "$stage"
  cp "dist/bin/radiod-linux-$arch" "$stage/radiod"
  cp LICENSE README.md README.uk.md README.ru.md CHANGELOG.md "$stage/"
  chmod 755 "$stage/radiod"
  tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$when" -C "$stage" -cf - . |
    gzip -9n > "dist/release/radiod_${version}_linux_$arch.tar.gz"
  rm -r "$stage"
done
ls -l dist/bin dist/release
