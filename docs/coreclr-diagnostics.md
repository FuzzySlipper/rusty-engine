# CoreCLR profiling and managed debugging

The packaged Rust host loads ordinary CoreCLR. Standard .NET diagnostics attach
to its **runtime process**, whose executable is named `rusty-product-host`, not
`dotnet`. The `rusty dev` process and the supervisor that starts the runtime do
not run product C#. Run the managed tools on the machine that runs the runtime,
as the user running the product.

## Find the current runtime process

Engine contributors can resolve a selected product without guessing among
native-named processes:

```bash
python3 /path/to/rusty-engine/scripts/find-coreclr-runtime.py \
  --project /path/to/Game.csproj > /tmp/game-runtime.json
managed_pid=$(jq -r .pid /tmp/game-runtime.json)
cat /tmp/game-runtime.json
```

The Linux helper checks the live runtime arguments, loaded CoreCLR, and default
Unix diagnostic socket. It returns `pid`, `parentPid`, `productDirectory`, and
`diagnosticPort`. Use `--product /exact/staged/Product` for custom staging, or
add `--pid N` to select among multiple matching sessions. No match or ambiguity
is an error. It reads live processes through `/proc`, not saved records.

Rediscover after every source restage, runtime restart, or `rusty dev`
restart. Both PID and socket can change. The helper is optional
contributor tooling, not a Python dependency of the SDK/runtime pack.
`dotnet-trace ps` is also useful, but may fail while enumerating unrelated
processes; explicit runtime selection avoids that enumeration path.

CoreCLR's [diagnostic port](https://learn.microsoft.com/en-us/dotnet/core/diagnostics/diagnostic-port)
is normally `${TMPDIR:-/tmp}/dotnet-diagnostic-PID-STARTTIME-socket` on Linux.
A missing socket can mean startup is incomplete, another user owns the process,
or diagnostics were disabled with `DOTNET_EnableDiagnostics=0`.

## What is compiled while the game runs

Under CoreCLR a method is compiled when it is first called, within the update
that calls it. `Rusty.Engine.dll` is staged precompiled for Linux and Windows on
x64, so the first use of an Engine service costs little of that; methods called
often are still compiled again, better, on a thread of their own. A
[release](desktop-shell.md)'s own assemblies are precompiled too. Under
`rusty dev` the product's own methods are compiled at first use, and .NET's
generic types over its value types or the Engine's can be in a release as well:
a system that first runs in the middle of a fight can run once, on nothing,
while the level loads. To list what was compiled, and when:

```bash
DOTNET_JitStdOutFile=/tmp/compiled.txt DOTNET_JitDisasmSummary=1 rusty dev
```

NativeAOT compiles nothing while it runs.

The staged file is the one for the machine that builds, and another platform
refuses it with `BadImageFormatException`, as it does a release's assemblies. To stage a bundle on Linux that is
copied to Windows, name the platform; `any` stages the plain assembly, which
runs on both and is compiled at first use:

```bash
dotnet msbuild src/Game/Game.csproj -restore -t:StageRustyEngineCoreClrProduct -p:RustyEngineCoreClrRuntimeIdentifier=win-x64
```

## Capture managed work and allocation

Install the ordinary Microsoft tools where convenient; no product changes are
needed. For example, install `dotnet-trace`, `dotnet-counters`, and `dotnet-dump`
with `dotnet tool install --tool-path /tmp/dotnet-tools TOOL_NAME`. Add that
directory to the shell's PATH. Keep captures outside watched product sources.

With .NET 10 diagnostics tools:

```bash
dotnet-trace collect --process-id "$managed_pid" \
  --profile dotnet-sampled-thread-time,gc-verbose --duration 00:00:12 \
  --output /tmp/game.nettrace
dotnet-trace report /tmp/game.nettrace topN -n 15
dotnet-trace convert /tmp/game.nettrace --format Speedscope --output /tmp/game

dotnet-counters collect --process-id "$managed_pid" --counters System.Runtime \
  --refresh-interval 1 --duration 00:00:12 --format json \
  --output /tmp/game-counters.json
```

The trace resolves product and generated callback methods. Sampled managed
thread time includes waits; its percentages are **not CPU utilization**. Use
`dotnet.process.cpu.time` counters alongside allocation, collection, heap, and
GC pause counters. Rates and per-generation collection counts must be interpreted
with their reported units. These captures help separate expensive C# callbacks
from allocation pressure; they do not attribute native Rust or GPU time.
For actual native/kernel CPU stacks, use a native profiler or the separately
supported `dotnet-trace collect-linux` route and its OS requirements.

