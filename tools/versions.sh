#!/bin/sh
# One version everywhere: VERSION, Cargo.toml, the top of CHANGELOG.md, the chart's
# appVersion (its image's tag); with an argument — the tag v<version> as well.
set -eu
cd "$(dirname "$0")/.."
v=$(cat VERSION)
same() { [ "$2" = "$v" ] || { echo "$1: $2, а VERSION: $v" >&2; exit 1; }; }
same Cargo.toml "$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)"
same CHANGELOG.md "$(sed -n 's/^## \([0-9][^ ]*\) — [0-9-]*$/\1/p' CHANGELOG.md | head -1)"
same deploy/helm/radiod/Chart.yaml "$(sed -n 's/^appVersion: "\(.*\)"$/\1/p' deploy/helm/radiod/Chart.yaml)"
[ $# -eq 0 ] || same "tag $1" "${1#v}"
echo "$v"
