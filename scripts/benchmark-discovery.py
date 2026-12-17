"""Compare static discovery against hand-counted upstream Compose declarations."""

import argparse
import hashlib
import json
import statistics
import subprocess
import tempfile
import time
import urllib.request
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class Case:
    repo: str
    commit: str
    path: str
    sha256: str
    services: str
    dependencies: dict[str, str]


CASES = [
    Case(
        "paperless-ngx/paperless-ngx",
        "2cdc28a0fcad757d404a5602072f0c75e60a4eff",
        "docker/compose/docker-compose.postgres.yml",
        "85206b8ae6cd74db70998de6479b4c1f7b50c077772a1af2c026c9ecb35b689c",
        "broker db webserver",
        {"webserver": "db broker"},
    ),
    Case(
        "immich-app/immich",
        "b4a369daf9d9e7b7c356e7b0f7f5434e2f1820fa",
        "docker/docker-compose.yml",
        "041327c1bbe4cdac338e6fc4be4fa065cd0b9182cf37f929f2239aed0346b2f8",
        "immich-server immich-machine-learning redis database",
        {"immich-server": "redis database"},
    ),
    Case(
        "plausible/community-edition",
        "33a33aae8838e77f2fd6d318ca5d68c59473368d",
        "compose.yml",
        "b50a6837a33d5e86c37103866e179300e4ad4f41f1daeeb977438207dd4569ff",
        "plausible_db plausible_events_db plausible",
        {"plausible": "plausible_db plausible_events_db"},
    ),
    Case(
        "mattermost/docker",
        "7ead5a1af03ee3641302386b85faf2c8580b4296",
        "docker-compose.yml",
        "9c0f5a2c928c575a4b8281dfa859480aadd53f4a907f45fbe1afaacdbf199ef6",
        "postgres mattermost",
        {"mattermost": "postgres"},
    ),
    Case(
        "apache/superset",
        "f9b69249057ad080de07758d009fda9e2c7edf89",
        "docker-compose.yml",
        "8c732b53e3f208bc875a521bd56dca3bd49a5f42a1c6eca4bcb571fffcd1ae82",
        "nginx redis db superset superset-websocket superset-init superset-node "
        "superset-worker superset-worker-beat superset-tests-worker",
        {
            "superset": "superset-init",
            "superset-websocket": "redis",
            "superset-init": "db redis",
            "superset-worker": "superset-init",
            "superset-worker-beat": "superset-worker",
            "superset-tests-worker": "superset-init",
        },
    ),
]


def measure(case, binary):
    url = f"https://raw.githubusercontent.com/{case.repo}/{case.commit}/{case.path}"
    with urllib.request.urlopen(url, timeout=30) as response:
        data = response.read(1024 * 1024)
    if hashlib.sha256(data).hexdigest() != case.sha256:
        raise ValueError("unexpected Compose SHA-256")

    expected = sorted(
        (source, target)
        for source, targets in case.dependencies.items()
        for target in targets.split()
    )
    samples = []
    with tempfile.TemporaryDirectory() as directory:
        Path(directory, "compose.yaml").write_bytes(data)
        for _ in range(5):
            start = time.perf_counter()
            output = subprocess.check_output(
                [binary, "discover", "--json"], cwd=directory, timeout=30
            )
            samples.append((time.perf_counter() - start) * 1000)
            report = json.loads(output)
            names = sorted(s["name"] for s in report["services"])
            pairs = sorted(
                (e["from"], e["to"])
                for e in report["edges"]
                if e["source"] == "depends_on"
            )
            if names != sorted(case.services.split()) or pairs != expected:
                raise ValueError(f"unexpected inventory: {names=} {pairs=}")

    return {
        "repo": case.repo,
        "median_ms": round(statistics.median(samples), 2),
        "services": len(names),
        "depends_on": len(pairs),
        "inferred": [e for e in report["edges"] if e["source"] != "depends_on"],
        "candidates": len(report["candidates"]),
        "ports": {s["name"]: s["ports"] for s in report["services"] if s["ports"]},
        "healthchecks": sorted(s["name"] for s in report["services"] if s["healthcheck"]),
        "fixture_changes": {s["name"]: s["fixture_changes"] for s in report["services"]
                            if s["fixture_changes"]},
        "warnings": report["warnings"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/chaosys"))
    binary = parser.parse_args().binary.resolve(strict=True)
    failed = False
    for case in CASES:
        try:
            result = measure(case, binary)
        except (OSError, subprocess.SubprocessError, ValueError, KeyError) as error:
            result = {"repo": case.repo, "error": str(error)}
            failed = True
        print(json.dumps(result), flush=True)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
