#!/usr/bin/env bash
set -euo pipefail

# Build the desktop runtime pack for this exact revision and archive it beside
# the C# release pair: rusty-engine-desktop-pack-<version>-<target>.tar.xz and
# its .sha256. It is the runtime pack of --pair, this revision's own, with its
# host built with the desktop shell and both UI engines (Chromium and Servo;
# Chromium alone on macOS), so its ABI fingerprint equals the pair's; the
# default pack stays free of either. Servo's build needs Python 3.
# `rusty dev` fetches it on the first window-output run of a pinned product
# (#8860).
#
# Chromium's runtime goes to an archive of its own in the same directory,
# rusty-engine-chromium-<version>-<target>.tar.xz, whose desktop-pack/lib/cef
# is where an installed pair has it. `rusty` fetches it for a product whose
# window UI is chromium.
#
# usage: scripts/build-desktop-runtime-pack-archive.sh --pair <pair.tar.gz> --output <new-directory> [--symbols <directory>] [--dlss <dlss-sdk>]
#
# --symbols writes the host's debug information to <directory>/desktop-pack
# instead of into the pack, for scripts/build-symbols-archive.sh.
# --dlss builds it with NVIDIA DLSS from that SDK checkout
# (scripts/build-runtime-pack.sh --dlss).
script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$script_dir/.." && pwd)
source "$script_dir/pair-platform.sh"

pair=""
output=""
symbols=""
dlss=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --pair)
            [[ $# -ge 2 ]] || { echo "--pair needs the pair's archive" >&2; exit 2; }
            pair=$(realpath "$2")
            shift 2
            ;;
        --output)
            [[ $# -ge 2 ]] || { echo "--output needs a directory" >&2; exit 2; }
            output=$2
            shift 2
            ;;
        --symbols)
            [[ $# -ge 2 ]] || { echo "--symbols needs a directory" >&2; exit 2; }
            symbols=$2
            shift 2
            ;;
        --dlss)
            [[ $# -ge 2 ]] || { echo "--dlss needs the DLSS SDK directory" >&2; exit 2; }
            dlss=(--dlss "$2")
            shift 2
            ;;
        *)
            echo "usage: scripts/build-desktop-runtime-pack-archive.sh --pair <pair.tar.gz> --output <new-directory> [--symbols <directory>] [--dlss <dlss-sdk>]" >&2
            exit 2
            ;;
    esac
done
[[ -n "$pair" && -n "$output" ]] || { echo "usage: scripts/build-desktop-runtime-pack-archive.sh --pair <pair.tar.gz> --output <new-directory> [--symbols <directory>] [--dlss <dlss-sdk>]" >&2; exit 2; }
[[ "$output" == /* ]] || output="$repo_root/$output"
[[ -z "$symbols" || "$symbols" == /* ]] || symbols="$repo_root/$symbols"

cd "$repo_root"
dirty=$(git status --porcelain --untracked-files=all)
if [[ -n "$dirty" ]]; then
    echo "RUSTY_ENGINE_DESKTOP_PACK_DIRTY_CHECKOUT: the desktop pack is published beside a pair and needs a clean checkout" >&2
    printf '%s\n' "$dirty" >&2
    exit 1
fi
if [[ -e "$output" ]]; then
    echo "RUSTY_ENGINE_DESKTOP_PACK_OUTPUT_EXISTS: refusing to overwrite $output" >&2
    exit 1
fi

revision=$(git rev-parse HEAD)
version="0.1.0-dev.$(git rev-parse --short=12 HEAD)"
name="rusty-engine-desktop-pack-$version-$pair_target"
case $pair_target in
    win-x64) libcef=libcef.dll ;;
    osx-*) libcef="Chromium Embedded Framework.framework/Chromium Embedded Framework" ;;
    *) libcef=libcef.so ;;
esac
mkdir -p "$(dirname "$output")"
stage=$(mktemp -d "$(dirname "$output")/.desktop-pack.XXXXXX")
trap 'rm -rf -- "$stage"' EXIT

# Another revision's pair has no such directory.
pair_name="rusty-engine-csharp-pair-$version-$pair_target"
tar -xzf "$pair" -C "$stage" "$pair_name/runtime-pack"
"$script_dir/build-runtime-pack.sh" --desktop --runtime-pack "$stage/$pair_name/runtime-pack" "${dlss[@]}" ${symbols:+--symbols "$symbols/desktop-pack"} \
    --chromium "$stage/chromium/desktop-pack" --output "$stage/$name" >/dev/null
manifest="$stage/$name/runtime-manifest.json"
if [[ "$(jq -r '.sourceRevision' "$manifest")" != "$revision" ]] || [[ ! -f "$stage/chromium/desktop-pack/lib/cef/$libcef" ]]; then
    echo "RUSTY_ENGINE_DESKTOP_PACK_BUILD: the desktop pack is not this revision's, or Chromium's runtime is missing" >&2
    exit 1
fi

mkdir "$output"
install -m 644 "$manifest" "$output/runtime-manifest.json"
timestamp=$(git show -s --format=%ct HEAD)
# archive <name.tar.xz> <directory> <entry>: the entry and its .sha256.
archive() {
    local started=$SECONDS
    tar --sort=name --mtime="@$timestamp" --owner=0 --group=0 --numeric-owner \
        -C "$2" -cf - "$3" | xz -T0 -1 > "$output/$1"
    (cd "$output" && sha256sum "$1" > "$1.sha256")
    printf '%s: %ss\n' "$1" "$((SECONDS - started))" >&2
}
archive "$name.tar.xz" "$stage" "$name"
archive "rusty-engine-chromium-$version-$pair_target.tar.xz" "$stage/chromium" desktop-pack
printf '%s\n' "$output/$name.tar.xz"
