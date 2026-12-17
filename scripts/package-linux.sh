#!/usr/bin/env bash
set -euo pipefail
# Package an already-built native Linux release executable.
[[ $(uname -s) == Linux ]] || { echo 'Linux is required' >&2; exit 1; }
binary=${1:-target/release/chaosys}
out=${2:-dist}
[[ -f $binary && -x $binary ]] || { echo "Executable not found: $binary" >&2; exit 1; }
case $(uname -m) in
    x86_64) machine='Advanced Micro Devices X86-64' ;;
    aarch64) machine='AArch64' ;;
    *) echo 'Unsupported architecture' >&2; exit 1 ;;
esac
header=$(LC_ALL=C readelf -h "$binary") || { echo 'Invalid ELF executable' >&2; exit 1; }
grep -Eq 'Class:[[:space:]]+ELF64' <<< "$header" &&
    grep -Eq "Machine:[[:space:]]+$machine$" <<< "$header" &&
    grep -Eq 'Type:[[:space:]]+(EXEC|DYN)' <<< "$header" || { echo 'Binary does not match this Linux architecture' >&2; exit 1; }
mkdir -p "$out"
out=$(cd "$out" && pwd)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
install -m 755 "$binary" "$stage/chaosys"
archive="chaosys-linux-$(uname -m).tar.gz"
tar -C "$stage" -czf "$out/$archive" chaosys
(cd "$out" && sha256sum "$archive" > "$archive.sha256")
printf '%s\n' "$out/$archive" "$out/$archive.sha256"
