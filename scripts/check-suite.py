"""Exercise both storefront edges after check-storefront.py builds the local images."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import uuid

if not __debug__:
    raise SystemExit("Suite verification requires Python assertions. Disable optimization.")

ROOT = Path(__file__).resolve().parents[1]
CLI = (Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/chaosys").resolve()
FIXTURE = ROOT / "examples/storefront"
os.environ.pop("DOCKER_CONTEXT", None)
os.environ["DOCKER_HOST"] = "unix:///var/run/docker.sock"


def resources():
    names = set()
    for command in (["ps", "-a", "--format", "{{.Names}}"],
                    ["network", "ls", "--format", "{{.Name}}"],
                    ["volume", "ls", "--format", "{{.Name}}"]):
        output = subprocess.check_output(["docker", *command], text=True, timeout=15)
        names.update(name for name in output.splitlines() if name.startswith("chaosys-test-"))
    return names


def suite(*args, code=0):
    result = subprocess.run([CLI, "suite", *args, "--json"], cwd=lab, text=True,
                            stdout=subprocess.PIPE, timeout=600)
    assert result.returncode == code, result.stdout
    return json.loads(result.stdout)


def verify_run(verdict, code):
    result = suite("run", code=code)
    assert result["verdict"] == result["application_verdict"] == verdict
    assert result["scope"] == "application" and result["controls"] == []
    archive = Path(result["archive"])
    assert archive.parent == Path(".chaosys/suites") and archive.suffix == ".json"
    assert json.loads((lab / archive).read_text()) == result
    assert latest.read_text() == previous
    assert not (resources() - before), "Leaked resources from the application suite"
    return result["applications"]


def verify_edge(application, path, fault, verdict):
    report = application["report"]
    assert report["scope"] == "compose" and report["verdict"] == verdict
    row, = report["results"]
    assert row["path"] == path and row["fault"] == fault
    assert row["verdict"] == verdict and row["correlated"] and row["cleared"]
    assert row["hits"] == 1
    for phase in ("baseline", "during", "recovery"):
        sample, = row[phase]
        assert sample["status"] == 200 and sample["error"] is None
        assert sample["assertion"] is (phase != "during" or verdict == "PASS")
        if path == "/product":
            step, = sample["steps"]
            assert step["status"] == 200 and step["assertion"] is True


with tempfile.TemporaryDirectory() as tmp:
    lab = Path(tmp)
    before = resources()
    config = (FIXTURE / "compose.yaml").read_text().replace("'off'", "'on'")
    (lab / "compose.yaml").write_text(config)
    shutil.copyfile(FIXTURE / "chaosys.yaml", lab / "chaosys.yaml")
    latest = lab / ".chaosys/runs/latest"
    latest.parent.mkdir(parents=True)
    previous = str(uuid.uuid4())
    latest.write_text(previous)

    preview = suite()
    assert len(preview["plans"]) == 1
    assert [edge["variable"] for edge in preview["uncovered"]] == ["STOCK_URL"]
    price, = verify_run("INCONCLUSIVE", 2)
    verify_edge(price, "/product", "http-503", "PASS")

    # The stock GET is now the primary workload. Remove its previous role as
    # the healthy precondition and retain the same synthetic product seed.
    original = (lab / "chaosys.yaml").read_text()
    plan = lab / "chaosys.d/stock.yaml"
    for fault, verdict, code in [("http-503", "FAIL", 1), ("delay", "PASS", 0)]:
        suite("add", "stock", "storefront", "STOCK_URL", "--path", "/stock",
              "--assert", "/units", "8", "--seed", "17", "--fault", fault)
        assert suite()["uncovered"] == []
        apps = verify_run(verdict, code)
        assert len(apps) == len({app["name"] for app in apps}) == 2
        by_path = {app["report"]["results"][0]["path"]: app for app in apps}
        verify_edge(by_path["/product"], "/product", "http-503", "PASS")
        verify_edge(by_path["/stock"], "/stock", fault, verdict)
        assert by_path["/stock"]["binding"]["variable"] == "STOCK_URL"
        plan.unlink()
    # Re-run the actual local recommendation without supplying a field, seed or fault.
    shutil.copyfile(FIXTURE / "openapi.yaml", lab / "openapi.yaml")
    proposal, = suite("advise")["suggestions"]
    assert proposal["variable"] == "STOCK_URL" and proposal["path"] == "/stock"
    subprocess.run([CLI, "suite", "advise", "--review"], cwd=lab, check=True,
                   text=True, input="stock\n", timeout=30)
    apps = verify_run("FAIL", 1)
    stock, = (a for a in apps if a["name"] == "chaosys.d/stock.yaml")
    rows = stock["report"]["results"]
    assert len(rows) == 12
    for row in rows:
        assert row["cleared"] and row["correlated"] and row["hits"] == 1
        assert row["baseline"][0]["assertion"] and row["recovery"][0]["assertion"]
        assert row["during"][0]["status"] == 200
        assert row["verdict"] == ("PASS" if row["fault"] == "delay" else "FAIL")
    assert (lab / "chaosys.yaml").read_text() == original
    print("Verified uncovered stock, a stock outage behind HTTP 200, and a tolerated delay.")

# Control fixtures are never evidence that the application uses a datastore.
with tempfile.TemporaryDirectory() as tmp:
    lab = Path(tmp)
    before = resources()
    (lab / "compose.yaml").write_text(
        "services:\n  db: {image: 'postgres:17-alpine'}\n  cache: {image: 'redis:7.4-alpine'}\n"
    )
    assert suite()["controls"] == ["postgres-transactions", "redis-outage"]
    controls = suite("controls")
    assert controls["verdict"] == "PASS" and controls["application_verdict"] is None
    assert controls["scope"] == "controls_only"
    assert not controls["applications"] and len(controls["controls"]) == 2
    for entry in controls["controls"]:
        assert entry["scope"] == "disposable" and entry["report"]["cleaned"]
    assert not (resources() - before)

    # Real Compose GET failure and a separate passing control must remain distinct.
    fixture = ROOT / "examples/compose"
    config = (fixture / "compose.yaml").read_text().replace("[pricing]", "[pricing, cache]")
    (lab / "compose.yaml").write_text(config + "\n  cache: {image: 'redis:7.4-alpine'}\n")
    shutil.copyfile(fixture / "openapi.yaml", lab / "openapi.yaml")
    suite("add", "price", "catalog", "PRICING_URL", "--path", "/catalog", "--fault", "http-503")
    mixed = suite("run", "--include-controls", code=1)
    assert mixed["scope"] == "combined"
    assert mixed["verdict"] == mixed["application_verdict"] == "FAIL"
    assert len(mixed["controls"]) == 1 and mixed["controls"][0]["report"]["verdict"] == "PASS"
    assert not (resources() - before)
    print("Verified independent controls cannot mask a failing application.")
