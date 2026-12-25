#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo "usage: $(basename "$0") [--coreclr-smoke] [--aot]" >&2
}

# The default remains the broad package-consumer proof.  CI's ordinary C# path
# uses --coreclr-smoke, which keeps the package → product build → host
# lifecycle seam without also paying for source-override and NativeAOT fidelity
# coverage.  --aot adds the NativeAOT publish of the same product to that smoke.
coreclr_smoke=false
aot_requested=false
while (($#)); do
    case "$1" in
        --coreclr-smoke)
            coreclr_smoke=true
            shift
            ;;
        --aot)
            aot_requested=true
            shift
            ;;
        --help)
            usage
            exit 0
            ;;
        *)
            usage
            exit 2
            ;;
    esac
done

run_aot=true
if [[ "$coreclr_smoke" == true && "$aot_requested" != true ]]; then
    run_aot=false
fi

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$script_dir/.." && pwd)
work_dir=$(mktemp -d "${TMPDIR:-/tmp}/rusty-engine-sdk-consumer.XXXXXX")
cleanup() {
    if [[ "${RUSTY_ENGINE_SDK_TEST_KEEP_WORK:-}" == "1" ]]; then
        echo "test-csharp-sdk-package: retained disposable consumer at $work_dir" >&2
        return
    fi
    rm -rf -- "$work_dir"
}
trap cleanup EXIT
feed_dir="$work_dir/feed"
consumer_dir="$work_dir/consumer"
source_override_dir="$work_dir/source-override"
package_version=0.1.0-sdktest7698

# dotnet writes its errors to standard output.
"$repo_root/scripts/pack-csharp-sdk.sh" "$package_version" "$feed_dir" >"$work_dir/pack.log" || {
    cat "$work_dir/pack.log" >&2
    exit 1
}
if "$repo_root/scripts/pack-csharp-sdk.sh" "$package_version" "$feed_dir" >/dev/null 2>&1; then
    echo "test-csharp-sdk-package: pack script overwrote an existing package version." >&2
    exit 1
fi
mkdir -p "$consumer_dir"
package_path="$feed_dir/Rusty.Engine.$package_version.nupkg"

package_entries=$(unzip -Z1 "$package_path")
[[ $(grep -cx 'lib/net10.0/Rusty.Engine.dll' <<<"$package_entries") -eq 1 ]] || {
    echo "test-csharp-sdk-package: package does not contain exactly one Rusty.Engine runtime DLL." >&2
    exit 1
}
[[ $(grep -Ec '^lib/.+\.dll$' <<<"$package_entries") -eq 1 ]] || {
    echo "test-csharp-sdk-package: package split the runtime into additional public assemblies." >&2
    exit 1
}
# The XML docs ship, carrying the ABI's comments: a colour states its space.
grep -qx 'lib/net10.0/Rusty.Engine.xml' <<<"$package_entries" || {
    echo "test-csharp-sdk-package: package is missing the SDK's XML docs." >&2
    exit 1
}
package_docs=$(unzip -p "$package_path" lib/net10.0/Rusty.Engine.xml)
for colour_doc in \
    '<param name="Color">The base colour, linear RGBA' \
    '<param name="BaseColor">Linear RGBA, not negative; alpha 0 to 1.</param>' \
    '<param name="EmissiveFactor">Linear RGB, not negative.</param>'; do
    grep -qF "$colour_doc" <<<"$package_docs" || {
        echo "test-csharp-sdk-package: the XML docs do not carry the ABI's colour spaces ($colour_doc)." >&2
        exit 1
    }
done
grep -qx 'buildTransitive/analyzers/Rusty.Engine.ProductGenerator.dll' <<<"$package_entries" || {
    echo "test-csharp-sdk-package: package is missing the product generator analyzer." >&2
    exit 1
}
if grep -q '^analyzers/' <<<"$package_entries"; then
    echo "test-csharp-sdk-package: analyzer is also in NuGet's automatic analyzer path." >&2
    exit 1
fi
grep -qx 'buildTransitive/Rusty.Engine.props' <<<"$package_entries" || {
    echo "test-csharp-sdk-package: package is missing ABI metadata." >&2
    exit 1
}
package_props=$(unzip -p "$package_path" buildTransitive/Rusty.Engine.props)
grep -q '@RUSTY_ENGINE_' <<<"$package_props" && {
    echo "test-csharp-sdk-package: package ABI metadata was not generated from AbiIdentity.g.cs." >&2
    exit 1
}
grep -q 'rusty-engine-sdk/v1' <<<"$package_props" || {
    echo "test-csharp-sdk-package: package ABI metadata does not carry the #7696 identity." >&2
    exit 1
}

cat > "$consumer_dir/NuGet.Config" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<configuration>
  <packageSources><clear /><add key="local" value="$feed_dir" /><add key="nuget.org" value="https://api.nuget.org/v3/index.json" /></packageSources>
