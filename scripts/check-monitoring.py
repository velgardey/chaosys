"""Opt-in real service test. Never connect to a user's monitoring environment."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "examples/monitoring"
CLI = (Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/chaosys").resolve()


def prepare_images():
    env = dict(os.environ, DOCKER_HOST="unix:///var/run/docker.sock")
    env.pop("DOCKER_CONTEXT", None)
    env.pop("BUILDX_BUILDER", None)
    image = "prom/prometheus@sha256:63805ebb8d2b3920190daf1cb14a60871b16fd38bed42b857a3182bc621f4996"
    cached = subprocess.run(["docker", "image", "inspect", image], env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if cached.returncode:
        subprocess.run(["docker", "pull", image], check=True, env=env)
    subprocess.run(["docker", "build", "--load", "-t", "chaosys-monitoring:local", FIXTURE],
                   check=True, env=env)


def verify(report):
    if report["verdict"] != "FAIL" or report["planned"] != 2 or report["gaps"] or report["errors"]:
        raise ValueError(report)
    outage, delay = report["results"]
    for row in (outage, delay):
        if not row["correlated"] or row["hits"] != 1 or row["verdict"] != "FAIL" or row["cleared"] is not True:
            raise ValueError(row)
        for phase in ("baseline", "recovery"):
            sample, = row[phase]
            if sample["status"] != 200 or sample["assertion"] is not True or sample["error"]:
                raise ValueError(sample)
    if "received 503" not in outage["reason"] or "600 ms deadline" not in delay["reason"]:
        raise ValueError("Missing status or duration evidence")
    interrupted, = outage["during"]
    delayed, = delay["during"]
    if outage["fault"] != "http-503" or interrupted["status"] != 503:
        raise ValueError(interrupted)
    if (delay["fault"] != "delay" or delayed["status"] != 200 or delayed["error"]
            or delayed["assertion"] is not True or delayed["elapsed_ms"] < 750):
        raise ValueError(delayed)
    print(f"Grafana → Prometheus   503 propagated   ·   HTTP 200 in {delayed['elapsed_ms']} ms "
          "exceeded 600 ms   ·   both recovered")


if __name__ == "__main__":
    prepare_images()
    with tempfile.TemporaryDirectory() as directory:
        for name in ("compose.yaml", "chaosys.yaml"):
            shutil.copyfile(FIXTURE / name, Path(directory, name))
        run = subprocess.run([CLI, "test", "--json"], cwd=directory,
                             stdout=subprocess.PIPE, text=True)
        if run.returncode != 1:
            raise RuntimeError(f"Expected two contract failures, got {run.returncode}: {run.stdout}")
        verify(json.loads(run.stdout))
