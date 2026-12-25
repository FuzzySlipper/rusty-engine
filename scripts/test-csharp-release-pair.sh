#!/usr/bin/env bash
set -euo pipefail

# Focused external-consumer proof for a published C# SDK/runtime pair.  The
# fixture lives entirely outside the checkout and restores Rusty.Engine only
# from the pair's embedded feed, so Cargo, generator inputs, and Engine browser
# files cannot be accidental product dependencies. Standard .NET platform
# reference packs may still resolve from NuGet on machines that do not bundle
# them with the installed SDK.

if [[ $# -lt 1 || $# -gt 2 || (${2:-} != "" && ${2:-} != --aot) ]]; then
    echo "usage: scripts/test-csharp-release-pair.sh <pair.tar.gz> [--aot]" >&2
    exit 2
fi

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$script_dir/.." && pwd)
archive=$1
run_aot=${2:-}

work=$(mktemp -d "${TMPDIR:-/tmp}/rusty-engine-pair-consumer.XXXXXX")
host_pid=""
control_open=0
cleanup() {
    if [[ "$control_open" == 1 ]]; then exec 9>&-; control_open=0; fi
    if [[ -n "$host_pid" ]] && kill -0 "$host_pid" 2>/dev/null; then
        kill "$host_pid" 2>/dev/null || true
        wait "$host_pid" 2>/dev/null || true
    fi
    if [[ "${RUSTY_ENGINE_PAIR_TEST_KEEP_WORK:-}" == "1" ]]; then
        echo "test-csharp-release-pair: retained disposable consumer at $work" >&2
    else
        rm -rf -- "$work"
    fi
}
trap cleanup EXIT

tar -xzf "$archive" -C "$work"
pair_root=$(find "$work" -mindepth 1 -maxdepth 1 -type d -print -quit)
[[ -n "$pair_root" ]] || { echo "RUSTY_ENGINE_PAIR_TEST_LAYOUT: pair archive was empty" >&2; exit 1; }
# The pair's own verifier, as a consumer runs it, is this job's one payload
# verification; publication relies on it for the same bytes.
"$pair_root/verify-pair.sh" --directory "$pair_root" >/dev/null
version=$(jq -r '.package.version' "$pair_root/pair-manifest.json")
runtime="$pair_root/runtime-pack"
"$repo_root/scripts/test-csharp-consumer.sh" "$work" "$pair_root" "$version" ${run_aot:+"$run_aot"}
consumer="$work/consumer"
consumer_home="$work/dotnet-home"
consumer_packages="$work/nuget-packages"

# A relative OpenContainer path names a container installed beside the
# product: under `rusty dev` staging (with the source manifest it stages) in
# the project's RustyEngineProductInstalledContent, and in a `--pack` release
# beside product.rpak. Each host starts from an unrelated directory.
installed="$work/installed-consumer"
mkdir -p "$installed/local" "$installed/product-ui" "$installed/content" "$work/elsewhere"
printf 'export function mountProductUi() { return { dispose() {} }; }\n' > "$installed/product-ui/main.js"
cp "$consumer/NuGet.Config" "$installed/NuGet.Config"
cat > "$installed/InstalledConsumer.csproj" <<EOF
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <OutputType>Library</OutputType>
    <RustyEngineProductEntryType>InstalledConsumer.Product</RustyEngineProductEntryType>
    <RustyEngineProductId>fixture.installed-container</RustyEngineProductId>
    <RustyEngineProductTitle>Installed container fixture</RustyEngineProductTitle>
    <RustyEngineProductInstalledContent>local</RustyEngineProductInstalledContent>
  </PropertyGroup>
  <ItemGroup><PackageReference Include="Rusty.Engine" Version="$version" /></ItemGroup>
</Project>
EOF
cat > "$installed/Product.cs" <<'EOF'
using Rusty.Engine;

namespace InstalledConsumer;

public sealed class Product : IEngineProduct
{
    public Product(ProductCreateContext context)
    {
        using (ProductContentBundle srd = context.Content.OpenContainer("srd.rpak"))
            System.Console.WriteLine($"installed-container: opened {srd.ReadText("module.json")}");
        try
        {
            context.Content.OpenContainer("missing.rpak").Dispose();
            System.Console.WriteLine("installed-container: missing opened");
        }
        catch (EngineCallException refusal)
        {
            var diagnostic = refusal.Diagnostics.Span[0];
            System.Console.WriteLine($"installed-container: refused {diagnostic.Code} {diagnostic.Message}");
        }
    }
    public void Start() { }
    public void Attach() { }
    public ProductUpdateResult Update(ProductUpdate update) => ProductUpdateResult.None;
    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }
    public void Dispose() { }
}
EOF
# The release first: packing stages the product again without the source
# manifest, in the same staged directory.
DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
    "$runtime/bin/rusty" build --project "$installed/InstalledConsumer.csproj" --pack "$work/installed-release"
# What ships is the optimized build, precompiled; `rusty dev` and staging
# alone use Debug, plain.
optimized=$("$repo_root/scripts/managed-image.py" "$installed/bin/Release/net10.0/InstalledConsumer.dll")
shipped=$("$repo_root/scripts/managed-image.py" "$work/installed-release/coreclr/InstalledConsumer.dll")
[[ "$shipped" == "${optimized% plain} precompiled" ]]
cp "$work/module-library/srd.rpak" "$work/installed-release/srd.rpak"
cp "$work/module-library/srd.rpak" "$installed/local/srd.rpak"
(cd "$installed" && DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
    dotnet msbuild InstalledConsumer.csproj -restore -t:StageRustyEngineCoreClrProduct \
    -p:RustyEngineProductPort=0 -p:RustyEngineProductContentSource=true)
installed_staged=$(cd "$installed" && DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
    dotnet msbuild InstalledConsumer.csproj -getProperty:RustyEngineStagedProductDirectory \
    -p:RustyEngineProductContentSource=true | tail -n 1)
for run in "dev:$installed_staged:$installed/local" \
    "release:$work/installed-release/product.rpak:$work/installed-release"; do
    IFS=: read -r label product expected <<< "$run"
    log="$work/installed-$label.log"
    control_fifo="$work/installed-control-$label"
    mkfifo "$control_fifo"
    exec 9<>"$control_fifo"
    control_open=1
    (cd "$work/elsewhere" && exec env -u CARGO -u CARGO_HOME -u RUSTUP_HOME \
        "$runtime/bin/rusty-product-host" --supervised --runtime-instance-id "$$" --product "$product" \
        --loader coreclr --persistence-root "$work/installed-persistence-$label") < "$control_fifo" 9>&- > "$log" 2>&1 &
    host_pid=$!
    for _ in $(seq 1 240); do
        grep -q 'installed-container: refused' "$log" && break
        kill -0 "$host_pid" 2>/dev/null || break
        sleep 0.25
    done
    exec 9>&-
    control_open=0
    wait "$host_pid" || true
    host_pid=""
    grep -Fx 'installed-container: opened {"id":"srd","requires":["walls"]}' "$log" >/dev/null \
        && grep -F "installed-container: refused PRODUCT_SOURCE_IO PRODUCT_SOURCE_IO: \`$expected/missing.rpak\`" "$log" >/dev/null || {
        cat "$log" >&2
        echo "RUSTY_ENGINE_PAIR_TEST_INSTALLED_CONTENT: $label did not resolve relative containers in $expected" >&2
        exit 1
    }
done
echo "Installed containers resolve beside the product under rusty dev staging and in a release"

"$runtime/bin/rusty" dev --help > "$work/rusty-dev-help.log" 2>&1 || {
    echo "RUSTY_ENGINE_PAIR_TEST_RUNTIME: extracted rusty dev --help failed" >&2
    exit 1
}
grep -F 'usage: rusty dev [--project' "$work/rusty-dev-help.log" >/dev/null || {
    echo "RUSTY_ENGINE_PAIR_TEST_RUNTIME: extracted runtime pack did not expose rusty dev" >&2
    exit 1
}
# The pack's `rusty asset check` runs the runtime's GLB admission on its own.
"$runtime/bin/rusty" asset check "$repo_root/fixtures/render/assets/kenney-retro-character/character-medium.glb" \
    | jq -e '.admitted == true and .diagnostics == []' >/dev/null || {
    echo "RUSTY_ENGINE_PAIR_TEST_ASSET_CHECK: the pack's rusty did not admit the fixture GLB" >&2
    exit 1
}
head -c 64 "$repo_root/fixtures/render/assets/kenney-retro-character/character-medium.glb" > "$work/truncated.glb"
if "$runtime/bin/rusty" asset check "$work/truncated.glb" > "$work/asset-check.json"; then
    echo "RUSTY_ENGINE_PAIR_TEST_ASSET_CHECK: the pack's rusty admitted a truncated GLB" >&2
    exit 1
fi
jq -e '.admitted == false and .diagnostics[0].code == "invalidContainer"' "$work/asset-check.json" >/dev/null || {
    echo "RUSTY_ENGINE_PAIR_TEST_ASSET_CHECK: a truncated GLB did not report invalidContainer" >&2
    exit 1
}
# The product always publishes NativeAOT, warnings as errors, so a trim or AOT
# warning from Rusty.Engine fails the pair. Its release, built over an earlier
# CoreCLR staging, ships only the NativeAOT loader.
(cd "$consumer" && DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
    dotnet msbuild PairConsumer.csproj -t:StageRustyEngineCoreClrProduct -p:RustyEngineProductPort=0)
DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
    "$runtime/bin/rusty" build --project "$consumer/PairConsumer.csproj" --aot --release "$work/aot-release"
[[ -d "$work/aot-release/native" && ! -e "$work/aot-release/coreclr" ]] \
    && grep -aqF '"nativeAot":{"module"' "$work/aot-release/product.rpak" \
    && ! grep -aqF '"coreclr":{' "$work/aot-release/product.rpak" || {
    ls "$work/aot-release" >&2
    echo "RUSTY_ENGINE_PAIR_TEST_RELEASE: a NativeAOT release over a CoreCLR staging shipped the CoreCLR loader" >&2
    exit 1
}
echo "Packaged consumer NativeAOT publish and release passed"

# The extracted pair is disposable now: change its first payload file in place.
tampered=$(jq -r '.payload[0].path' "$pair_root/pair-manifest.json")
printf '\n' >> "$pair_root/$tampered"
if "$pair_root/verify-pair.sh" --directory "$pair_root" > "$work/tamper.log" 2>&1; then
    echo "RUSTY_ENGINE_PAIR_TEST_TAMPER: verifier accepted a modified $tampered" >&2
    exit 1
fi
grep -F 'RUSTY_ENGINE_PAIR_PAYLOAD' "$work/tamper.log" >/dev/null || {
    cat "$work/tamper.log" >&2
    echo "RUSTY_ENGINE_PAIR_TEST_TAMPER: verifier did not report a pair payload failure" >&2
    exit 1
}

echo 'csharp release pair clean-consumer proof passed'
