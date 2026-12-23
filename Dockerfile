# syntax=docker/dockerfile:1
#
# The image of radiod, linux/amd64 + linux/arm64: the static program that tools/build.sh made
# (dist/bin/radiod-linux-<arch>), nothing built here, so no dependency's code runs beside the
# registry's token (.github/workflows/release.yml). By hand, from the repository's root:
#   tools/build.sh && docker buildx build --load -t radiod .
#
# Needs: rtl_tcp reachable (RADIOD_RTL) and the channel (RADIOD_CHANNEL); no volumes, no
# writes, no root, no capabilities. Listens on 8090 (stations) and 8091 (health).
FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
ARG TARGETARCH
COPY --chmod=0755 dist/bin/radiod-linux-${TARGETARCH} /usr/local/bin/radiod
USER 65532:65532
EXPOSE 8090 8091
ENTRYPOINT ["/usr/local/bin/radiod"]
CMD ["serve"]
HEALTHCHECK --interval=30s --timeout=5s \
  CMD ["/usr/local/bin/radiod", "health", "127.0.0.1:8091"]
