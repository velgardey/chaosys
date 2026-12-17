#!/bin/sh
# Build the matching CLI and worker before testing a temporary application copy.
set -eu
cd "$(dirname "$0")"
cargo build --locked -p chaosys
sh scripts/build-cli.sh
exec ./scripts/check-compose.sh
