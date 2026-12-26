#!/bin/sh
# Exercise Compose readiness against the trusted two-service fixture.
set -eu
# Build and inspect the same local Linux engine used by the CLI.
unset DOCKER_CONTEXT BUILDX_BUILDER
export DOCKER_HOST=unix:///var/run/docker.sock
cd "$(dirname "$0")/.."
root=$PWD
bin=${CHAOSYS_BIN:-target/debug/chaosys}
case "$bin" in
    /*) ;;
    *) bin="$root/$bin" ;;
esac
fixture="$root/examples/compose"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 2' INT TERM

resources() {
    docker ps -a --filter 'name=chaosys-test-' --format '{{.Names}}' > "$1.containers"
    docker network ls --filter 'name=chaosys-test-' --format '{{.Name}}' > "$1.networks"
    sort -o "$1.containers" "$1.containers"
    sort -o "$1.networks" "$1.networks"
}

verify_isolation() {
    resources "$work/after"
    diff -u "$work/before.containers" "$work/after.containers"
    diff -u "$work/before.networks" "$work/after.networks"
    diff -ru "$work/original" "$fixture"
}

cp -R "$fixture" "$work/original"
cp -R "$fixture" "$work/project"
resources "$work/before"
docker image inspect chaosys-cli:local >/dev/null
docker build --target catalog -t chaosys-example-catalog:local "$fixture"
docker build --target pricing -t chaosys-example-pricing:local "$fixture"

cd "$work/project"
echo "Chaosys  /  catalog → pricing  /  isolated HTTP proxy"
"$bin" discover --json > "$work/discover.json"
mv chaosys.yaml "$work/reviewed.yaml"
"$bin" compose init --json > "$work/init.json"
test -s chaosys.yaml
# A status-only draft can exercise the proxy with no application instrumentation.
"$bin" compose run --json > "$work/exploratory.json"
"$bin" inspect --json > "$work/inspect.json"
verify_isolation
echo "Exploratory run passed HTTP status checks. Now verify the actual price."
mv "$work/reviewed.yaml" chaosys.yaml
"$bin" compose plan --json > "$work/plan.json"
"$bin" compose doctor --json > "$work/doctor.json"
verify_isolation

status=0
"$bin" compose check --json > "$work/faulty.json" || status=$?
if [ "$status" -ne 1 ]; then
    cat "$work/faulty.json" >&2
    echo "Faulty catalog exited with $status, expected 1" >&2
    exit 1
fi
verify_isolation

echo "Fallback off  ·  both checks caught a lost price behind HTTP 200"
sed "s/FALLBACK: 'off'/FALLBACK: 'on'/" compose.yaml > "$work/fixed.yaml"
mv "$work/fixed.yaml" compose.yaml
"$bin" compose check --json > "$work/fixed.json"
"$bin" report --json > "$work/report.json"
# Python's isolated mode keeps PYTHONOPTIMIZE from disabling inline assertions.
before=$(python3 -I -c 'import json, sys; print(json.load(sys.stdin)["run_id"])' < "$work/faulty.json")
"$bin" compare "$before" --json > "$work/compare.json"
verify_isolation

python3 -I - "$work" <<'PY'
import json
from pathlib import Path
import sys
from uuid import UUID

work = Path(sys.argv[1])

def load(name):
    return json.loads((work / f"{name}.json").read_text())

inventory = load("discover")
assert [s["name"] for s in inventory["services"]] == ["catalog", "pricing"], inventory
assert inventory["connections"] == [
    {"source": "catalog", "target": "pricing", "environment": "PRICING_URL", "protocol": "http"}
], inventory
assert inventory["routes"] == ["/catalog"] and not inventory["incomplete_routes"], inventory
initialized = load("init")
assert initialized["plan"]["target"].startswith("http://127.0.0.1:48080/"), initialized
assert initialized["plan"]["target"].endswith("/catalog")
assert load("exploratory") == load("inspect")
assert load("exploratory")["verdict"] == "PASS"
assert len(load("exploratory")["results"]) == 4
plan = load("plan")
assert plan["app"] == "catalog" and plan["dependency"] == "pricing", plan
doctor = load("doctor")
assert doctor["ready"] and doctor["baseline"][0]["assertion"], doctor
assert doctor["baseline"][0]["status"] == 200, doctor

ids = {"pricing-outage": 2, "pricing-deadline": 1}
faulty, fixed = load("faulty"), load("fixed")
for report, passes in [(faulty, False), (fixed, True)]:
    verdict = "PASS" if passes else "FAIL"
    assert report["scope"] == "compose"
    assert report["verdict"] == verdict and report["planned"] == len(ids), report
    assert report["routes"] == ["/catalog"] and not report["uncovered_routes"], report
    assert {r["id"] for r in report["results"]} == ids.keys(), report
    for result in report["results"]:
        assert result["verdict"] == verdict, result
        assert result["correlated"] and result["cleared"], result
        assert result["hits"] == ids[result["id"]], result
        for phase in ("baseline", "during", "recovery"):
            samples = result[phase]
            assert len(samples) == ids[result["id"]], result
            for sample in samples:
                assert sample["status"] == 200, sample
                assert sample["assertion"] is (passes or phase != "during"), sample

assert load("report") == fixed
assert faulty["plan_sha256"] == fixed["plan_sha256"]
assert UUID(faulty["run_id"]) != UUID(fixed["run_id"])
comparison = load("compare")
assert comparison["from"] == faulty["run_id"] and comparison["to"] == fixed["run_id"], comparison
assert comparison["before"] == "FAIL" and comparison["after"] == "PASS", comparison
assert {c["id"]: (c["before"], c["after"]) for c in comparison["changes"]} == {
    experiment: ("FAIL", "PASS") for experiment in ids
}, comparison
for change in comparison["changes"]:
    print(f"  {change['id']:<20} {change['before']} → {change['after']}")
print("Fallback on  ·  price and recovery verified for both experiments.")
PY

# Matching prices alone must not pass without per-request upstream evidence.
cp compose.yaml "$work/fixed-compose.yaml"
sed "/FALLBACK:/a\      FORWARD_TRACE: 'off'" "$work/fixed-compose.yaml" > compose.yaml
status=0
"$bin" compose check --json > "$work/no-trace.json" || status=$?
test "$status" = 2
python3 -I - "$work/no-trace.json" <<'PYTRACE'
import json, sys
report = json.load(open(sys.argv[1]))
assert report["verdict"] == "INCONCLUSIVE", report
row = report["results"][0]
assert row["baseline"][0]["assertion"] and not row["during"] and row["cleared"] is None, row
PYTRACE
verify_isolation
cp "$work/fixed-compose.yaml" compose.yaml

# A missing dependency must defeat even a working fallback. Here DNS routing
# succeeds but the requested port has no listener, so no lease should start.
sed 's/pricing:48081/pricing:48082/' compose.yaml > "$work/missing.yaml"
mv "$work/missing.yaml" compose.yaml
status=0
"$bin" compose doctor --json > "$work/missing.json" || status=$?
test "$status" = 2
python3 -I -c 'import json,sys; assert "listen" in json.load(sys.stdin)["error"]' < "$work/missing.json"
verify_isolation
echo "Missing traces and unavailable upstream blocked verification. Cleanup verified."
