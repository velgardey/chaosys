"""Prove that a successful checkout can hide a duplicate charge."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

if not __debug__:
    raise SystemExit("Order verification requires Python assertions. Disable optimization.")

ROOT = Path(__file__).resolve().parents[1]
CLI = (Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/chaosys").resolve()
SOURCE = ROOT / "examples/orders"
os.environ.pop("DOCKER_CONTEXT", None)
os.environ.pop("BUILDX_BUILDER", None)
os.environ["DOCKER_HOST"] = "unix:///var/run/docker.sock"


def check_private(data):
    for marker in (b"receipt-", b"book", b'"sku"'):
        assert marker not in data, "Order data leaked into evidence"


def run(*args, code=0):
    result = subprocess.run([CLI, *args, "--json"], cwd=lab, stdout=subprocess.PIPE)
    check_private(result.stdout)
    assert result.returncode == code, result.stdout
    return json.loads(result.stdout)


def checkout(repaired):
    report = run("test", "--allow-writes", code=0 if repaired else 1)
    assert report["verdict"] == ("PASS" if repaired else "FAIL")
    assert run("report", code=0 if repaired else 1) == report
    row, = report["results"]
    assert row["hits"] == 1 and row["cleared"]
    for phase in ("baseline", "during", "recovery"):
        write, = row[phase]
        assert write["status"] == 201 and write["assertion"] is True and not write["error"]
        read, = write["steps"]
        assert read["status"] == 200 and not read["error"]
        assert read["assertion"] is (repaired or phase != "during")


# Fail locally if the image isn't cached. Never pull dependencies for this check.
subprocess.run(["docker", "image", "inspect", "node:24-alpine"],
               stdout=subprocess.DEVNULL, check=True)
for target in ("checkout", "pricing"):
    subprocess.run(["docker", "build", "--network", "none", "--target", target,
                    "-t", f"chaosys-orders-{target}:local", SOURCE], check=True)

with tempfile.TemporaryDirectory() as tmp:
    lab = Path(tmp)
    shutil.copyfile(SOURCE / "chaosys.yaml", lab / "chaosys.yaml")
    config = lab / "compose.yaml"
    original = (SOURCE / "compose.yaml").read_text()
    config.write_text(original)
    checkout(False)
    print("HTTP 201 concealed a failed charge count during the pricing outage.", flush=True)
    config.write_text(original.replace("DEDUPLICATE_RETRIES: 'off'", "DEDUPLICATE_RETRIES: 'on'"))
    checkout(True)
    pin = run("regress", "--record", "--allow-writes")
    assert pin["recorded"] and pin["verdict"] == "PASS"
    config.write_text(original)
    regression = run("regress", "--allow-writes", code=1)
    assert regression["verdict"] == "FAIL" and regression["changes"]
    assert regression["baseline_run_id"] == pin["baseline_run_id"]
    for path in (lab / ".chaosys").rglob("*"):
        if path.is_file():
            check_private(path.read_bytes())
    print("Verified the repair, detected the regression and checked archive privacy.")
