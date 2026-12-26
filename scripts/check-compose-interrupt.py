"""Interrupt a disposable Compose worker while it waits for an absent listener."""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

if not __debug__:
    raise SystemExit("Interrupt verification requires Python assertions. Disable optimization.")

# Observe the same local engine as the CLI, regardless of the active context.
os.environ.pop("DOCKER_CONTEXT", None)
os.environ["DOCKER_HOST"] = "unix:///var/run/docker.sock"
root = Path(__file__).resolve().parents[1]
binary = Path(os.environ.get("CHAOSYS_BIN", root / "target/debug/chaosys")).resolve()


def labs(kind):
    args = ["ps", "-a"] if kind == "containers" else ["network", "ls"]
    names = subprocess.check_output(["docker", *args, "--filter", "name=chaosys-test-",
                                     "--format", "{{.Names}}" if kind == "containers" else "{{.Name}}"],
                                    text=True, timeout=10)
    return set(names.splitlines())


with tempfile.TemporaryDirectory() as tmp:
    fixture = root / "examples/compose"
    project = Path(tmp)
    for name in ["compose.yaml", "chaosys.yaml"]:
        content = (fixture / name).read_text().replace("pricing:48081", "pricing:48082")
        (project / name).write_text(content)
    containers = labs("containers")
    networks = labs("networks")
    for sig in [signal.SIGINT, signal.SIGTERM]:
        with subprocess.Popen([binary, "compose", "doctor", "--json"], cwd=tmp,
                              stdout=subprocess.PIPE, text=True) as run:
            deadline = time.monotonic() + 35
            while not any("chaosys-cli-run-" in n for n in labs("containers") - containers):
                assert run.poll() is None and time.monotonic() < deadline, "Worker did not start"
                time.sleep(0.2)
            run.send_signal(sig)
            output, _ = run.communicate(timeout=45)
            assert run.returncode == 2 and "interrupted" in json.loads(output)["error"], output
        assert labs("containers") == containers, "Leaked Compose container"
        assert labs("networks") == networks, "Leaked Compose network"
        print(sig.name, "cleanup verified")