</configuration>
EOF
cat > "$consumer_dir/Consumer.csproj" <<EOF
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <OutputType>Library</OutputType>
    <EmitCompilerGeneratedFiles>true</EmitCompilerGeneratedFiles>
    <RustyEngineProductEntryType>SdkPackageConsumer.Product</RustyEngineProductEntryType>
    <RustyEngineProductId>fixture.sdk-package</RustyEngineProductId>
    <RustyEngineProductTitle>SDK package fixture</RustyEngineProductTitle>
    <RustyEngineProductUiEntry>main.js</RustyEngineProductUiEntry>
    <RustyEngineProductFixedStepHz>60</RustyEngineProductFixedStepHz>
    <RustyEngineProductFixedStepMaxCatchUpSteps>4</RustyEngineProductFixedStepMaxCatchUpSteps>
    <RustyEngineProductDefaultWorldLights>disabled</RustyEngineProductDefaultWorldLights>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Rusty.Engine" Version="$package_version" />
    <RustyEngineContentBundle Include="rules" />
    <!-- An unnormalized root spelling stages as the directory it names. -->
    <RustyEngineContentBundle Include="mixed" Root="./mixed/" />
    <RustyEngineProductInputIntent Include="runtime.exercise" Value="payload:runtime.exercise.payload" />
    <RustyEngineProductInputIntent Include="runtime.exercise.move" Value="digital" />
    <RustyEngineProductInputMapping Include="runtime.exercise.move" Intent="runtime.exercise.move" Trigger="key:key-w:held" />
  </ItemGroup>
</Project>
EOF
cat > "$consumer_dir/Library.csproj" <<EOF
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net10.0</TargetFramework><EnableDefaultCompileItems>false</EnableDefaultCompileItems></PropertyGroup>
  <ItemGroup><Compile Include="Library.cs" /></ItemGroup>
  <ItemGroup><PackageReference Include="Rusty.Engine" Version="$package_version" /></ItemGroup>
</Project>
EOF
cat > "$consumer_dir/Library.cs" <<'EOF'
namespace SdkPackageConsumer;

public static class Library
{
    public static int Value => 1;
}
EOF
mkdir -p "$source_override_dir"
cat > "$source_override_dir/SourceOverride.csproj" <<EOF
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <EnableDefaultCompileItems>false</EnableDefaultCompileItems>
    <RustyEngineUseSourceDevelopment>true</RustyEngineUseSourceDevelopment>
    <RustyEngineSourceDevelopmentPath>$repo_root</RustyEngineSourceDevelopmentPath>
  </PropertyGroup>
  <ItemGroup><Compile Include="Library.cs" /></ItemGroup>
  <ItemGroup><PackageReference Include="Rusty.Engine" Version="$package_version" ExcludeAssets="compile;runtime" /></ItemGroup>
</Project>
EOF
cp "$consumer_dir/Library.cs" "$source_override_dir/Library.cs"
cp "$repo_root/scripts/fixtures/ImplicitRecipeChecks.cs" "$consumer_dir/ImplicitRecipeChecks.cs"
cp "$repo_root/scripts/fixtures/ImplicitAuditChecks.cs" "$consumer_dir/ImplicitAuditChecks.cs"
cp "$repo_root/scripts/fixtures/DynamicsResultChecks.cs" "$consumer_dir/DynamicsResultChecks.cs"
cp "$repo_root/scripts/fixtures/GeneratedResultCopyChecks.cs" "$consumer_dir/GeneratedResultCopyChecks.cs"
cp "$repo_root/scripts/fixtures/ColorSpaceChecks.cs" "$consumer_dir/ColorSpaceChecks.cs"
cp "$repo_root/scripts/fixtures/ProductContentBundleChecks.cs" "$consumer_dir/ProductContentBundleChecks.cs"
cp "$repo_root/scripts/fixtures/ProductContentMixedBundleChecks.cs" "$consumer_dir/ProductContentMixedBundleChecks.cs"
cp "$repo_root/scripts/fixtures/ContentContainerChecks.cs" "$consumer_dir/ContentContainerChecks.cs"
cp "$repo_root/fixtures/csharp-spatial-artifact/SpatialArtifactChecks.cs" "$consumer_dir/SpatialArtifactChecks.cs"
cp "$repo_root/fixtures/csharp-navigation-mapping/NavigationMappingChecks.cs" "$consumer_dir/NavigationMappingChecks.cs"
cp "$repo_root/fixtures/csharp-particle-emission/ParticleEmissionChecks.cs" "$consumer_dir/ParticleEmissionChecks.cs"
cp "$repo_root/fixtures/csharp-caught-refusals/CaughtRefusalChecks.cs" "$consumer_dir/CaughtRefusalChecks.cs"
cp "$repo_root/fixtures/csharp-hardware-exceptions/HardwareExceptionChecks.cs" "$consumer_dir/HardwareExceptionChecks.cs"
cp "$repo_root/fixtures/csharp-call-lane/CallLaneChecks.cs" "$consumer_dir/CallLaneChecks.cs"
cp "$repo_root/fixtures/csharp-preparation-jobs/PreparationJobChecks.cs" "$consumer_dir/PreparationJobChecks.cs"
cat > "$consumer_dir/Product.cs" <<'EOF'
using Rusty.Engine;

namespace SdkPackageConsumer;

public sealed class Product : IEngineProduct
{
    private readonly IEngineContext _engine;
    private readonly UiStream _stream;
    private readonly Material _voxelMaterial;
    private readonly SpatialSession _spatial;
    private readonly VoxelScenePresentation _voxelPresentation;
    private readonly ProductContentMixedBundleChecks _mixedBundleChecks;
    private readonly PreparationJobChecks _jobChecks;
    private bool _particlesChecked;

