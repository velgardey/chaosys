"""Build an isolated Node pair from source and detect a synthetic catalog defect."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CLI = (Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/chaosys").resolve()

with tempfile.TemporaryDirectory() as work:
    for name in ("catalog.ts", "pricing.ts"):
        shutil.copyfile(ROOT / "examples" / "compose" / name, Path(work) / name)
    subprocess.run([CLI, "prepare", "--node", "catalog.ts", "48080", "PRICING_URL",
                    "pricing.ts", "48081", "--build"], cwd=work, check=True)
    lab = Path(work) / "chaosys-lab"
    subprocess.run([CLI, "init", "--compose", "--path", "/catalog", "--trace",
                    "--assert", "/price_cents", "10000"], cwd=lab, check=True)
    result = subprocess.run([CLI, "test", "--json"], cwd=lab, stdout=subprocess.PIPE)
    report = json.loads(result.stdout)
    if result.returncode != 1 or report["verdict"] != "FAIL" or len(report["results"]) != 4:
        raise RuntimeError("Expected the faulty catalog to fail four checks")
    for row in report["results"]:
        if row["hits"] != 1 or not row["cleared"] or row["during"][0]["assertion"] is not False:
            raise RuntimeError("Missing evidence of a price failure during the fault")
        if not all(row[phase][0]["assertion"] for phase in ("baseline", "recovery")):
            raise RuntimeError("Catalog was unhealthy outside the fault window")
