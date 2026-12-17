#!/usr/bin/env python3
"""Opt-in live proxy benchmark. See docs/benchmark-http.md."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
CLI = Path(os.environ.get("CHAOSYS_BIN", ROOT / "target/debug/chaosys")).resolve()
IMAGES = {
    "nginx": "nginx:1.28-alpine@sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236",
    "caddy": "caddy:2-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0",
    "haproxy": "haproxy:3.2-alpine@sha256:b3e936bc948e6f0ad5adc6e9871ec3a2b4b5693786340bb2dc41b4d106e98721",
    "httpd": "httpd:2.4-alpine@sha256:5f1037c652aeef1cba075073b478cccb3427c3926acf939f838f3eba33425b34",
    "traefik": "traefik:v3.5@sha256:16acb89c6db341182970d6fdafece31303b0a380a8ed7aa51682e225229bf1d2",
}
NODE = "node:24-alpine@sha256:deb5d6677935319519001805859a80efb24b45a7e9e291f574809f3b938eba6f"
STATUS = {"http-429": 429, "http-500": 500, "http-503": 503, "delay": 200}


def build():
    # Build on the same local engine that the isolated runner will use.
    env = dict(os.environ, DOCKER_HOST="unix:///var/run/docker.sock")
    env.pop("DOCKER_CONTEXT", None)
    env.pop("BUILDX_BUILDER", None)
    subprocess.run(
        ["docker", "build", "--load", "-t", "chaosys-bench-pricing:local", "-f", "-", "examples/compose"],
        input=f'FROM {NODE}\nUSER node\nCOPY --chmod=0444 pricing.ts /pricing.ts\nCMD ["node","/pricing.ts"]\n',
        cwd=ROOT, env=env, text=True, stdout=sys.stderr, check=True,
    )
    for name, base in IMAGES.items():
        subprocess.run(
            ["docker", "build", "--load", "-t", f"chaosys-bench-{name}:local",
             "--build-arg", f"BASE={base}", "examples/benchmark"],
            cwd=ROOT, env=env, stdout=sys.stderr, check=True,
        )


def verify(report, extended):
    codes = dict(STATUS)
    if extended:
        codes.update({"http-404": 404, "http-408": 408, "http-409": 409,
                      "http-502": 502, "http-504": 504, "empty-body": 200,
                      "malformed-json": 200, "missing-fields": 200})
    rows = report["results"]
    if (report["verdict"] != "FAIL" or report["planned"] != len(codes)
            or len(rows) != len(codes) or {r["fault"] for r in rows} != codes.keys()):
        raise ValueError(report)
    for row in rows:
        fault = row["fault"]
        expected = codes[fault]
        if (row["verdict"] != ("PASS" if fault == "delay" else "FAIL")
                or row["hits"] != 1 or row["cleared"] is not True):
            raise ValueError(row)
        for phase in ("baseline", "during", "recovery"):
            sample, = row[phase]
            status = expected if phase == "during" else 200
            bad_json = extended and phase == "during" and (expected != 200 or fault in {"empty-body", "malformed-json"})
            if sample["status"] != status or sample["error"] != ("expected JSON" if bad_json else None):
                raise ValueError(row)
            if extended and status == 200 and not bad_json:
                should_match = phase != "during" or fault != "missing-fields"
                if sample["assertion"] is not should_match:
                    raise ValueError(row)
        if fault == "delay" and row["during"][0]["elapsed_ms"] < 750:
            raise ValueError(row)


def exercise(name, project, extended):
    (project / "compose.yaml").write_text(f"""services:
  {name}:
    image: chaosys-bench-{name}:local
    expose: ['8080']
    environment:
      SERVER: {name}
      PRICING_URL: http://pricing:48081
    depends_on: [pricing]
  pricing:
    image: chaosys-bench-pricing:local
    expose: ['48081']
""")

    def invoke(*args, code=0):
        result = subprocess.run([CLI, *args, "--json"], cwd=project, text=True, stdout=subprocess.PIPE)
        if result.returncode != code:
            raise RuntimeError(f"{name} {args} exited {result.returncode}: {result.stdout}")
        return json.loads(result.stdout)

    inventory = invoke("discover")
    if [s["name"] for s in inventory["services"]] != sorted([name, "pricing"]):
        raise ValueError(inventory)
    invoke("init", "--compose", name, "PRICING_URL", "--path", "/price",
           "--trace", *(["--extended", "--assert", "/price_cents", "10000"] if extended else []))
    report = invoke("run", code=1)
    verify(report, extended)
    if invoke("inspect", code=1) != report:
        raise ValueError("Saved report differs from live output")
    print(json.dumps({"server": name, "image": IMAGES[name], "report": report}), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--extended", action="store_true", help="Verify JSON and all HTTP faults")
    args = parser.parse_args()
    build()
    for server in IMAGES:
        with TemporaryDirectory() as directory:
            exercise(server, Path(directory), args.extended)
