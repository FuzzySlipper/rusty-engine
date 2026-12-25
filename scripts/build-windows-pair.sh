#!/usr/bin/env bash
set -euo pipefail

# Build this checkout's win-x64 C# pair and desktop runtime pack on the
# Windows pair runner (den-oldxps or den-win11), reusing the SDK package the Linux pair
# built for the same revision: the package is the same on every target. The
# pair workflow's `pair-windows` job runs it in Git Bash inside vcvars64's
# environment; the `pair` job publishes the result beside the Linux pair.
#
# usage: scripts/build-windows-pair.sh --sdk-feed <dir> --output <new-dir> [--dlss <dlss-sdk>]
#
# Writes <output>/pair/rusty-engine-csharp-pair-<version>-win-x64.tar.gz and
# <output>/desktop/rusty-engine-desktop-pack-<version>-win-x64.tar.xz,
# <output>/desktop/rusty-engine-chromium-<version>-win-x64.tar.xz and
# <output>/symbols/rusty-engine-symbols-<version>-win-x64.tar.xz, each with its
# .sha256. Windows paths are accepted (C:\... or C:/...).

# The job keeps stderr out of its public log: den-tool, which runs this script,
# writes there.
exec 2>&1

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$script_dir/.." && pwd)
usage() { echo "usage: scripts/build-windows-pair.sh --sdk-feed <dir> --output <new-dir> [--dlss <dlss-sdk>]" >&2; }
sdk_feed=""
output=""
dlss=()
while (($#)); do
    case "$1" in
        --sdk-feed) sdk_feed=$(cygpath -u "${2:?}"); shift 2 ;;
        --output) output=$(cygpath -u "${2:?}"); shift 2 ;;
        --dlss) dlss=(--dlss "$(cygpath -u "${2:?}")"); shift 2 ;;
        *) usage; exit 2 ;;
    esac
done
[[ -n "$sdk_feed" && -n "$output" ]] || { usage; exit 2; }

# MSVC's link.exe ahead of Git's own `link`; the tools winget, Node and pnpm
# install per user.
export PATH="$(dirname "$(command -v cl)"):$HOME/tools/python3:$HOME/AppData/Local/Microsoft/WinGet/Links:/c/Program Files/nodejs:$HOME/AppData/Local/pnpm:$PATH"
# Servo's Stylo build finds Python through PYTHON3.
PYTHON3="$(cygpath -w "$(command -v python3)")"
export PYTHON3

cd "$repo_root"
version=$(scripts/build-csharp-release-pair.sh --print-version)
pair="rusty-engine-csharp-pair-$version-win-x64"
pnpm install --frozen-lockfile --reporter=silent
scripts/build-csharp-release-pair.sh --sdk-feed "$sdk_feed" "${dlss[@]}" --symbols "$output/debug" --output "$output/pair"
# The pair's bundled verifier, as a Windows consumer runs it, is this job's
# payload verification.
verify=$(mktemp -d "$output/.verify.XXXXXX")
tar -xzf "$output/pair/$pair.tar.gz" -C "$verify"
"$verify/$pair/verify-pair.sh" --directory "$verify/$pair"
rm -rf -- "$verify"
scripts/build-desktop-runtime-pack-archive.sh --pair "$output/pair/$pair.tar.gz" "${dlss[@]}" --symbols "$output/debug" --output "$output/desktop"
scripts/build-symbols-archive.sh --symbols "$output/debug" --output "$output/symbols"
