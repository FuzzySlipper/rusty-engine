#!/usr/bin/env bash
# Install or refresh the `rusty` command, the Rusty Engine product workflow.
#
#   curl -fsSL https://raw.githubusercontent.com/FuzzySlipper/rusty-engine/main/scripts/install-rusty.sh | bash
#   curl -fsSL .../install-rusty.sh | bash -s -- --version 0.1.0-dev.abc123def456
#
# Downloads the newest published SDK/runtime pair (or --version), checks its
# SHA-256, puts that pair's `rusty` in ~/.local/bin (or --bin-dir), and hands
# the same archive to `rusty install --archive`, so the pair also lands in the
# shared cache. It never changes a product's pin. `--releases <url>` installs
# from a release mirror and records it in the cache's config.json, where
# `rusty` reads it. Everything after this is `rusty --help`.
set -euo pipefail

releases=https://github.com/FuzzySlipper/rusty-engine/releases
mirror=""
bin_dir=$HOME/.local/bin
version=""

usage() {
    echo "usage: install-rusty.sh [--version <pair-version>] [--releases <url>] [--bin-dir <directory>]" >&2
}

while (($#)); do
    case "$1" in
        --version)
            (($# >= 2)) || { usage; exit 2; }
            version=$2
            shift 2
            ;;
        --releases)
            (($# >= 2)) || { usage; exit 2; }
            mirror=${2%/}
            releases=$mirror
            shift 2
            ;;
        --bin-dir)
            (($# >= 2)) || { usage; exit 2; }
            bin_dir=$2
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            usage
            exit 2
            ;;
    esac
done

# macOS runs this with its own bash 3.2 and BSD tools.
case "$(uname -sm)" in
    "Linux x86_64") target=linux-x64 ;;
    "Darwin arm64") target=osx-arm64 ;;
    *)
        echo "install-rusty: published pairs target Linux x86_64 and macOS arm64 (Windows: install-rusty.ps1); this machine is $(uname -sm)." >&2
        exit 1
        ;;
esac
if command -v sha256sum >/dev/null; then
    sha256() { sha256sum "$1"; }
else
    sha256() { shasum -a 256 "$1"; }
fi
for tool in curl tar; do
    command -v "$tool" >/dev/null || {
        echo "install-rusty: $tool is required." >&2
        exit 1
    }
done

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

if [[ -z "$version" ]]; then
    curl -fsSL --retry 3 -o "$work/pair-release.json" "$releases/latest/download/pair-release.json"
    version=$(grep -o '"version": *"[^"]*"' "$work/pair-release.json" | head -n 1 | sed 's/.*"\([^"]*\)"$/\1/')
    [[ -n "$version" ]] || {
        echo "install-rusty: the latest pair-release.json names no version." >&2
        exit 1
    }
fi

name="rusty-engine-csharp-pair-$version-$target"
archive="$name.tar.gz"
url="$releases/download/csharp-sdk-v$version/$archive"
echo "install-rusty: downloading Engine pair $version"
curl -fsSL --retry 3 -o "$work/$archive.sha256" "$url.sha256" || {
    # A pair's macOS archive is built after it publishes.
    echo "install-rusty: pair $version has no $target archive at $url. A macOS archive is built after its pair publishes: try again later, or name a pair that has one with --version." >&2
    exit 1
}
curl -fsSL --retry 3 -o "$work/$archive" "$url"
# The archive's one hash: its rusty runs next, and `rusty install --archive`
# takes this digest instead of hashing the archive again.
digest=$(sha256 "$work/$archive" | awk '{print $1}')
published=$(awk 'NF { print tolower($1); exit }' "$work/$archive.sha256")
[[ "$digest" == "$published" ]] || {
    echo "install-rusty: $archive does not match its published SHA-256." >&2
    exit 1
}

tar -xzf "$work/$archive" -C "$work" "$name/runtime-pack/bin/rusty"
candidate="$work/$name/runtime-pack/bin/rusty"
# Pairs published before the install workflow ship a dev-only rusty. Check the
# candidate before it replaces the command on PATH.
install_help=$("$candidate" install --help 2>&1) || {
    echo "install-rusty: pair $version predates \`rusty install\`; bootstrap the newest pair (omit --version). A newer rusty still installs and runs products pinned to $version." >&2
    exit 1
}
install=(install --archive "$work/$archive")
# An older pair's rusty hashes the archive itself.
[[ "$install_help" != *--verified-sha256* ]] || install+=(--verified-sha256 "$digest")
if [[ -n "$mirror" ]]; then
    cache=${XDG_CACHE_HOME:-$HOME/.cache}/rusty-engine
    mkdir -p "$cache"
    printf '{"releases": "%s"}\n' "$mirror" > "$cache/config.json"
fi
"$candidate" "${install[@]}"
mkdir -p "$bin_dir"
install -m 755 "$candidate" "$bin_dir/.rusty.incoming.$$"
mv -f "$bin_dir/.rusty.incoming.$$" "$bin_dir/rusty"

echo "install-rusty: installed $bin_dir/rusty from pair $version."
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) echo "install-rusty: add $bin_dir to PATH to run \`rusty\` by name." ;;
esac
echo "Next, in a product repository: rusty status"
