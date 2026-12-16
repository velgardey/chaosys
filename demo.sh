#!/bin/sh
set -eu
cd "$(dirname "$0")"
export COMPOSE_PROJECT_NAME="chaosys-demo-$$"
compose() { docker compose -f compose.yaml "$@"; }

sh scripts/build-cli.sh
# Missing services must produce an execution error, never a resilience verdict.
status=0
offline=$(docker run --rm --network none chaosys-cli:local demo payments --json) || status=$?
if [ "$status" != 2 ] || ! printf '%s' "$offline" | grep -q '"verdict":"ERROR"'; then
    echo "Expected ERROR (exit 2) with services offline. Got $status $offline" >&2
    exit 1
fi
echo "Verified offline service detection."
compose build payments
trap 'compose down --timeout 3 || exit 2' EXIT
trap 'exit 2' INT TERM

for mode in faulty corrected; do
    echo "Testing $mode payments"
    MODE="$mode" compose up -d --no-build --wait --wait-timeout 45 payments || { compose logs; exit 2; }
    status=0
    report=$(compose run --rm -T --no-deps cli demo payments --json) || status=$?
    echo "$report"
    case "$mode" in
        faulty) expected=1; verdict=FAIL; count=2 ;;
        corrected) expected=0; verdict=PASS; count=1 ;;
    esac
    if [ "$status" != "$expected" ]; then
        echo "Expected CLI status $expected, received $status" >&2
        exit 1
    fi
    printf '%s' "$report" | compose exec -T provider node -e '
        const result = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
        const [, verdict, count] = process.argv;
        if (result.verdict !== verdict || result.charge_count !== Number(count)
            || new Set(result.charge_ids).size !== Number(count)
            || result.initial_status !== 504 || result.retry_status !== 200
            || result.amount_cents_per_charge !== 10000) process.exit(1);
    ' "$verdict" "$count"
done
echo "Verified duplicate detection and safe retry."
