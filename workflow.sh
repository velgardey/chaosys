#!/bin/sh
# Exercise the public workflow against a separate application on shared loopback.
set -eu
cd "$(dirname "$0")"
compose() { docker compose -p "chaosys-catalog-$$" -f examples/catalog/compose.yaml "$@"; }
sh scripts/build-cli.sh >&2
compose build catalog >&2
trap 'compose down --timeout 3 || exit 2' EXIT
trap 'exit 2' INT TERM
for mode in off on; do
    echo "Catalog fallback $mode" >&2
    FALLBACK=$mode compose up -d --no-build --wait --wait-timeout 40 catalog >&2
    # Sending only the reviewed plan avoids a host bind mount or Docker socket.
    status=0
    report=$(compose run --rm --no-deps -T --entrypoint sh cli -ec '
        cat > chaosys.yaml
        chaosys doctor >&2
        chaosys check --json
    ' < examples/catalog/chaosys.yaml) || status=$?
    expected=0
    if [ "$mode" = off ]; then expected=1; fi
    [ "$status" = "$expected" ] || { echo "$report" >&2; exit 1; }
    printf '%s' "$report" | compose exec -T catalog node -e '
        const {results} = JSON.parse(require("node:fs").readFileSync(0,"utf8"));
        const safe = process.argv[1] === "on";
        const assert = require("node:assert/strict");
        assert.deepEqual(results.map(r => r.id), ["pricing-outage","pricing-deadline"]);
        for (const row of results) {
            assert.equal(row.verdict, safe ? "PASS" : "FAIL");
            assert.equal(row.cleared,true);
            assert.equal(row.correlated,true);
            assert.equal(row.hits,row.during.length);
            for (const sample of [...row.baseline,...row.recovery,...row.during]) {
                assert.equal(sample.status,200);
                assert.equal(sample.assertion, safe || !row.during.includes(sample));
            }
            console.log(row.verdict, row.id, "· fault calls", row.hits, "· recovery verified");
        }
    ' "$mode"
done