See Microsoft's [trace guide](https://learn.microsoft.com/en-us/dotnet/core/diagnostics/dotnet-trace)
and [counter guide](https://learn.microsoft.com/en-us/dotnet/core/diagnostics/dotnet-counters).

## Break in a product callback

Any `rusty dev` session can be debugged:

```bash
/path/to/runtime-pack/bin/rusty dev --project /path/to/Game.csproj \
  --runtime /path/to/runtime-pack
```

The product host has no deadline for loading the product or for a callback.
A paused or hung callback holds its runtime until you continue, detach or stop
the session. Source restaging still replaces the runtime, and stopping the
session still stops it, even while it is loading at a breakpoint. A runtime
that does not stop within ten seconds is killed, so avoid editing while
inspecting a paused callback, and rediscover before attaching again. `--live-debug`
enables the Engine live-debug command surface; it does not enable managed
breakpoints.

Build the product in Debug with portable PDBs and matching source. For reliable
local inspection, set `<Optimize>false</Optimize>` and
`<DebugType>portable</DebugType>` in the ordinary product project. Embedded source
(`<EmbedAllSources>true</EmbedAllSources>`) is optional. Keep the product DLL and
PDB together in staged `coreclr/` output; do not replace generated entrypoints.

[Samsung netcoredbg](https://github.com/Samsung/netcoredbg) is a working Linux
managed debugger for this host. It supports CLI and standard Debug Adapter
Protocol (`--interpreter=vscode`) clients. Run it from outside the watched
product tree so its history/log files do not trigger restaging:

```bash
cd /tmp
/path/to/netcoredbg --interpreter=cli --attach "$managed_pid"
```

Its [CLI commands](https://github.com/Samsung/netcoredbg/blob/master/docs/cli.md)
include `break /absolute/path/Product.cs:18`, `continue`, `backtrace`,
`print callbackNumber`, `delete 1`, `detach`, and `quit`. Choose an executable
line and a local from your actual product. In a DAP client, set a source
breakpoint, continue to the callback, inspect locals, then continue and detach.
Debugger expression support varies; a simple local read is the reliable starting
point. Prefer unoptimized code; a Release local may have been eliminated.

For an SSH workflow, open the product folder on the runtime machine using a
remote editor and run its managed debugger adapter there. A C# extension's
[CoreCLR attach configuration](https://code.visualstudio.com/docs/csharp/debugging)
uses `"type": "coreclr"`, `"request": "attach"`, and the discovered runtime PID
as `"processId"`. Select the native-named runtime process explicitly. Source paths must
match its PDB, or be mapped by the debugger. The debugger adapter runs beside
the runtime, so no debugger port needs to be exposed. netcoredbg's DAP adapter
over local stdio is the tested path; editor UIs are not individually tested.

### Suspend before managed startup

For startup EventPipe collection, stage first, then set
`DOTNET_DefaultDiagnosticPortSuspend=1` **only on the host launch**. Setting it
on `rusty dev` also affects the `dotnet` build commands it starts.

```bash
dotnet msbuild /path/to/Game.csproj -restore -t:StageRustyEngineCoreClrProduct
# Obtain the staged directory with -getProperty:RustyEngineStagedProductDirectory.
DOTNET_DefaultDiagnosticPortSuspend=1 /path/to/runtime-pack/bin/rusty-product-host \
  --product /path/to/staged/Product --loader coreclr --supervised \
  --runtime-instance-id 1
```

Keep that terminal's stdin open. In another terminal, discover the runtime
and start `dotnet-trace collect --process-id "$managed_pid" ...`; its normal
resume behavior releases diagnostic startup suspension. Until managed startup
finishes, the listener answers 503. Diagnostic startup suspension
is distinct from a source debugger breakpoint.

## Dumps, native frames, and NativeAOT

A bounded managed stack capture uses the same runtime PID:

```bash
dotnet-dump collect --process-id "$managed_pid" --type Mini --output /tmp/game.dmp
dotnet-dump analyze /tmp/game.dmp -c 'clrstack -all' -c exit
```

A mini dump is useful for stacks, not complete heap analysis. Collection briefly
suspends the runtime. See the [managed dump guide](https://learn.microsoft.com/en-us/dotnet/core/diagnostics/debug-linux-dumps).
For Rust stacks and native/mixed investigation, see [runtime profiling](runtime-profiling.md)
for the symbols archive and user-mode Linux CPU capture. Use GDB/LLDB for
native debugger inspection. `dotnet-dump` is not a native debugger.

NativeAOT is a separate fidelity/release lane. It has no CoreCLR diagnostic socket or
ordinary managed-debugger attach parity. Use the published native debug symbols
and native tools; Microsoft's [NativeAOT diagnostics guide](https://learn.microsoft.com/en-us/dotnet/core/deploying/native-aot/diagnostics)
describes its different support. No profiler runs continuously by default.
