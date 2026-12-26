"""Package a native release and its Linux worker from the repository root."""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def checksum(archive):
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    Path(f"{archive}.sha256").write_text(f"{digest}  {archive.name}\n", encoding="ascii")


def package(name):
    windows = os.name == "nt"
    binary = "chaosys.exe" if windows else "chaosys"
    output = Path("dist")
    output.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp) / name
        stage.mkdir()
        for source in (Path("target/release") / binary, Path("worker.tar"),
                       Path("docs/install-desktop.md")):
            shutil.copy2(source, stage)
        example = stage / "example"
        example.mkdir()
        for filename in ("compose.yaml", "chaosys.yaml", "openapi.yaml"):
            shutil.copy2(Path("examples/storefront") / filename, example)
        checksum(stage / "worker.tar")
        archive = Path(shutil.make_archive(
            str(output / name), "zip" if windows else "gztar", temp, name
        ))
        check = Path(temp) / "check"
        shutil.unpack_archive(archive, check)
        for args in [("--version",), ("help",), ("plan",), ("suite", "advise")]:
            subprocess.run(
                [check / name / binary, *args],
                cwd=check / name / "example",
                check=True,
                timeout=30,
            )
    checksum(archive)


if __name__ == "__main__":
    package(sys.argv[1])
