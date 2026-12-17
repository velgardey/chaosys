"""Verify isolated Redis primary restart without promoting the replica."""
import json
import os
from pathlib import Path
import subprocess

if not __debug__:
    raise SystemExit("Redis outage verification requires Python assertions.")

os.chdir(Path(__file__).resolve().parents[1])
cli = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/chaosys"
os.environ.pop("DOCKER_CONTEXT", None)
os.environ["DOCKER_HOST"] = "unix:///var/run/docker.sock"


def resources():
    names = set()
    for command in (["ps", "-a", "--format", "{{.Names}}"],
                    ["network", "ls", "--format", "{{.Name}}"]):
        lines = subprocess.check_output(["docker", *command], text=True, timeout=15)
        names.update(line for line in lines.splitlines() if line.startswith("chaosys-test-"))
    return names


before = resources()
run = subprocess.run([cli, "demo", "outage", "--json"], stdout=subprocess.PIPE, timeout=240)
assert run.returncode == 0, run.stdout
report = json.loads(run.stdout)
assert report["scope"] == "outage" and report["verdict"] == "PASS"
assert report["link"] == "disconnected"
assert report["replica_write"] == "READONLY"
assert report["prices"] == {
    "baseline": {"primary": 100, "replica": 100},
    "last_read": 100,
    "restarted": {"primary": 100, "replica": 100},
    "recovered": {"primary": 125, "replica": 125},
}
assert report["cleaned"] and not (resources() - before)
print("Verified Redis disconnection, read-only access, restart, replication and cleanup.")
