"""Gather post-convergence evidence on a disposable, hosted CI kind cluster.

Scale a Kubernetes Deployment behind a ClusterIP. Each HTTP request opens a
fresh TCP connection. A second service stays available throughout the test.
Only the Rust verifier decides whether the observed phase counts pass.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import uuid

FIXTURE = Path(__file__).resolve().parents[1] / "examples/pods"
NS = f"chaosys-pods-{uuid.uuid4().hex}"
CONTEXT = "kind-chaosys-ci"
SECURITY = {
    "allowPrivilegeEscalation": False,
    "capabilities": {"drop": ["ALL"]},
    "runAsNonRoot": True,
    "runAsUser": 101,
    "seccompProfile": {"type": "RuntimeDefault"},
}


def kubectl(*args, stdin=None):
    return subprocess.check_output(
        ["kubectl", "--context", CONTEXT, "--namespace", NS, *args],
        input=stdin, text=True, timeout=105,
    ).strip()


def create(kind, name, spec, version="v1"):
    obj = {"apiVersion": version, "kind": kind, "metadata": {"name": name}, "spec": spec}
    return json.loads(kubectl("create", "-f", "-", "-o", "json", stdin=json.dumps(obj)))


def pod_spec(name, image, command, **extra):
    return {
        "automountServiceAccountToken": False,
        "terminationGracePeriodSeconds": 2,
        "containers": [{
            "name": name, "image": image, "imagePullPolicy": "Never",
            "command": command, "securityContext": SECURITY,
            "resources": {"limits": {"cpu": "500m", "memory": "128Mi"}},
            **extra,
        }],
    }


def deploy(name, replicas):
    labels = {"app": name}
    config = (FIXTURE / "nginx.conf").read_text()
    command = ["sh", "-ec", "cat >/tmp/nginx.conf <<'EOF'\n" + config +
               "EOF\nexec nginx -c /tmp/nginx.conf -g 'daemon off;'"]
    spec = pod_spec(name, "nginx:1.28-alpine", command,
                    readinessProbe={"httpGet": {"path": "/", "port": 8080}, "periodSeconds": 1})
    create("Deployment", name, {
        "replicas": replicas, "selector": {"matchLabels": labels},
        "template": {"metadata": {"labels": labels}, "spec": spec},
    }, "apps/v1")
    service = create("Service", name, {
        "type": "ClusterIP", "selector": labels, "ports": [{"port": 8080}],
    })
    return service["spec"]["clusterIP"] + ":8080"


def endpoints(name):
    selector = f"kubernetes.io/service-name={name}"
    slices = json.loads(kubectl("get", "endpointslices", "-l", selector, "-o", "json"))["items"]
    if not slices:
        return None
    ready = set()
    for item in slices:
        for endpoint in item.get("endpoints") or []:
            if not endpoint["conditions"].get("ready") or endpoint["conditions"].get("terminating"):
                return None
            ready.add(endpoint["targetRef"]["name"])
    return ready


def settled(name, expected):
    deadline = time.monotonic() + 80
    while time.monotonic() < deadline:
        ready = endpoints(name)
        if ready is not None and len(ready) == expected:
            time.sleep(2)  # Allow kube-proxy to consume the EndpointSlice update.
            if endpoints(name) == ready:
                return ready
        time.sleep(1)
    raise TimeoutError(f"{name} failed to converge to {expected} ready endpoints")


def exercise():
    target = deploy("target", 3)
    control = deploy("control", 1)
    create("Pod", "probe", pod_spec("probe", "python:3.13-alpine", ["sleep", "1200"]))
    kubectl("wait", "--for=condition=Ready", "pod/probe", "--timeout=90s")
    healthy = settled("control", 1)
    script = (FIXTURE / "probe.py").read_text()
    evidence = {key: [] for key in ("endpoints", "attempts", "successes", "responders", "control")}
    for count in (3, 2, 0, 3):
        kubectl("scale", "deployment/target", f"--replicas={count}")
        ready = settled("target", count)
        sample = json.loads(kubectl("exec", "-i", "probe", "--", "python", "-",
                                    target, control, stdin=script))
        if endpoints("target") != ready or endpoints("control") != healthy:
            raise RuntimeError("Endpoint membership changed while sampling")
        if not set(sample["responders"]).issubset(ready):
            raise RuntimeError("Unexpected Nginx responder")
        if sample["concurrency"] != evidence.setdefault("concurrency", sample["concurrency"]):
            raise RuntimeError("Inconsistent load profile")
        evidence["endpoints"].append(len(ready))
        evidence["responders"].append(len(sample["responders"]))
        control_replies = sample["control"]
        evidence["control"].append(len(control_replies) == 2 and set(control_replies) == healthy)
        for key in ("attempts", "successes"):
            evidence[key].append(sample[key])
        print(f"{len(ready)} ready, {sample['successes']}/{sample['attempts']} HTTP 200", file=sys.stderr)
    return evidence


def main():
    if os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted":
        raise SystemExit("Requires a fresh GitHub-hosted runner")
    if kubectl("get", "nodes", "-o", "name") != "node/chaosys-ci-control-plane":
        raise SystemExit("Expected a single disposable chaosys-ci kind node")
    kubectl("create", "namespace", NS)
    try:
        evidence = exercise()
    finally:
        kubectl("delete", "namespace", NS, "--wait=true", "--timeout=90s")
    if kubectl("get", "namespace", NS, "--ignore-not-found", "-o", "name"):
        raise RuntimeError("Namespace cleanup incomplete")
    print(json.dumps({**evidence, "cleaned": True}))


if __name__ == "__main__":
    main()
