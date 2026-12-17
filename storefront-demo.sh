#!/bin/sh
# Use only prebuilt synthetic services and keep the reviewed files unchanged.
set -eu
cd "$(dirname "$0")"
unset DOCKER_CONTEXT BUILDX_BUILDER
export DOCKER_HOST=unix:///var/run/docker.sock
cargo build --locked -p chaosys
sh scripts/build-cli.sh
exec python3 scripts/check-storefront.py --showcase
