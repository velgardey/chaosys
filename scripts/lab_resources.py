"""Resource snapshots for sequential Linux integration checks."""
import subprocess


def resources() -> set[tuple[str, str]]:
    """Keep kinds distinct because Docker lets a volume and network share a name."""
    found = set()
    for kind, args, template in [
        ("container", ["ps", "-a"], "{{.Names}}"),
        ("network", ["network", "ls"], "{{.Name}}"),
        ("volume", ["volume", "ls"], "{{.Name}}"),
    ]:
        output = subprocess.check_output(
            ["docker", *args, "--format", template], text=True, timeout=15,
        )
        found.update((kind, name) for name in output.splitlines()
                     if name.startswith("chaosys-test-"))
    return found
