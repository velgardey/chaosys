"""Opt-in real service test. Never connect to a user's monitoring environment."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import argparse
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


def verify(report, extended):
    expected = {"http-503": 503, "delay": 200}
    if extended:
        expected.update({"http-429": 429, "http-500": 500, "http-502": 502,
                         "http-504": 504, "malformed-json": 200, "empty-body": 200,
                         "http-404": 404, "http-408": 408, "http-409": 409,
                         "missing-fields": 200})
    rows = report["results"]
    if (report["verdict"] != "FAIL" or report["planned"] != len(expected)
            or len(rows) != len(expected) or report["gaps"] or report["errors"]
            or {row["fault"] for row in rows} != expected.keys()):
        raise ValueError(report)
    for row in rows:
        if (not row["correlated"] or row["hits"] != 1
                or row["verdict"] != "FAIL" or row["cleared"] is not True):
            raise ValueError(row)
        for phase in ("baseline", "recovery"):
            sample, = row[phase]
            if sample["status"] != 200 or sample["assertion"] is not True or sample["error"]:
                raise ValueError(sample)
        fault = row["fault"]
        during, = row["during"]
        if during["status"] != expected[fault]:
            raise ValueError(row)
        if fault == "delay":
            if (during["error"] or during["assertion"] is not True or during["elapsed_ms"] < 750
                    or "600 ms deadline" not in row["reason"]):
                raise ValueError(row)
        elif fault in {"malformed-json", "empty-body"}:
            if during["error"] != "expected JSON":
                raise ValueError(row)
        elif fault == "missing-fields":
            if (during["error"] or during["assertion"] is not False
                    or "JSON assertion failed" not in row["reason"]):
                raise ValueError(row)
        elif f"received {expected[fault]}" not in row["reason"]:
            raise ValueError(row)
        print(f"{fault:16} HTTP {during['status']}  {during['elapsed_ms']} ms  ·  recovered")


def exercise(extended):
    with tempfile.TemporaryDirectory() as directory:
        shutil.copyfile(FIXTURE / "compose.yaml", Path(directory, "compose.yaml"))
        if extended:
            subprocess.run(
                [CLI, "init", "--compose", "--extended", "--trace", "--max-ms", "600",
                 "--assert", "/status", '"success"', "--path",
                 "/api/datasources/proxy/uid/labmetrics/api/v1/status/buildinfo", "--json"],
                cwd=directory, check=True, stdout=subprocess.DEVNULL,
            )
        else:
            shutil.copyfile(FIXTURE / "chaosys.yaml", Path(directory, "chaosys.yaml"))
        run = subprocess.run([CLI, "test", "--json"], cwd=directory,
                             stdout=subprocess.PIPE, text=True)
        if run.returncode != 1:
            raise RuntimeError(f"Expected contract failures, got {run.returncode}: {run.stdout}")
        return json.loads(run.stdout)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--extended", action="store_true", help="generate and exercise the full fault catalog")
    args = parser.parse_args()
    prepare_images()
    verify(exercise(args.extended), args.extended)
