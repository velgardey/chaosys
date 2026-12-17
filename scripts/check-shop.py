"""Exercise real database controls and the synthetic checkout end to end."""
import json
import os
from pathlib import Path
import subprocess

if not __debug__:
    raise SystemExit("Shop verification requires Python assertions. Disable optimization.")

ROOT = Path(__file__).resolve().parents[1]
os.chdir(ROOT)
CLI = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/chaosys"
os.environ.pop("DOCKER_CONTEXT", None)
os.environ["DOCKER_HOST"] = "unix:///var/run/docker.sock"


def output(*args):
    return subprocess.check_output(args, text=True)


def resources():
    containers = output("docker", "ps", "-a", "--format", "{{.Names}}")
    networks = output("docker", "network", "ls", "--format", "{{.Name}}")
    return {name for name in (containers + networks).splitlines()
            if name.startswith("chaosys-test-")}


def check_controls(rows):
    assert [(r["fault"], r["observed"]) for r in rows] == [
        ("postgres-row-lock", [0, 1, 0]),
        ("redis-stale-price", [10000, 7500, 10000]),
    ]


def check_run(run, faulty):
    check_controls(run["controls"])
    orders = run["orders"]
    assert [o["order"] for o in orders] == ["lock", "recovery", "stale", "retry", "final"]
    assert [o["status"] for o in orders] == [503, 201, 201, 201, 201]
    assert [o["attempts"] for o in orders] == [int(faulty), 1, 1, 2, 1]
    assert [o["lost_acks"] for o in orders] == [0, 0, 0, 1, 0]
    assert orders[2]["cached_cents"] == 7500
    facts = [o["facts"] for o in orders]
    assert [f["stock"] for f in facts] == [10, 9, 8, 7, 6]
    assert [f["order_count"] for f in facts] == [0, 1, 1, 1, 1]
    assert [f["charge_count"] for f in facts] == [int(faulty), 1, 1, 1 + faulty, 1]
    assert [f["charged_cents"] for f in facts] == (
        [10000, 10000, 7500, 20000, 10000] if faulty else [0] + [10000] * 4
    )
    assert [o["order"] for o in orders if o["verdict"] != "PASS"] == (
        ["lock", "stale", "retry"] if faulty else []
    )


before = resources()
report = json.loads(output("./shop-demo.sh", "--json"))
assert report["scope"] == "shop-controls" and report["cleaned"]
assert report["verdict"] == "PASS"
assert [(r["mode"], r["verdict"]) for r in report["runs"]] == [
    ("faulty", "FAIL"), ("fixed", "PASS")
]
check_run(report["runs"][0], True)
check_run(report["runs"][1], False)
assert resources() == before
controls = json.loads(output(CLI, "demo", "dependencies", "--json"))
assert controls["scope"] == "dependency-controls" and controls["cleaned"]
assert controls["verdict"] == "PASS"
assert controls["phases"] == ["baseline", "fault", "recovery"]
check_controls(controls["results"][:2])
assert controls["results"][2:] == [
    {"fault": "postgres-table-lock", "metric": "inventory read blocked", "observed": [0, 1, 0]},
    {"fault": "redis-wrong-type", "metric": "book price GET WRONGTYPE", "observed": [0, 1, 0]},
]
assert resources() == before
print("Verified dependency controls, checkout defects, repairs and project removal.")

pair = json.loads(output(CLI, "demo", "replication", "--json"))
assert pair["cleaned"] and pair["verdict"] == "PASS"
assert pair["baseline"] == {"primary": 100, "replica": 100}
assert pair["detached"] == {"primary": 125, "replica": 100}
assert pair["recovered"] == {"primary": 125, "replica": 125}
assert resources() == before
print("Verified replica divergence, convergence and cleanup.")
