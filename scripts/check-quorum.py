"""Measure Sentinel's ability to authorize failover separately from data replication.

Only the two Sentinel peers are stopped. The Redis primary and replica keep
running throughout, so this exercise cannot establish promotion or durability.
"""
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
import uuid

FIXTURE = Path(__file__).resolve().parents[1] / "examples" / "quorum"
PROJECT = "chaosys-test-" + uuid.uuid4().hex
ENV = {"PATH": os.environ["PATH"], "DOCKER_HOST": "unix:///var/run/docker.sock"}


def docker(*args, timeout=15):
    return subprocess.check_output(
        ["docker", *args], cwd=FIXTURE, env=ENV, text=True, timeout=timeout
    ).strip()


def compose(*args, timeout=15):
    return docker("compose", "--env-file", "/dev/null", "-p", PROJECT,
                  "-f", "compose.yaml", *args, timeout=timeout)


def cli(node, *args):
    return compose("exec", "-T", node, "redis-cli", *args)


def sentinel(output, command):
    return cli("observer", "-p", "26379", output, "SENTINEL", command, "lab")


def quorum(expected):
    # A container stopping is not proof that the observer detected its loss.
    deadline = time.monotonic() + 35
    while True:
        line = sentinel("--raw", "CKQUORUM")
        reply = re.match(r"^(OK|NOQUORUM) (\d+) usable Sentinels\.", line)
        if not reply:
            raise RuntimeError(f"Unrecognized CKQUORUM response: {line}")
        usable = int(reply[2])
        if usable == expected or time.monotonic() >= deadline:
            return usable, reply[1] == "OK"
        time.sleep(0.5)


def replicated():
    # A fresh marker prevents a stale read from satisfying a later phase.
    value = uuid.uuid4().hex
    if cli("primary", "--raw", "SET", "probe", value, "EX", "60") != "OK":
        return False
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if cli("replica", "--raw", "GET", "probe") == value:
            return True
        time.sleep(0.25)
    return False


def exercise():
    compose("up", "-d", "--wait", "--wait-timeout", "45",
            "--pull", "never", "--no-build", timeout=100)
    evidence = {"usable": [], "quorum": [], "replicated": []}
    for expected in (3, 2, 1, 3):
        if expected == 2:
            compose("stop", "-t", "3", "peer1")
        elif expected == 1:
            compose("stop", "-t", "3", "peer2")
        elif evidence["usable"]:
            compose("start", "peer1", "peer2", timeout=45)
        count, authorized = quorum(expected)
        master = json.loads(sentinel("--json", "MASTER"))
        membership = (int(master["num-other-sentinels"]) + 1, int(master["quorum"]))
        if not evidence["usable"]:
            evidence["members"], evidence["required"] = membership
        elif membership != (evidence["members"], evidence["required"]):
            raise RuntimeError("Sentinel membership or quorum threshold changed.")
        evidence["usable"].append(count)
        evidence["quorum"].append(authorized)
        evidence["replicated"].append(replicated())
    return evidence


def cleanup():
    compose("down", "-v", "--timeout", "4", timeout=60)
    label = f"label=com.docker.compose.project={PROJECT}"
    for resource in ["container", "network", "volume"]:
        args = ["-a"] if resource == "container" else []
        if docker(resource, "ls", *args, "--filter", label, "-q"):
            raise RuntimeError(f"Cleanup incomplete for {PROJECT}: {resource} remains")


def interrupt(signum, frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    print(f"Redis Sentinel lab {PROJECT}", file=sys.stderr)
    signal.signal(signal.SIGTERM, interrupt)
    try:
        report = exercise()
    finally:
        cleanup()
    print(json.dumps({**report, "cleaned": True}))
