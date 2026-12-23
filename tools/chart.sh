#!/bin/sh
# The chart's checks (Docker): lint, render, the manifests against Kubernetes' schemas, what
# must be refused.
set -eu
cd "$(dirname "$0")/.."
helm() {
  docker run --rm -i -v "$PWD/deploy/helm/radiod:/c:ro" \
    docker.io/alpine/helm:3.22.1@sha256:8191701ad1f82ee3695c87211fcbfe6d7b1bb7df92ac1c8de9ccdb0995a6a2c1 "$@"
}
render() { helm template radiod /c -n radio -f /c/ci/test-values.yaml "$@"; }
helm lint --strict /c -f /c/ci/test-values.yaml
render | docker run --rm -i \
  ghcr.io/yannh/kubeconform:v0.8.0@sha256:faffaf43f95aa6425306e1ab8d6fcad72acb9049158f38e574c085ea1ec0f64e \
  -strict -summary
# the chart's own version is the image's; Image Updater sets image.tag to a version, or to
# <tag>@sha256:<digest>: a label takes only the tag
render | grep -q "image: \"ghcr.io/extoor/dab-radiod:$(cat VERSION)\""
render --set-string image.tag=1.2.3@sha256:0000000000000000000000000000000000000000000000000000000000000000 |
  grep -q 'app.kubernetes.io/version: "1.2.3"'
for bad in rtl= rtl=host channel= channel=14A clients=null; do
  if render --set "$bad" > /dev/null 2>&1; then
    echo "принято неверное: $bad" >&2
    exit 1
  fi
done
echo ok
