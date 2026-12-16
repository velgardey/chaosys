#!/usr/bin/env bash
# Run only against a fresh isolated Compose project. No user-supplied targets.
set -Eeuo pipefail
cd "$(dirname "$0")"
here="$PWD/examples/incidents"
if (( $# > 1 )) || [[ $# == 1 && $1 != --json ]]; then
    echo 'Usage: ./incidents.sh [--json]' >&2
    exit 2
fi
sh scripts/build-cli.sh >&2
work=$(mktemp -d)
project="chaosys-lab-$$-$RANDOM"
compose() {
    timeout 90 docker compose -p "$project" -f "$here/compose.yaml" -f "$here/redis.yaml" "$@"
}
cleanup() {
    local status=$?
    trap - EXIT
    if ! compose down -v --timeout 4 >&2; then
        echo "Cleanup incomplete for $project" >&2
        status=2
    fi
    rm -f "$work/evidence"
    rmdir "$work"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 2' INT TERM

emit() {
    printf '%s %s %s %s\n' "$1" "$2" "$3" "$4" | tee -a "$work/evidence"
}
source "$here/postgres.sh"
source "$here/standby.sh"
source "$here/network.sh"
source "$here/redis.sh"
source "$here/cache.sh"

# Save only verified measurements. Keep diagnostic logs off stdout for JSON consumers.
run_lab() {
    compose up -d --wait --wait-timeout 45
    network_incidents
    postgres_incidents
    local sample before during after
    sample=$(standby_incident)
    read -r before during after <<< "$sample"
    emit postgres-standby "$before" "$during" "$after"
    redis_incidents
    cache_incident
}
trap 'echo "Fixture error at line $LINENO. Incomplete evidence." >&2; exit 2' ERR
run_lab >&2
trap - ERR
docker run --rm --network none -i chaosys-cli:local verify incidents "$@" < "$work/evidence"
