#!/usr/bin/env bash
set -euo pipefail

# Ordinary C# development consumes the immutable SDK package, stages the
# generated CoreCLR Product, and runs it through the Rust host. NativeAOT is a
# deliberate fidelity check; keep it opt-in so routine C# CI follows the same
# CoreCLR path as `rusty dev`.
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

usage() {
  echo "usage: $(basename "$0") [--aot]" >&2
}

verify_aot=false
while (($#)); do
  case "$1" in
    --aot)
      verify_aot=true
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

package_arguments=(--coreclr-smoke)
if [[ "$verify_aot" == true ]]; then
  package_arguments+=(--aot)
fi
"$REPO_ROOT/scripts/test-csharp-sdk-package.sh" "${package_arguments[@]}"
# Building Rusty.Engine above ran the binding generator, which rewrites the
# checked-in ABI identity. A difference means a commit changed the ABI
# without it, and a pair built from that commit fails on a dirty checkout.
abi_identity=rust/crates/csharp-engine-abi/src/generated_abi_identity.rs
if ! git -C "$REPO_ROOT" diff --exit-code -- "$abi_identity"; then
  echo "verify-csharp: $abi_identity is stale; run scripts/generate-csharp-native-bindings.sh and commit the regenerated ABI identity" >&2
  exit 1
fi
# The generator's borrowed-result copies and refusals, against a hand-written table.
"$REPO_ROOT/scripts/test-csharp-binding-generator-results-fixture.sh"
# The fixtures that reference the Engine's C# projects rather than the package
# (the package's fixtures compile in the SDK smoke above) still compile.
while IFS= read -r fixture_project; do
  dotnet build "$REPO_ROOT/$fixture_project" --nologo --verbosity quiet
done < <(cd "$REPO_ROOT" && git grep -l 'csharp/Rusty.Engine/Rusty.Engine.csproj' -- 'fixtures/csharp-*/*.csproj')
# The generated debug-command catalog's registration and dispatch assertions.
dotnet run --project "$REPO_ROOT/fixtures/csharp-debug-command-catalog/CsharpDebugCommandCatalog.csproj" --no-build
# These executable examples assert what the managed helpers do. Some run the
# Engine's own services through EngineTestHost, with the library built here
# (csharp/EngineTestHost.props). Build each once in the same configuration,
# then run every assertion without triggering a second Release build.
cargo build --manifest-path "$REPO_ROOT/Cargo.toml" --locked --package csharp-engine-test-host
mapfile -t example_projects < <(cd "$REPO_ROOT" && git ls-files -- 'csharp/*.Example/*.csproj')
for example_project in "${example_projects[@]}"; do
  dotnet build "$REPO_ROOT/$example_project" --configuration Release --nologo --verbosity quiet
done
for example_project in "${example_projects[@]}"; do
  example_dir="${example_project%/*}"
  dotnet run --project "$REPO_ROOT/$example_dir" --configuration Release --no-build
done

if [[ "$verify_aot" != true ]]; then
  echo "generated C# SDK package, CoreCLR Product staging, and Rust host lifecycle smoke passed"
  exit 0
fi

echo "generated C# SDK package/CoreCLR smoke and NativeAOT fidelity exercise passed"