    public Product(ProductCreateContext context)
    {
        NavigationMappingChecks.Run(context.Engine);
        SpatialArtifactChecks.Run(context.Engine);
        ImplicitRecipeChecks.Run();
        ImplicitAuditChecks.Run(context.Engine);
        DynamicsResultChecks.Run(context.Engine);
        ColorSpaceChecks.Run();
        ProductContentBundleChecks.Run(context);
        ContentContainerChecks.Run(context.Engine, context.Content.ReadText("module-library.txt").Trim());
        _mixedBundleChecks = new ProductContentMixedBundleChecks(context);
        _jobChecks = new PreparationJobChecks(context.Jobs);
        _engine = context.Engine;
        _stream = _engine.Ui.OpenStream(new UiStreamRequest("sdk-package", "sdk.package.smoke"));
        _voxelMaterial = _engine.Graphics.CreateMaterial(new MaterialRequest(
            new Color(0.3f, 0.6f, 0.9f, 1), default, 1, new Color(1, 1, 1, 1), default, 0, false,
            MaterialAlphaMode.Opaque, 0.5f));
        _spatial = _engine.Spatial.CreateSession(new SpatialSessionConfig(1, 8, VoxelSurfaceMode.GreedyCubes));
        GeneratedResultCopyChecks.Run(_engine, _spatial);
        _engine.Voxel.ApplyEdits(new VoxelEditTransaction(
            _spatial, new[] { new VoxelEdit(VoxelEditKind.Set, new VoxelAddress(0, 0, 0), 3) }));
        _voxelPresentation = _engine.VoxelScenePresentation.ProjectScene(
            new ProjectVoxelSceneRequest(_spatial, new[] { new VoxelSceneMaterialBinding(3, _voxelMaterial) }));
        PublishUi();
    }

    public void Start() => PublishUi();
    public void Attach() { }
    public ProductUpdateResult Update(ProductUpdate update)
    {
        if (!_particlesChecked)
        {
            try
            {
                ParticleEmissionChecks.Run(_engine);
                CaughtRefusalChecks.Run(_engine, _stream);
                HardwareExceptionChecks.Run(_engine);
                CallLaneChecks.Run(_engine);
                _jobChecks.Run(_engine);
            }
            catch (System.Exception error) { System.Console.Error.WriteLine(error); throw; }
            _particlesChecked = true;
        }
        _mixedBundleChecks.Update();
        PublishUi();
        foreach (ProductInputEvent input in update.Input)
        {
            if (input.Kind == InputEventKind.Key
                && input.Keyboard == KeyboardControl.KeyF
                && input.Edge == InputEdge.Pressed)
            {
                return ProductUpdateResult.ReportFault;
            }
        }

        return ProductUpdateResult.None;
    }
    public void Pause() { }
    public void Resume() { }
    public void Restart()
    {
        _jobChecks.Restarted();
        PublishUi();
    }
    public void Shutdown() { }
    public void Dispose()
    {
        _mixedBundleChecks.Dispose();
        _voxelPresentation.Dispose();
        _spatial.Dispose();
        _voxelMaterial.Dispose();
        _stream.Dispose();
    }

    private void PublishUi()
    {
        _engine.Ui.PublishProjection(new UiProjection(_stream, UiValues.FromJson(null)));
    }
}
EOF
mkdir -p "$consumer_dir/product-ui/assets" "$consumer_dir/content/rules/nested" "$consumer_dir/content/mixed"
mkdir -p "$consumer_dir/content/spatial-artifact"
cp "$repo_root/fixtures/csharp-spatial-artifact/"*.json "$repo_root/fixtures/csharp-spatial-artifact/"*.rspatial \
  "$consumer_dir/content/spatial-artifact/"
cat > "$consumer_dir/product-ui/main.js" <<'EOF'
// package-only staged product UI
EOF
printf 'package-only staged content\n' > "$consumer_dir/content/trial.txt"
printf 'index reuse one\n' > "$consumer_dir/content/reuse.txt"
printf '{"order":["enemy"]}' > "$consumer_dir/content/rules/_index.json"
printf '{"id":"enemy"}' > "$consumer_dir/content/rules/renamed.json"
printf '{}' > "$consumer_dir/content/rules/nested/other.json"
dd if=/dev/zero of="$consumer_dir/content/rules/large.bin" bs=1048589 count=1 status=none
cp "$repo_root/fixtures/csharp-nativeaot-trial/content/trial.png" "$consumer_dir/content/mixed/texture.png"
cp "$repo_root/fixtures/csharp-nativeaot-trial/content/trial.png" "$consumer_dir/content/spatial-particle.png"
cp "$repo_root/fixtures/render/assets/kenney-retro-character/character-medium.glb" "$consumer_dir/content/mixed/character.glb"
python3 - "$repo_root/fixtures/render/assets/kenney-retro-character/character-medium.glb" "$consumer_dir/content/mixed/clip-pack.glb" <<'PY'
import json
import struct
import sys

source_path, target_path = sys.argv[1:]
source = open(source_path, "rb").read()
magic, version, total_length = struct.unpack_from("<4sII", source, 0)
if magic != b"glTF" or version != 2 or total_length != len(source):
    raise SystemExit("source animated fixture is not a complete GLB 2 file")
json_length, json_kind = struct.unpack_from("<II", source, 12)
if json_kind != 0x4E4F534A:
    raise SystemExit("source animated fixture has no leading JSON chunk")
json_start = 20
json_end = json_start + json_length
json_bytes = source[json_start:json_end]
document = json.loads(json_bytes)
names = [animation.get("name") for animation in document.get("animations", [])]
if names != ["idle", "run", "jump"]:
    raise SystemExit(f"unexpected source animation names: {names!r}")

# Change only the three animation-name tokens. The binary chunk and every
# other JSON byte (including its original whitespace padding) remain intact.
rewritten = json_bytes.decode("utf-8")
for name in names:
    original = f'"name": "{name}"'
    replacement = f'"name": "bundle-{name}"'
    if rewritten.count(original) != 1:
        raise SystemExit(f"expected one animation name token for {name!r}")
    rewritten = rewritten.replace(original, replacement, 1)
