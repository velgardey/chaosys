#!/bin/sh
# Build the matching CLI and worker before testing a temporary application copy.
set -eu
unset DOCKER_CONTEXT BUILDX_BUILDER
export DOCKER_HOST=unix:///var/run/docker.sock
cd "$(dirname "$0")"
cargo build --locked -p chaosys
sh scripts/build-cli.sh
exec ./scripts/check-compose.sh
