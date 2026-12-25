#!/usr/bin/env bash
set -euo pipefail

# The web pack as a product's machine gets it: the pair installed from its
# archive, the web pack fetched from a release mirror by the first
# `rusty build --web`, and the Gameplay Time fixture's browser page built
# with them from a copy that has no Engine checkout, then opened in headless
# Chromium (web/fixture/run.mjs).
# Needs the .NET SDK with the wasm-tools workload, jq, git, Node, and the
# render/ workspace's Playwright with its Chromium headless shell.
#
# usage: scripts/test-web-pack.sh <pair.tar.gz> <web-pack.tar.xz>
script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$script_dir/.." && pwd)
[[ $# -eq 2 ]] || { echo "usage: scripts/test-web-pack.sh <pair.tar.gz> <web-pack.tar.xz>" >&2; exit 2; }
pair=$(realpath "$1")
web=$(realpath "$2")
version=$(basename "$pair" | sed -E 's/^rusty-engine-csharp-pair-(.*)-linux-x64\.tar\.gz$/\1/')
if [[ "$(basename "$web")" != "rusty-engine-web-pack-$version.tar.xz" ]]; then
    echo "RUSTY_ENGINE_WEB_PACK_TEST: $(basename "$web") is not pair $version's web pack" >&2
    exit 1
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/rusty-engine-web-pack.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
release="$work/releases/download/csharp-sdk-v$version"
mkdir -p "$release" "$work/cache/rusty-engine" "$work/dotnet-home"
cp "$web" "$web.sha256" "$release/"
# Playwright's browsers stay where they were installed.
export PLAYWRIGHT_BROWSERS_PATH="${PLAYWRIGHT_BROWSERS_PATH:-${XDG_CACHE_HOME:-$HOME/.cache}/ms-playwright}"
export XDG_CACHE_HOME="$work/cache" DOTNET_CLI_HOME="$work/dotnet-home" NUGET_PACKAGES="$work/nuget"
printf '{"releases": "file://%s/releases"}\n' "$work" > "$XDG_CACHE_HOME/rusty-engine/config.json"
tar -xzf "$pair" -C "$work" --strip-components=3 "rusty-engine-csharp-pair-$version-linux-x64/runtime-pack/bin/rusty"
"$work/rusty" install --archive "$pair"
rusty="$XDG_CACHE_HOME/rusty-engine/pairs/$version/runtime-pack/bin/rusty"

consumer="$work/consumer"
cp -r "$repo_root/fixtures/csharp-gameplay-time" "$consumer"
cat > "$consumer/Directory.Build.props" <<EOF
<Project>
  <PropertyGroup>
    <RustyEnginePackageVersion>$version</RustyEnginePackageVersion>
    <RustyEngineFixtureSdkVersion>$version</RustyEngineFixtureSdkVersion>
    <RustyEngineProject>CsharpGameplayTime.csproj</RustyEngineProject>
    <RestoreAdditionalProjectSources>$XDG_CACHE_HOME/rusty-engine/pairs/$version/sdk-feed</RestoreAdditionalProjectSources>
  </PropertyGroup>
  <!-- A content subtree opened to the UI, which the page serves where a desktop host does. -->
  <ItemGroup>
    <RustyEngineProductUiContent Include="icons" />
  </ItemGroup>
</Project>
EOF
mkdir -p "$consumer/content/icons"
printf '<svg xmlns="http://www.w3.org/2000/svg"/>\n' > "$consumer/content/icons/lamp.svg"
printf 'bin/\nobj/\n' > "$consumer/.gitignore"
# A file of the product's own in the folder its page is built into.
mkdir -p "$consumer/page"
printf 'kept\n' > "$consumer/page/robots.txt"
git -C "$consumer" init -q
git -C "$consumer" add -A
git -C "$consumer" -c user.name=consumer -c user.email=consumer@localhost commit -qm consumer
commit=$(git -C "$consumer" rev-parse HEAD)

page="$work/page"
mkdir -p "$page"
printf 'kept\n' > "$page/robots.txt"
(cd "$consumer" && "$rusty" build --web "$page" --live-debug)
fail() {
    echo "RUSTY_ENGINE_WEB_PACK_TEST: $*" >&2
    exit 1
}
# Files the opened page does not ask for.
for file in engine/live-debug-panel/index.js engine/video-options/index.js engine/options-menu/index.js engine/screen-navigation/index.js product-content/icons/lamp.svg robots.txt; do
    [[ -f "$page/$file" ]] || fail "the page has no $file"
done
[[ ! -e "$page/product-content/runner.glb" ]] || fail "the page serves content not opened to the UI"
jq -e --arg version "$version" --arg commit "$commit" \
    '.engine.pair == $version and .product.commit == $commit and .product.id == "csharp-gameplay-time"
        and .ui.entry == "product-ui/main.js" and .liveDebug == true' \
    "$page/product-bootstrap.json" > /dev/null || fail "unexpected bootstrap $(cat "$page/product-bootstrap.json")"
node "$repo_root/web/fixture/run.mjs" --page "$page" || fail "the page did not run"
# A page rebuilt without --live-debug is no playtest page.
(cd "$consumer" && "$rusty" build --web "$page")
jq -e 'has("liveDebug") | not' "$page/product-bootstrap.json" > /dev/null || fail "a rebuilt page kept liveDebug"
[[ -f "$page/robots.txt" ]] || fail "rebuilding removed a file the command does not write"
# What the command writes into a page inside the product's checkout, not
# ignored there, is what it made: built and rebuilt there, the page names
# the clean commit. The product's own file in that folder still counts.
for build in first rebuild edited; do
    [[ $build == edited ]] && printf 'edited\n' >> "$consumer/page/robots.txt"
    (cd "$consumer" && "$rusty" build --web page)
    expected=$commit
    [[ $build == edited ]] && expected=$commit-dirty
    jq -e --arg commit "$expected" '.product.commit == $commit' "$consumer/page/product-bootstrap.json" > /dev/null \
        || fail "the $build page inside the checkout names $(jq -r .product.commit "$consumer/page/product-bootstrap.json")"
done
echo "web pack checks passed: pair $version, $(du -sh "$page" | cut -f1) page"
