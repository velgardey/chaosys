#!/usr/bin/env bash
set -euo pipefail
[[ $(uname -s) == Linux ]] || { echo 'Linux is required' >&2; exit 1; }
[[ $# -ge 1 && $# -le 2 ]] || { echo "Usage: $0 ARCHIVE [INSTALL_DIR]" >&2; exit 2; }
archive=$(realpath "$1")
dir=${2:-"$HOME/.local/bin"}
name=$(basename "$archive")
[[ $name == "chaosys-linux-$(uname -m).tar.gz" ]] || { echo 'Archive does not match this architecture' >&2; exit 1; }
[[ -f $archive.sha256 ]] || { echo 'Missing checksum manifest' >&2; exit 1; }
# Check the expected file only, without trusting paths supplied by the manifest.
expected=$(awk -v name="$name" '$2 == name {print $1}' "$archive.sha256")
[[ $expected =~ ^[0-9a-f]{64}$ ]] || { echo 'Invalid checksum manifest' >&2; exit 1; }
actual=$(sha256sum "$archive"); actual=${actual%% *}
[[ $actual == "$expected" ]] || { echo 'Checksum mismatch' >&2; exit 1; }
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
[[ $(tar -tzf "$archive") == chaosys ]] || { echo 'Unexpected archive contents' >&2; exit 1; }
tar -xzf "$archive" -C "$stage" --no-same-owner
[[ -f $stage/chaosys && ! -L $stage/chaosys ]] || { echo 'Invalid executable' >&2; exit 1; }
case $(uname -m) in
    x86_64) machine='Advanced Micro Devices X86-64' ;;
    aarch64) machine='AArch64' ;;
    *) echo 'Unsupported architecture' >&2; exit 1 ;;
esac
header=$(LC_ALL=C readelf -h "$stage/chaosys") || { echo 'Invalid ELF executable' >&2; exit 1; }
grep -Eq 'Class:[[:space:]]+ELF64' <<< "$header" &&
    grep -Eq "Machine:[[:space:]]+$machine$" <<< "$header" &&
    grep -Eq 'Type:[[:space:]]+(EXEC|DYN)' <<< "$header" || { echo 'Binary does not match this Linux architecture' >&2; exit 1; }
mkdir -p "$dir"
install -m 755 "$stage/chaosys" "$dir/chaosys"
printf 'Installed %s/chaosys\n' "$dir"
