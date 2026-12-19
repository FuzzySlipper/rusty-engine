#!/usr/bin/env bash
set -euo pipefail

# Build the web pack for this exact revision and archive it beside the C#
# release pair: rusty-engine-web-pack-<version>.tar.xz and its .sha256. One
# pack serves every platform. `rusty build --web` fetches it on a product's
# first browser page and builds the product's module with it (web/README.md,
# "A product's page").
#
# It holds what the Engine builds for a browser page:
#   lib/librusty_web_host.a   the browser driver, linked into the product's module
#   build/                    the browser project the product's sources compile in
#   page/                     the page, its game worker and the renderer and sound modules
#   web-pack.json             its version and source revision
#
# Needs Rust's wasm32-unknown-emscripten and wasm32-unknown-unknown targets,
# the wasm-bindgen CLI at the version web/Cargo.lock names, and the .NET SDK
# with the wasm-tools workload: the driver's C dependencies are compiled with
# the workload's own Emscripten, the one that links a product's module.
#
# usage: scripts/build-web-pack-archive.sh --output <new-directory>
script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$script_dir/.." && pwd)

usage="usage: scripts/build-web-pack-archive.sh --output <new-directory>"
output=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --output)
            [[ $# -ge 2 ]] || { echo "--output needs a directory" >&2; exit 2; }
            output=$2
            shift 2
            ;;
        *)
            echo "$usage" >&2
            exit 2
            ;;
    esac
done
[[ -n "$output" ]] || { echo "$usage" >&2; exit 2; }
[[ "$output" == /* ]] || output="$repo_root/$output"

cd "$repo_root"
dirty=$(git status --porcelain --untracked-files=all)
if [[ -n "$dirty" ]]; then
    echo "RUSTY_ENGINE_WEB_PACK_DIRTY_CHECKOUT: the web pack is published beside a pair and needs a clean checkout" >&2
    printf '%s\n' "$dirty" >&2
    exit 1
fi
if [[ -e "$output" ]]; then
    echo "RUSTY_ENGINE_WEB_PACK_OUTPUT_EXISTS: refusing to overwrite $output" >&2
    exit 1
fi
bindgen_version=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print; exit }' web/Cargo.lock)
if [[ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $bindgen_version" ]]; then
    echo "RUSTY_ENGINE_WEB_PACK_BINDGEN: the web pack needs the wasm-bindgen CLI $bindgen_version on PATH" >&2
    exit 1
fi

dotnet_root=$(dirname "$(readlink -f "$(command -v dotnet)")")
emscripten=$(compgen -G "$dotnet_root/packs/Microsoft.NET.Runtime.Emscripten.*.Sdk.linux-x64/*/tools" | sort -V | tail -n 1 || true)
emscripten_cache=$(compgen -G "$dotnet_root/packs/Microsoft.NET.Runtime.Emscripten.*.Cache.linux-x64/*/tools/emscripten/cache" | sort -V | tail -n 1 || true)
if [[ -z "$emscripten" || -z "$emscripten_cache" ]]; then
    echo "RUSTY_ENGINE_WEB_PACK_EMSCRIPTEN: no wasm-tools workload in $dotnet_root: dotnet workload install wasm-tools" >&2
    exit 1
fi
# What the workload's own targets set before they run emcc.
export PATH="$emscripten/emscripten:$emscripten/bin:$PATH" EM_CONFIG="$emscripten/emscripten/.emscripten" \
    EM_CACHE="$emscripten_cache" DOTNET_EMSCRIPTEN_LLVM_ROOT="$emscripten/bin" \
    DOTNET_EMSCRIPTEN_BINARYEN_ROOT="$emscripten" DOTNET_EMSCRIPTEN_NODE_JS="$(command -v node)"

revision=$(git rev-parse HEAD)
version="0.1.0-dev.$(git rev-parse --short=12 HEAD)"
name="rusty-engine-web-pack-$version"
mkdir -p "$(dirname "$output")"
stage=$(mktemp -d "$(dirname "$output")/.web-pack.XXXXXX")
trap 'rm -rf -- "$stage"' EXIT

(
    cd web
    cargo build --locked --release --target wasm32-unknown-emscripten -p rusty-web-host
    cargo build --locked --release --target wasm32-unknown-unknown -p rusty-web-renderer -p rusty-web-sound
) >&2
pack="$stage/$name"
install -d "$pack/lib" "$pack/build" "$pack/page/renderer" "$pack/page/sound"
install -m 644 web/target/wasm32-unknown-emscripten/release/librusty_web_host.a "$pack/lib/"
install -m 644 web/pack/RustyEngine.Web.csproj web/pack/RustyEngineWebEntry.cs "$pack/build/"
wasm-bindgen --target web --out-dir "$pack/page/renderer" web/target/wasm32-unknown-unknown/release/rusty_web_renderer.wasm
wasm-bindgen --target web --out-dir "$stage/sound" web/target/wasm32-unknown-unknown/release/rusty_web_sound.wasm
install -m 644 "$stage/sound/rusty_web_sound.js" "$stage/sound/rusty_web_sound_bg.wasm" "$pack/page/sound/"
rm -f "$pack/page/renderer/"*.d.ts
install -m 644 web/page/index.html web/page/main.mjs web/page/transport.mjs web/page/files.sw.js \
    web/page/speaker.mjs web/page/speaker.worklet.mjs \
    web/host/game.mjs web/host/driver.mjs web/host/saves.mjs web/sound/sound.mjs "$pack/page/"
jq -n --arg version "$version" --arg revision "$revision" \
    '{artifact: "rusty.engine.web-pack", schemaVersion: 1, version: $version, sourceRevision: $revision}' \
    > "$pack/web-pack.json"

mkdir "$output"
timestamp=$(git show -s --format=%ct HEAD)
started=$SECONDS
tar --sort=name --mtime="@$timestamp" --owner=0 --group=0 --numeric-owner \
    -C "$stage" -cf - "$name" | xz -T0 -6 > "$output/$name.tar.xz"
(cd "$output" && sha256sum "$name.tar.xz" > "$name.tar.xz.sha256")
printf '%s.tar.xz: %ss\n' "$name" "$((SECONDS - started))" >&2
printf '%s\n' "$output/$name.tar.xz"
