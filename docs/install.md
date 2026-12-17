# Local Linux release installation

The scripts require Bash, GNU tar, coreutils and `readelf` from binutils. They recognize x86_64 and aarch64 Linux. Build on the architecture where the CLI will run using Rust 1.91.1.

```sh
cargo build --release --locked -p chaosys
./scripts/package-linux.sh
./scripts/install-linux.sh dist/chaosys-linux-$(uname -m).tar.gz
```

The package script accepts an optional executable path and output directory. It produces a tarball containing the CLI and an adjacent `.sha256` manifest. The install script verifies that checksum and the architecture before installing to `~/.local/bin`. Pass a second argument to choose another directory. Ensure that directory is on `PATH`. The checksum detects corruption. Obtain the archive and manifest from a trusted source. The binary may require compatible Linux system libraries on the destination host.