rewritten_bytes = rewritten.encode("utf-8")
rewritten_bytes += b" " * (-len(rewritten_bytes) % 4)
json.loads(rewritten_bytes)

remainder = source[json_end:]
result = struct.pack("<4sII", b"glTF", 2, 12 + 8 + len(rewritten_bytes) + len(remainder))
result += struct.pack("<II", len(rewritten_bytes), 0x4E4F534A)
result += rewritten_bytes + remainder
open(target_path, "wb").write(result)
PY
cp "$repo_root/fixtures/render/assets/noto-sans/NotoSans-Regular.woff2" "$consumer_dir/content/mixed/NotoSans-Regular.woff2"
cp "$repo_root/fixtures/render/assets/noto-sans/LICENSE" "$consumer_dir/content/mixed/NotoSans-LICENSE.txt"
cp "$repo_root/content/assets/kenney-wall-a.voxel.json" "$consumer_dir/content/mixed/wall.voxel.json"
printf 'bundle general bytes\000\377' > "$consumer_dir/content/mixed/general.bin"
printf 'bundle text body\n' > "$consumer_dir/content/mixed/readme.txt"
# A short audible PCM tone supports both admission and browser playback checks.
python3 - "$consumer_dir/content/mixed/tone.wav" <<'PY'
import math
import struct
import sys
import wave

