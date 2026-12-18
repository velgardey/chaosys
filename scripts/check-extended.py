"""Run after check-compose.sh has built the trusted local fixture images."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

if not __debug__:
    raise SystemExit("Extended checks require Python assertions.")

root = Path(__file__).resolve().parents[1]
binary = root / "target/debug/chaosys"


def verify(expected):
    result = subprocess.run([binary, "test", "--json"], cwd=lab, capture_output=True,
                            text=True, timeout=360)
    assert result.returncode == (1 if expected == "FAIL" else 0), result.stdout
    report = json.loads(result.stdout)
    assert report["verdict"] == expected and report["planned"] == 12
    assert not report["errors"] and not report["gaps"]
    assert len({r["fault"] for r in report["results"]}) == 12
    for row in report["results"]:
        assert row["verdict"] == expected and row["cleared"] and row["correlated"]
        assert row["hits"] == 1
        for phase in ("baseline", "during", "recovery"):
            sample, = row[phase]
            assert sample["status"] == 200 and not sample["error"]
            assert sample["assertion"] is (phase != "during" or expected == "PASS")


with tempfile.TemporaryDirectory() as tmp:
    lab = Path(tmp)
    for name in ("compose.yaml", "openapi.yaml"):
        shutil.copyfile(root / "examples/compose" / name, lab / name)
    # First dependency, discovered GET, assertion, trace, full suite, save, skip run.
    subprocess.run([binary, "setup"], cwd=lab, input="1\n\n/price_cents\n10000\ny\n14\ny\nn\n",
                   text=True, check=True, timeout=10)
    # The privacy-first local flow should infer the same twelve checks from the contract.
    manual = (lab / "chaosys.yaml").read_bytes()
    (lab / "chaosys.yaml").rename(lab / "manual.yaml")
    subprocess.run([binary, "start"], cwd=lab, input="1\ns\n", text=True, check=True, timeout=10)
    assert (lab / "chaosys.yaml").read_bytes() == manual
    verify("FAIL")
    config = lab / "compose.yaml"
    config.write_text(config.read_text().replace("'off'", "'on'"))
    verify("PASS")
    print("All 12 price failures behind HTTP 200 detected and repaired.")
