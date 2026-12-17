"""Verify the disposable PostgreSQL failure and recovery controls."""
import json
import os
from pathlib import Path
import re
import subprocess

if not __debug__:
    raise SystemExit("Transaction verification requires Python assertions.")

os.chdir(Path(__file__).resolve().parents[1])
os.environ.pop("DOCKER_CONTEXT", None)
os.environ["DOCKER_HOST"] = "unix:///var/run/docker.sock"
CLI = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/chaosys"


subprocess.run(["cargo", "build", "--locked", "-p", "chaosys"], check=True)
report = json.loads(subprocess.check_output([CLI, "demo", "postgres", "--json"]))
assert report["scope"] == "postgres-transactions"
assert report["verdict"] == "PASS" and report["cleaned"] is True
assert report["phases"] == ["baseline", "after-failure", "after-commit"]
assert report["results"] == [
    {"fault": fault, "signal": signal, "stock": [10, 10, 9]}
    for fault, signal in [
        ("backend-disconnect", "writer terminated"),
        ("statement-timeout", "57014"),
        ("read-only-write", "25006"),
    ]
]
# Human output names this project so a concurrent lab cannot skew cleanup checks.
human = subprocess.check_output([CLI, "demo", "postgres"], text=True, stderr=subprocess.STDOUT)
project = re.search(r"chaosys-test-[0-9a-f]{32}", human).group()
for row in report["results"]:
    assert row["fault"] in human and row["signal"] in human
for args in (["ps", "-a"], ["network", "ls"], ["volume", "ls"]):
    assert not subprocess.check_output([
        "docker", *args, "-q", "--filter", f"label=com.docker.compose.project={project}"
    ]).strip()
print("PostgreSQL transaction controls passed")
