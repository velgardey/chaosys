"""Verify that a second real dependency stays healthy while the chosen edge fails."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

if not __debug__:
    raise SystemExit("Storefront verification requires Python assertions. Disable optimization.")

ROOT = Path(__file__).resolve().parents[1]
CLI = (Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/chaosys").resolve()
SHOWCASE = sys.argv[1:] == ["--showcase"]
os.environ.pop("DOCKER_CONTEXT", None)
os.environ.pop("BUILDX_BUILDER", None)
os.environ["DOCKER_HOST"] = "unix:///var/run/docker.sock"


def show(*args):
    """Render offline commands without repeating any experiments."""
    if SHOWCASE:
        subprocess.run([CLI, *args], cwd=lab, check=True)


def run(*args, code=0):
    result = subprocess.run([CLI, *args, "--json"], cwd=lab, stdout=subprocess.PIPE, text=True)
    assert result.returncode == code, result.stdout
    return json.loads(result.stdout)


for target, source, image in [
    ("pricing", "compose", "example-pricing"),
    ("stock", "storefront", "stock"),
    ("storefront", "storefront", "storefront"),
]:
    subprocess.run(["docker", "build", "--target", target, "-t",
                    f"chaosys-{image}:local", ROOT / "examples" / source], check=True)

with tempfile.TemporaryDirectory() as tmp:
    lab = Path(tmp)
    for name in ["compose.yaml", "chaosys.yaml"]:
        shutil.copyfile(ROOT / "examples/storefront" / name, lab / name)
    show("discover")
    show("plan")
    assert len(run("discover")["candidates"]) == 2
    assert run("plan")["services"] == ["pricing", "stock", "storefront"]
    assert run("doctor")["ready"]
    broken = run("test", code=1)
    assert broken["results"][0]["during"][0]["assertion"] is False
    print("Price fallback off   · HTTP 200 lost the price during the outage", flush=True)
    config = lab / "compose.yaml"
    config.write_text(config.read_text().replace("'off'", "'on'"))
    fixed = run("test")
    assert fixed["verdict"] == "PASS"
    assert any("outside this plan" in w and "malformed-json" in w for w in fixed["warnings"])
    assert run("compare", broken["run_id"])["after"] == "PASS"
    assert run("report") == fixed
    print("Price fallback on    · HTTP 200 retained the price and stock stayed available", flush=True)
    show("compare", broken["run_id"])
    for report in [broken, fixed]:
        row = report["results"][0]
        assert row["cleared"] and row["hits"] == 1
        for phase in ["baseline", "during", "recovery"]:
            step, = row[phase][0]["steps"]
            assert step["assertion"] and step["status"] == 200
    # A saved PASS must include the expected prefix evidence in every phase.
    fixed["results"][0]["recovery"][0]["steps"].clear()
    archive = lab / ".chaosys/runs" / fixed["run_id"] / "report.json"
    archive.write_text(json.dumps(fixed))
    assert run("report", code=2)["verdict"] == "ERROR"
    print("Verified stock isolation, price failure, recovery, repair and archive rejection.")

    pin = run("regress", "--record")
    assert pin["recorded"] and pin["verdict"] == "PASS"
    assert run("regress")["verdict"] == "PASS"
    config.write_text(config.read_text().replace("'on'", "'off'"))
    regression = run("regress", code=1)
    assert regression["verdict"] == "FAIL" and regression["changes"]
    assert regression["baseline_run_id"] == pin["baseline_run_id"]
    print("Verified the pinned repair and caught its reintroduction.")
