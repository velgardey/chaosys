"""Run only in a clean build VM. Linux loads the packaged images into Docker."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

name = sys.argv[1]
windows = os.name == "nt"
archive = Path("dist") / (name + (".zip" if windows else ".tar.gz"))


def run(*args, expected=0):
    result = subprocess.run([binary, *args, "--json"], cwd=example, stdout=subprocess.PIPE,
                            text=True, timeout=240)
    if result.returncode != expected:
        raise RuntimeError(f"{args} exited {result.returncode}: {result.stdout}")
    return json.loads(result.stdout)


with tempfile.TemporaryDirectory() as work:
    shutil.unpack_archive(archive, work)
    package = Path(work) / name
    binary = package / ("chaosys.exe" if windows else "chaosys")
    example = package / "example"
    # Use a disposable profile and an offline preview. No API key is needed.
    profile = Path(work).resolve() / "settings"
    env = dict(os.environ, XDG_CONFIG_HOME=str(profile), APPDATA=str(profile))
    for key in ("CHAOSYS_AI_URL", "CHAOSYS_AI_KEY", "CHAOSYS_AI_MODEL",
                "OPENAI_API_ENDPOINT", "OPENAI_MODEL_NAME", "OPENAI_API_KEY", "OPENAI_REASONING_EFFORT"):
        env.pop(key, None)
    subprocess.run([binary, "config", "ai"], env=env, cwd=example, check=True, timeout=15,
                   input="https://sample.openai.azure.com\ntest-model\nlow\nn\n", text=True)
    preview = json.loads(subprocess.check_output(
        [binary, "setup", "--ai-preview", "--json"], env=env, cwd=example, timeout=15))
    if preview["reasoning_effort"] != "low" or preview["model"] != "test-model":
        raise RuntimeError("Packaged AI configuration failed")
    if run("lab")["verdict"] != "PASS":
        raise RuntimeError("Packaged simulator did not pass")
    if sys.platform == "linux":
        # No prior bootstrap. The first doctor invocation must import the bundle.
        if not run("doctor")["ready"]:
            raise RuntimeError("Storefront did not start")
        if run("test", expected=1)["verdict"] != "FAIL":
            raise RuntimeError("Missing price went undetected")
        config = example / "compose.yaml"
        config.write_text(config.read_text().replace("'off'", "'on'"))
        if run("test")["verdict"] != "PASS":
            raise RuntimeError("Storefront repair failed")
