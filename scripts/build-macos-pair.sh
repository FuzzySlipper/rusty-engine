#!/usr/bin/env bash
set -euo pipefail

# Build this checkout's osx-arm64 C# pair and desktop runtime pack on a
# GitHub macOS runner, reusing the SDK package the Linux pair built for the
# same revision: the package is the same on every target. The pair-macos
# workflow runs it after the pair is published and attaches the result to
# that release. The macOS desktop pack has Chromium as its only UI engine.
#
# usage: scripts/build-macos-pair.sh --sdk-feed <dir> --output <new-dir>
#
# Writes <output>/pair/rusty-engine-csharp-pair-<version>-osx-arm64.tar.gz,
# <output>/desktop/rusty-engine-desktop-pack-<version>-osx-arm64.tar.xz,
# <output>/desktop/rusty-engine-chromium-<version>-osx-arm64.tar.xz and
# <output>/symbols/rusty-engine-symbols-<version>-osx-arm64.tar.xz, each with
# its .sha256. The pair scripts expect GNU coreutils, tar, findutils and sed
# first on PATH, as Git Bash gives them on Windows.

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$script_dir/.." && pwd)
usage() { echo "usage: scripts/build-macos-pair.sh --sdk-feed <dir> --output <new-dir>" >&2; }
sdk_feed=""
output=""
while (($#)); do
    case "$1" in
        --sdk-feed) sdk_feed=$(cd "${2:?}" && pwd); shift 2 ;;
        --output) output=${2:?}; shift 2 ;;
        *) usage; exit 2 ;;
    esac
done
[[ -n "$sdk_feed" && -n "$output" ]] || { usage; exit 2; }
[[ "$output" == /* ]] || output="$PWD/$output"

cd "$repo_root"
version=$(scripts/build-csharp-release-pair.sh --print-version)
pair="rusty-engine-csharp-pair-$version-osx-arm64"
pnpm install --frozen-lockfile --reporter=silent
scripts/build-csharp-release-pair.sh --sdk-feed "$sdk_feed" --symbols "$output/debug" --output "$output/pair"
# The pair's bundled verifier, as a macOS consumer runs it, is this job's
# payload verification.
verify=$(mktemp -d "$output/.verify.XXXXXX")
tar -xzf "$output/pair/$pair.tar.gz" -C "$verify"
"$verify/$pair/verify-pair.sh" --directory "$verify/$pair"
rm -rf -- "$verify"
scripts/build-desktop-runtime-pack-archive.sh --pair "$output/pair/$pair.tar.gz" --symbols "$output/debug" --output "$output/desktop"
scripts/build-symbols-archive.sh --symbols "$output/debug" --output "$output/symbols"