sample_rate = 8000
frames = b"".join(struct.pack("<h", round(4000 * math.sin(2 * math.pi * 440 * i / sample_rate)))
                  for i in range(sample_rate // 2))
with wave.open(sys.argv[1], "wb") as clip:
    clip.setparams((1, 2, sample_rate, 0, "NONE", "not compressed"))
    clip.writeframes(frames)
PY
# StaticMeshAsset is the authored JSON contract whose inline payload the
# Engine packs on admission. The collision importer fixture remains a separate
# source-format test and is not substituted for this runtime asset contract.
cp "$repo_root/fixtures/csharp-static-mesh/triangle.static-mesh.json" \
  "$repo_root/fixtures/csharp-static-mesh/triangle.rstatmsh" "$consumer_dir/content/mixed/"
# Authoring sources the mixed bundle's .rusty-exclude leaves out of staging,
# its inventory and identity, and pack-content.
mkdir -p "$consumer_dir/content/mixed/source/rig/build"
printf 'source painting' > "$consumer_dir/content/mixed/source/x.png"
printf 'bake' > "$consumer_dir/content/mixed/source/rig/build/bake.bin"
printf 'thumbs' > "$consumer_dir/content/mixed/Thumbs.db"
printf '# authoring sources\nsource/**\n**/Thumbs.db\n' > "$consumer_dir/content/mixed/.rusty-exclude"

# Two content modules packed on their own into a library outside the product,
# which the product names in its own content.
module_library="$work_dir/module-library"
"$repo_root/scripts/fixtures/make-content-modules.sh" "$module_library" \
    cargo run --quiet --manifest-path "$repo_root/Cargo.toml" -p rusty-cli --bin rusty --locked --
printf '%s\n' "$module_library" > "$consumer_dir/content/module-library.txt"

# The only available package source is the fresh local feed. The SDK's source
# tree is not an input to restore or build; consumer assets must not name it.
consumer_home="$work_dir/dotnet-home"
consumer_packages="$work_dir/packages"
mkdir -p "$consumer_home" "$consumer_packages"
(
    cd "$consumer_dir"
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet restore Consumer.csproj --configfile NuGet.Config --ignore-failed-sources
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet restore Library.csproj --configfile NuGet.Config --ignore-failed-sources
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet build Library.csproj --no-restore
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet build Consumer.csproj --no-restore | tee "$work_dir/coreclr-build.log"
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet msbuild Consumer.csproj -t:StageRustyEngineCoreClrProduct \
            -p:RustyEngineProductBindHost=127.0.0.1 \
            -p:RustyEngineProductPort=40821 \
            -p:RustyEngineProductLiveDebug=true \
            > "$work_dir/coreclr-staging.log" 2>&1
)

# Every fixture product that consumes the package must still compile against
# it. They build from a copy of fixtures/ (some share sibling content), so the
# checkout gets no obj/ or bin/. csharp-crossover-performance takes the
# package's targets but compiles the Engine's C# from the checkout, which the
# copy names explicitly.
fixture_root="$work_dir/fixtures"
cp -a "$repo_root/fixtures" "$fixture_root"
find "$fixture_root" -type d \( -name obj -o -name bin \) -prune -exec rm -rf -- {} +
while IFS= read -r fixture_project; do
    source_development=()
    if [[ "$fixture_project" == fixtures/csharp-crossover-performance/* ]]; then
        source_development=(-p:RustyEngineSourceDevelopmentPath="$repo_root")
    fi
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet build "$fixture_root/${fixture_project#fixtures/}" \
            -p:RustyEngineFixtureSdkVersion="$package_version" \
            -p:RestoreAdditionalProjectSources="$feed_dir" \
            "${source_development[@]}" \
            > "$work_dir/fixture-build.log" 2>&1 || {
        echo "test-csharp-sdk-package: $fixture_project does not build against the package." >&2
        cat "$work_dir/fixture-build.log" >&2
        exit 1
    }
done < <(cd "$repo_root" && git grep -l 'Version="$(RustyEngineFixtureSdkVersion)"' -- 'fixtures/csharp-*/*.csproj')
# That build restored the checkout's Engine projects into this run's package
# cache, which goes when it ends. Restore them from the user's again, so later
# builds of them find their packages.
for engine_project in Rusty.Engine.BindingGenerator Rusty.Engine.ProductGenerator Rusty.Engine; do
    dotnet restore "$repo_root/csharp/$engine_project/$engine_project.csproj" > "$work_dir/engine-restore.log" 2>&1 || {
        echo "test-csharp-sdk-package: $engine_project did not restore again." >&2
        cat "$work_dir/engine-restore.log" >&2
        exit 1
    }
done

# The derived watch declaration that `rusty dev` reads after staging lists the
# directories of the product's referenced projects, transitive ones included,
# and never an Engine project that a source override references.
referenced_fixture="$fixture_root/csharp-referenced-projects"
check_referenced_watch_paths() {
    local watch_paths="$work_dir/referenced-watch-paths.txt"
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet msbuild "$referenced_fixture/Product/ReferencedProjects.csproj" -restore \
            -t:StageRustyEngineCoreClrProduct \
            -p:RustyEngineFixtureSdkVersion="$package_version" \
            -p:RestoreAdditionalProjectSources="$feed_dir" \
            "$@" \
            -getProperty:RustyEngineWatchPaths \
            "-getResultOutputFile:$watch_paths" \
            > "$work_dir/referenced-watch-paths.log" 2>&1 || {
        echo "test-csharp-sdk-package: the referenced-projects fixture did not stage." >&2
        cat "$work_dir/referenced-watch-paths.log" >&2
        exit 1
    }
    local declared
    declared=$(tr ';' '\n' < "$watch_paths")
    for expected in Product Product/product-ui Product/content Library Transitive; do
        grep -qxF "$referenced_fixture/$expected" <<<"$declared" || {
            echo "test-csharp-sdk-package: derived watch paths omit $expected: $declared" >&2
            exit 1
        }
    done
    if grep -qF "$repo_root/csharp/" <<<"$declared"; then
        echo "test-csharp-sdk-package: derived watch paths include an Engine source project: $declared" >&2
        exit 1
    fi
}
check_referenced_watch_paths

if [[ "$coreclr_smoke" != true ]]; then
    (
        cd "$source_override_dir"
        DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
            dotnet restore SourceOverride.csproj --configfile "$consumer_dir/NuGet.Config" --ignore-failed-sources
        DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
            dotnet build SourceOverride.csproj --no-restore
    )
    jq -e --arg package "Rusty.Engine/$package_version" \
        '.targets["net10.0"][$package] | ((.compile // {} | keys | all(.[]; endswith("/_._"))) and (.runtime // {} | keys | all(.[]; endswith("/_._"))))' \
        "$source_override_dir/obj/project.assets.json" >/dev/null || {
        echo "test-csharp-sdk-package: source override retained package compile/runtime assets." >&2
        exit 1
    }
    check_referenced_watch_paths \
        -p:RustyEngineUseSourceDevelopment=true \
        -p:RustyEngineSourceDevelopmentPath="$repo_root"
fi

staged_product_directory=$(cd "$consumer_dir" && DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
    dotnet msbuild Consumer.csproj -getProperty:RustyEngineStagedProductDirectory | tail -n 1)
[[ "$staged_product_directory" = /* ]] || {
    echo "test-csharp-sdk-package: staged Product directory was not absolute: $staged_product_directory" >&2
    exit 1
}
[[ -f "$staged_product_directory/product.json" ]] || {
    echo "test-csharp-sdk-package: CoreCLR staging did not emit product.json." >&2
    exit 1
}
[[ -f "$staged_product_directory/coreclr/Consumer.dll" ]] || {
    echo "test-csharp-sdk-package: CoreCLR staging did not emit the product assembly." >&2
    exit 1
}
if ! find "$consumer_dir/obj" -type f -name 'ProductExports.g.cs' -print -quit | grep -q .; then
    echo "test-csharp-sdk-package: the product compilation did not generate ProductExports." >&2
    exit 1
fi
if [[ -e "$consumer_dir/obj/Rusty.Engine/Composition" ]]; then
    echo "test-csharp-sdk-package: staging generated a separate composition project." >&2
    exit 1
fi
if grep -aq 'ProductExports' "$consumer_dir/bin/Debug/net10.0/Library.dll"; then
    echo "test-csharp-sdk-package: a library that references Rusty.Engine received a product export." >&2
    exit 1
fi
[[ -f "$staged_product_directory/coreclr/Consumer.runtimeconfig.json" ]] || {
    echo "test-csharp-sdk-package: CoreCLR staging did not emit the product runtimeconfig." >&2
    exit 1
}
[[ -f "$staged_product_directory/coreclr/Rusty.Engine.dll" && -f "$staged_product_directory/coreclr/Consumer.deps.json" ]] || {
    echo "test-csharp-sdk-package: CoreCLR staging did not retain its managed dependency closure." >&2
    exit 1
}
# CoreCLR runs the SDK precompiled for the machine, not the plain assembly the
# product compiles against.
cmp "$consumer_packages/rusty.engine/$package_version/buildTransitive/coreclr/linux-x64/Rusty.Engine.dll" \
    "$staged_product_directory/coreclr/Rusty.Engine.dll"
# A bundle to be copied to Windows takes the one precompiled for it.
(cd "$consumer_dir" && DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
    dotnet msbuild Consumer.csproj -nologo -verbosity:minimal -t:StageRustyEngineCoreClrProduct \
    -p:RustyEngineCoreClrRuntimeIdentifier=win-x64 -p:RustyEngineStagedProductDirectory="$work_dir/for-windows")
cmp "$consumer_packages/rusty.engine/$package_version/buildTransitive/coreclr/win-x64/Rusty.Engine.dll" \
    "$work_dir/for-windows/coreclr/Rusty.Engine.dll"
# A release's own assemblies, and the libraries they reference, are
# precompiled too, each from the one built here; the SDK's stays as it is.
(cd "$consumer_dir" && DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
    dotnet msbuild Consumer.csproj -nologo -verbosity:minimal -t:StageRustyEngineCoreClrProduct \
    -p:RustyEnginePrecompile=true -p:RustyEngineStagedProductDirectory="$work_dir/release/Product")
for assembly in Consumer Library; do
    plain=$("$repo_root/scripts/managed-image.py" "$consumer_dir/bin/Debug/net10.0/$assembly.dll")
    precompiled=$("$repo_root/scripts/managed-image.py" "$work_dir/release/Product/coreclr/$assembly.dll")
    [[ "$plain" == *" plain" && "$precompiled" == "${plain% plain} precompiled" ]] || {
        echo "test-csharp-sdk-package: $assembly.dll is not precompiled in a release: $plain, $precompiled" >&2
        exit 1
    }
done
cmp "$staged_product_directory/coreclr/Rusty.Engine.dll" "$work_dir/release/Product/coreclr/Rusty.Engine.dll"
[[ -f "$staged_product_directory/ui/main.js" && -f "$staged_product_directory/content/trial.txt" && -f "$staged_product_directory/content/mixed/texture.png" && -f "$staged_product_directory/content/mixed/character.glb" && -f "$staged_product_directory/content/mixed/clip-pack.glb" && -f "$staged_product_directory/content/mixed/NotoSans-Regular.woff2" && -f "$staged_product_directory/content/mixed/tone.wav" ]] || {
    echo "test-csharp-sdk-package: Product UI/content were not staged." >&2
    exit 1
}
jq -e '.bundles | map(.id) == ["mixed", "rules"] and map(.root) == ["mixed", "rules"] and
       ([.[] | select(.id == "mixed") | .files[].path] | sort) ==
         ["NotoSans-LICENSE.txt", "NotoSans-Regular.woff2", "character.glb", "clip-pack.glb", "general.bin", "readme.txt", "texture.png", "tone.wav", "triangle.rstatmsh", "triangle.static-mesh.json", "wall.voxel.json"]' \
    "$staged_product_directory/content/.rusty-bundles.json" >/dev/null || {
    echo "test-csharp-sdk-package: SDK staging did not generate the mixed bundle inventory." >&2
    exit 1
}
[[ ! -e "$staged_product_directory/content/mixed/source" && ! -e "$staged_product_directory/content/mixed/Thumbs.db" && ! -e "$staged_product_directory/content/mixed/.rusty-exclude" ]] || {
    echo "test-csharp-sdk-package: SDK staging copied files the mixed bundle excludes." >&2
    exit 1
}
# The documented identity over the staged inventory, pack-content of the
# source directory (applying its .rusty-exclude) and pack-content of the
# staged bundle are one identity.
inventory_identity=$(python3 - "$staged_product_directory/content/.rusty-bundles.json" <<'PY'
import hashlib, json, sys
bundle = next(b for b in json.load(open(sys.argv[1]))["bundles"] if b["id"] == "mixed")
digest = hashlib.sha256()
for path, sha in sorted((f["path"].encode(), f["sha256"]) for f in bundle["files"]):
    digest.update(path + b"\0" + bytes.fromhex(sha))
print(digest.hexdigest())
PY
)
packed_identity() {
    cargo run --quiet --manifest-path "$repo_root/Cargo.toml" -p rusty-cli --bin rusty --locked -- \
        pack-content "$1" --output "$work_dir/$2.rpak" > /dev/null
    cargo run --quiet --manifest-path "$repo_root/Cargo.toml" -p rusty-cli --bin rusty --locked -- \
        inspect-content "$work_dir/$2.rpak" | jq -r .identity
}
source_identity=$(packed_identity "$consumer_dir/content/mixed" mixed-source)
staged_identity=$(packed_identity "$staged_product_directory/content/mixed" mixed-staged)
[[ ${#inventory_identity} == 64 && "$inventory_identity" == "$source_identity" && "$source_identity" == "$staged_identity" ]] || {
    echo "test-csharp-sdk-package: mixed bundle identities differ: inventory $inventory_identity, pack-content $source_identity, staged pack $staged_identity." >&2
    exit 1
}
# The content index lists every staged file, bundle members included, with
# the SHA-256 staging wrote; the runtime takes it as written.
content_index="$staged_product_directory/content/.rusty-content.json"
index_sha() {
    jq -r --arg path "$1" '.files[] | select(.path == $path) | .sha256' "$content_index"
}
reuse_sha=$(sha256sum "$staged_product_directory/content/reuse.txt" | cut -d' ' -f1)
[[ "$(index_sha reuse.txt)" == "$reuse_sha" && "$(index_sha mixed/texture.png)" == "$(sha256sum "$staged_product_directory/content/mixed/texture.png" | cut -d' ' -f1)" ]] || {
    echo "test-csharp-sdk-package: the content index does not state the staged files' SHA-256." >&2
    exit 1
}
restage_assets() {
    (
        cd "$consumer_dir"
        DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
            dotnet msbuild Consumer.csproj -t:StageRustyEngineProductAssets > "$work_dir/asset-staging.log" 2>&1
    )
}
# A file whose length and write time are unchanged keeps its digest: a
# planted one survives the restage, so staging hashed nothing for it.
# (In place: the task reads back only the compact form it writes.)
planted=$(printf '%064d' 0)
sed -i "s/$reuse_sha/$planted/" "$content_index"
restage_assets
[[ "$(index_sha reuse.txt)" == "$planted" ]] || {
    echo "test-csharp-sdk-package: restaging hashed a file whose length and write time were unchanged." >&2
    exit 1
}
# Bytes of the same length with an older write time are hashed again.
printf 'index reuse two\n' > "$consumer_dir/content/reuse.txt"
touch -d '2001-01-01 00:00:00' "$consumer_dir/content/reuse.txt"
restage_assets
[[ "$(index_sha reuse.txt)" == "$(sha256sum "$consumer_dir/content/reuse.txt" | cut -d' ' -f1)" ]] || {
    echo "test-csharp-sdk-package: restaging reused a digest for changed bytes of equal length and an older write time." >&2
    exit 1
}
jq -e '.coreclr.assembly == "coreclr/Consumer.dll" and .coreclr.runtimeconfig == "coreclr/Consumer.runtimeconfig.json" and (.nativeAot | not)' \
    "$staged_product_directory/product.json" >/dev/null || {
    echo "test-csharp-sdk-package: CoreCLR manifest shape is not the V1 Product bundle." >&2
    exit 1
}
jq -e '.server == {"bindHost":"127.0.0.1","port":40821,"liveDebug":true}' \
    "$staged_product_directory/product.json" >/dev/null || {
    echo "test-csharp-sdk-package: SDK staging did not apply the server override properties." >&2
    exit 1
}
jq -e '.lifecycle == {"fixedStep":{"hz":60,"maxCatchUpSteps":4}} and .input.intents == [{"id":"runtime.exercise","value":"payload:runtime.exercise.payload"},{"id":"runtime.exercise.move","value":"digital"}] and .input.mappings == [{"id":"runtime.exercise.move","intent":"runtime.exercise.move","trigger":"key:key-w:held"}]' \
    "$staged_product_directory/product.json" >/dev/null || {
    echo "test-csharp-sdk-package: SDK staging did not emit the declared lifecycle/input metadata." >&2
    exit 1
}
jq -e '.renderer.defaultLights == {"world":"disabled","viewmodel":"neutral"}' \
    "$staged_product_directory/product.json" >/dev/null || {
    echo "test-csharp-sdk-package: SDK staging did not emit independent default-light configuration." >&2
    exit 1
}
if (
    cd "$consumer_dir"
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet msbuild Consumer.csproj -t:ValidateRustyEngineProduct \
            -p:RustyEngineProductDefaultWorldLights=Neutral \
            > "$work_dir/invalid-default-world-lights.log" 2>&1
); then
    echo "test-csharp-sdk-package: SDK staging accepted an invalid default world-light mode." >&2
    exit 1
fi
rg -F -q 'RustyEngineProductDefaultWorldLights must be neutral or disabled.' \
    "$work_dir/invalid-default-world-lights.log" || {
    echo "test-csharp-sdk-package: invalid default world-light rejection was not actionable." >&2
    cat "$work_dir/invalid-default-world-lights.log" >&2
    exit 1
}
if find "$consumer_dir" -path '*/NativeProduct.cs' -o -path '*/NativeProduct.csproj' | grep -q .; then
    echo "test-csharp-sdk-package: ordinary package consumer acquired a checked NativeProduct bridge." >&2
    exit 1
fi
if rg -F -q "$repo_root" "$consumer_dir/obj" "$consumer_packages"; then
    echo "test-csharp-sdk-package: package-only consumer leaked an Engine source path." >&2
    exit 1
fi

host_bundle_dir="$work_dir/host-bundle"
mkdir -p "$host_bundle_dir"
printf '<!doctype html><title>Rusty Engine C# package smoke</title>\n' > "$host_bundle_dir/index.html"
if [[ "$coreclr_smoke" == true ]]; then
    cargo run --manifest-path "$repo_root/Cargo.toml" -p csharp-product-runtime --bin rusty-product-host --locked -- \
        --loader coreclr \
        --library "$staged_product_directory/coreclr/Consumer.dll" \
        --runtimeconfig "$staged_product_directory/coreclr/Consumer.runtimeconfig.json" \
        --bundle-dir "$host_bundle_dir" \
        --content-dir "$staged_product_directory/content" \
        --persistence-root "$work_dir/persistence" \
        --direct-intent runtime.exercise=payload:runtime.exercise.payload \
        --port 0 \
        --exercise 2>&1 | tee "$work_dir/coreclr-exercise.log"
    # The fault exercise restarts the product, which ends its preparation jobs' generation.
    grep -Fxq PREPARATION_JOB_CHECKS_PASSED "$work_dir/coreclr-exercise.log" || {
        echo "test-csharp-sdk-package: the CoreCLR exercise did not restart the product after its preparation job checks." >&2
        exit 1
    }
fi

if [[ "$run_aot" == true ]]; then
    # NativeAOT starts from a clean copy of the product: it must not need a
    # CoreCLR build or stage first.
    aot_dir="$work_dir/aot-consumer"
    rsync -a --exclude obj --exclude bin "$consumer_dir/" "$aot_dir/"
    (
        cd "$aot_dir"
        DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
            dotnet msbuild Consumer.csproj -restore -t:VerifyRustyEngineAot \
                -p:RustyEngineProductBindHost=127.0.0.1 \
                -p:RustyEngineProductPort=40821 \
                -p:RustyEngineProductLiveDebug=true \
                > "$work_dir/nativeaot-staging.log" 2>&1
    )
    if grep -Eiq 'warning (CS|RS)[0-9]+:' "$work_dir/coreclr-build.log" "$work_dir/coreclr-staging.log" "$work_dir/nativeaot-staging.log"; then
        echo "test-csharp-sdk-package: CoreCLR/NativeAOT product build emitted compiler or analyzer warnings." >&2
        cat "$work_dir/coreclr-build.log" "$work_dir/coreclr-staging.log" "$work_dir/nativeaot-staging.log" >&2
        exit 1
    fi
    aot_staged="$aot_dir/obj/Rusty.Engine/Product"
    [[ -f "$aot_staged/native/Consumer.so" ]] || {
        echo "test-csharp-sdk-package: explicit linux-x64 NativeAOT verification did not stage its module." >&2
        exit 1
    }
    if [[ -e "$aot_staged/coreclr" || -e "$aot_dir/bin/Debug/net10.0/Consumer.dll" ]]; then
        echo "test-csharp-sdk-package: NativeAOT staging built or staged the CoreCLR product." >&2
        exit 1
    fi
    jq -e '.nativeAot.module == "native/Consumer.so" and (.coreclr | not) and .server.liveDebug == true' \
        "$aot_staged/product.json" >/dev/null || {
        echo "test-csharp-sdk-package: NativeAOT manifest does not list exactly the staged module." >&2
        exit 1
    }
    [[ -f "$aot_staged/ui/main.js" && -f "$aot_staged/content/mixed/texture.png" && -f "$aot_staged/content/.rusty-bundles.json" ]] || {
        echo "test-csharp-sdk-package: NativeAOT staging did not stage Product UI/content." >&2
        exit 1
    }
    # Exercise the generated package consumer through the native loader too.
    cargo run --manifest-path "$repo_root/Cargo.toml" -p csharp-product-runtime --bin rusty-product-host --locked -- \
        --library "$aot_staged/native/Consumer.so" \
        --bundle-dir "$host_bundle_dir" \
        --content-dir "$aot_staged/content" \
        --persistence-root "$work_dir/aot-persistence" \
        --direct-intent runtime.exercise=payload:runtime.exercise.payload \
        --port 0 \
        --exercise
    # A combined bundle is explicit and lists both loaders' artifacts.
    (
        cd "$aot_dir"
        DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
            dotnet msbuild Consumer.csproj -t:StageRustyEngineCombinedProduct > "$work_dir/combined-staging.log" 2>&1
    )
    jq -e '.nativeAot.module == "native/Consumer.so" and .coreclr.assembly == "coreclr/Consumer.dll"' \
        "$aot_staged/product.json" >/dev/null && [[ -f "$aot_staged/coreclr/Consumer.dll" ]] || {
        echo "test-csharp-sdk-package: combined staging did not list both loaders." >&2
        exit 1
    }
# The build compiles the product; staging finds it compiled and warns of nothing.
elif grep -Eiq 'warning (CS|RS)[0-9]+:' "$work_dir/coreclr-build.log" "$work_dir/coreclr-staging.log"; then
    echo "test-csharp-sdk-package: CoreCLR product build emitted compiler or analyzer warnings." >&2
    cat "$work_dir/coreclr-build.log" "$work_dir/coreclr-staging.log" >&2
    exit 1
fi

# The SDK's interop warning baseline stays in its own generated source. It must
# not become a package-wide NoWarn that hides an ordinary product warning.
if [[ "$coreclr_smoke" == true ]]; then
    # The release pair's consumer, on this checkout's debug build laid out as a
    # pair. No browser opens the host, so its shell is a stub.
    cargo build --manifest-path "$repo_root/Cargo.toml" --locked -p csharp-engine-test-host
    built="${CARGO_TARGET_DIR:-$repo_root/target}/debug"
    pair="$work_dir/pair"
    mkdir -p "$pair/runtime-pack/share" "$work_dir/pair-consumer"
    install -D -t "$pair/runtime-pack/bin" "$built/rusty-product-host" "$built/rusty"
    install -D -t "$pair/runtime-pack/lib" "$built/librusty_engine_test_host.so"
    cp -a "$host_bundle_dir" "$pair/runtime-pack/share/browser"
    ln -s "$feed_dir" "$pair/sdk-feed"
    "$repo_root/scripts/test-csharp-consumer.sh" "$work_dir/pair-consumer" "$pair" "$package_version"
    echo "csharp SDK CoreCLR package smoke passed"
    exit 0
fi

warning_dir="$work_dir/warning-consumer"
mkdir -p "$warning_dir"
cat > "$warning_dir/WarningConsumer.csproj" <<EOF
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>
  <ItemGroup><PackageReference Include="Rusty.Engine" Version="$package_version" /></ItemGroup>
</Project>
EOF
cat > "$warning_dir/Warning.cs" <<'EOF'
namespace SdkPackageWarningConsumer;

public static class WarningSurface
{
    private static int Unassigned;

    public static int Read() => Unassigned;
}
EOF
cat > "$warning_dir/NuGet.Config" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<configuration>
  <packageSources><clear /><add key="local" value="$feed_dir" /></packageSources>
</configuration>
EOF
(
    cd "$warning_dir"
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet restore WarningConsumer.csproj --configfile NuGet.Config --ignore-failed-sources >/dev/null
    DOTNET_CLI_HOME="$consumer_home" NUGET_PACKAGES="$consumer_packages" \
        dotnet build WarningConsumer.csproj --no-restore > "$work_dir/product-warning.log" 2>&1
)
grep -Eiq 'warning CS0649:' "$work_dir/product-warning.log" || {
    echo "test-csharp-sdk-package: package-wide warning suppression hid the ordinary product CS0649 warning." >&2
    cat "$work_dir/product-warning.log" >&2
    exit 1
}

echo "csharp SDK package consumer proof passed"
