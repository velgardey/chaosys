"""Linux smoke checks for the interactive CLI, cancellation and CI fallback."""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile

if not __debug__:
    raise SystemExit("Terminal verification requires Python assertions. Disable optimization.")

binary = Path("target/debug/chaosys").resolve()
env = dict(os.environ, TERM="xterm-256color", PATH=f"{binary.parent}:{os.environ['PATH']}")
for key in ("NO_COLOR", "CI", "CHAOSYS_TOKEN"):
    env.pop(key, None)


def check_terminal(folder, **extra):
    return subprocess.check_output(
        ["script", "-qec", "chaosys lab", "/dev/null"],
        env={**env, **extra}, cwd=folder, timeout=20, text=True
    )


with tempfile.TemporaryDirectory() as work:
    # A real terminal enters the privacy gate. An empty answer exits before scanning.
    for ci in (False, True):
        screen = subprocess.check_output(
            ["script", "-qec", "chaosys", "/dev/null"], input="\n", cwd=work,
            env={**env, **({"CI": "true"} if ci else {})}, timeout=10, text=True,
        )
        assert ("Privacy for this session" in screen) == (not ci)
        assert "Discovery  /  local evidence" not in screen
        assert not list(Path(work).iterdir())
    interactive = check_terminal(work)
    assert "⠋" in interactive and "⠙" in interactive and "4/4 passed" in interactive
    assert "━━━━━━━━━━" in interactive and "\033[" in interactive
    for option in ({"CI": "true"}, {"NO_COLOR": "1"}):
        plain = check_terminal(work, **option)
        assert "\033[" not in plain and "4/4 passed" in plain

    # Wait until the delayed request is active, then interrupt the controller.
    proc = subprocess.Popen(
        [binary, "lab"], cwd=work, env=env, stderr=subprocess.PIPE, text=True
    )
    try:
        for line in proc.stderr:
            if "delay  /  Fault active" in line:
                proc.send_signal(signal.SIGINT)
                break
        assert proc.wait(timeout=15) == 2
        data = json.loads((Path(work) / ".chaosys-last.json").read_text())
        assert data["verdict"] == "ABORTED"
        assert data["results"][-1]["cleared"] is True
        assert data["results"][-1]["recovery"][0]["status"] == 200
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
print("TTY animation, CI, NO_COLOR, cancellation and recovery passed")
