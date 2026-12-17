#!/bin/sh
# Build trusted local fixtures. Leave stdout exclusively for the CLI report.
set -eu
cd "$(dirname "$0")"
unset DOCKER_CONTEXT BUILDX_BUILDER
export DOCKER_HOST=unix:///var/run/docker.sock
for image in postgres:17-alpine redis:7.4-alpine; do
    docker image inspect "$image" >/dev/null 2>&1 || docker pull "$image" >&2
done
build_shop() {
    docker build "$@" -t chaosys-shop:local examples/shop >&2
}
if [ -r /etc/ssl/certs/ca-certificates.crt ]; then
    build_shop --secret id=cargo_ca,src=/etc/ssl/certs/ca-certificates.crt
else
    build_shop
fi
cargo build --locked -p chaosys
exec "${CARGO_TARGET_DIR:-target}/debug/chaosys" demo shop "$@"
