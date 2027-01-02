# Runtime timing and native profiles

Use [CoreCLR diagnostics](coreclr-diagnostics.md) for managed attachment,
EventPipe, counters, and dumps. This guide adds callback timing and
optimized Rust CPU sampling. These observations support investigation; they do
not change product scheduling or enable continuous stack collection.

## Read the product/runtime lane

Start the packaged product with `rusty dev --live-debug`. Its optional Engine
live-debug panel and `rusty-live-debug` CLI read the same bounded snapshot:

```bash
curl -fsS -X POST -H 'Content-Type: application/json' -d '{}' \
  http://127.0.0.1:PORT/__rusty/product/runtime/diagnostics/read > /tmp/before.json
jq '.telemetry' /tmp/before.json
```

`updateAttribution` retains up to 2,048 completed C# callback samples, with
p50/p95/max, the incarnation's slowest callback, and as `slowestUpdates` the
twenty updates of the window that took longest with what followed the callback
counted in. Each sample identifies its
runtime instance/generation/control revision, simulation step, and admitted
step count. Realtime catch-up is one callback carrying several admitted steps;
callback frequency is not the fixed simulation frequency.

Realtime callbacks and manual steps retain their attribution.
`inFlightOperation` and its age observe a running callback without acquiring
the product lock. A new runtime incarnation starts a new distribution.

Runtime progress measures completed updates in the runtime process, not a
browser clock or simulation-step count. No samples, only one sample, or no recent
progress produces an explicit reason instead of a fabricated rate. A paused or
busy runtime leaves an aging last sample; diagnostics reads remain independent
of the callback lock.

| Fact | Meaning |
| --- | --- |
| `callbackDurationUs` | Elapsed C# callback, **including** native Engine services it calls. |
| Character/residency/scene service totals | Nested within the callback; do not add them to it. |
| `postCallbackDurationUs` | Rust staging, presentation reduction/output conversion, commit and completion after callback return. |

These are elapsed durations, not CPU profiles. Keep the runtime identity with a
capture; never correlate an old runtime's trace with a replacement's callback
statistics.

## Each Engine call

A product's own developer tool can be told of every Engine service call as it
is made, without wrapping any:

```csharp
internal sealed class CallTimes : IEngineCallListener
{
    private readonly Dictionary<(string Service, string Operation), (int Calls, long Ticks)> _times = [];

    public void Called(string service, string operation, long began, long ended)
    {
        ref (int Calls, long Ticks) time = ref CollectionsMarshal.GetValueRefOrAddDefault(_times, (service, operation), out _);
        time.Calls++;
        time.Ticks += ended - began;
    }
}

EngineCalls.Listener = callTimes;   // null again when the tool is closed
```

- `began` and `ended` are `Stopwatch` ticks around the Engine's own work.
  Copying a request's text and lists to it, and its answer back, is the
  caller's time and falls outside. For a call that carries long lists, what the
  product times around it is therefore more than what the listener is told.
- Refused calls are told too. A handle's `Dispose` is told as the operation
  that gives the handle back, such as `Spatial.DestroySession`.
- `Called` runs on the update, between the Engine's answer and the caller's
  getting it. Keep it to a few additions. It makes no memory of its own, and
  cannot call an Engine service: that is refused, also after it has set
  `EngineCalls.Listener` to something else, which counts from the next call on.
  A listener that throws is reported to the error stream and told no more; the
  call goes on.
- One listener serves the process. Where several games run in it, as tests do in
  parallel, it is told of every game's calls, each on that game's thread and at
  times on several at once.
- Until somebody listens a call pays for one test of a static field, less than a
  nanosecond. After a listener has left it pays for two tests more. A listener
  costs some 60 ns a call (Core i7-12700K).

What the Engine did after an update is not part of any call. Read it as
`postCallbackDurationUs` of `slowestUpdates`, and join the two by
`simulationStep`: it is the `SimulationStep` of the facts that update was given.

## Simulation and display cadence

The runtime host schedules realtime observations against absolute deadlines.
Callback, output conversion and delivery time consume the tick budget instead
of adding another full interval after each operation. After a missed deadline
the next observation follows the late one within about a millisecond, so updates
that take longer than a step come as fast as they can; lifecycle admission still
owns the fixed-step catch-up cap and dropped-step accounting.
Pausing resets the host schedule phase. Observation intervals round up to
avoid waking before an exact fixed-step boundary.

The runtime renderer draws independently of the C# callback: streamed frames
come from a render thread, and the desktop window draws every frame itself.
Configured product cameras hold the latest published pose by default. The
opt-in `CameraView.UpdateCameraSample` path samples translation or full camera
pose at render time; see [camera
composition](csharp-lifecycle.md#retained-camera-composition). This does not
introduce a variable-rate C# callback. Rust work invoked synchronously from an
update still consumes that update's budget, even if it uses worker threads
internally. Work that should finish later needs an explicit asynchronous
job/result boundary; waiting for it inside a fixed update keeps it on the
critical path. Fast GPU timing does not establish smooth camera delivery.
Compare the `engine.renderer` frame rate and render/readback/encode medians
(see [renderer statistics](performance.md#renderer-statistics)) with runtime
progress and callback cost. Do not infer a fixed simulation rate from the
frame rate or the number of batched C# callbacks.

## Optimized Linux native capture

Runtime packs build Rust with release optimization and `line-tables-only`
debug information. A published pair and its desktop pack ship without it, so
perf, gdb and Rust backtraces show their native frames without names. Each
release has it in an optional archive per target,
`rusty-engine-symbols-<version>-<target>.tar.xz`, whose `runtime-pack/` and
`desktop-pack/` unpack over the installed pair's. Take `runtime-pack/` for the
pair `rusty install` installed:

```bash
version=0.1.0-dev.abc123def456
curl -fLO https://github.com/FuzzySlipper/rusty-engine/releases/download/csharp-sdk-v$version/rusty-engine-symbols-$version-linux-x64.tar.xz
tar -xJf rusty-engine-symbols-$version-linux-x64.tar.xz -C ~/.cache/rusty-engine/pairs/$version runtime-pack
```

On Windows, in PowerShell:

```powershell
$version = "0.1.0-dev.abc123def456"
curl.exe -fLO https://github.com/FuzzySlipper/rusty-engine/releases/download/csharp-sdk-v$version/rusty-engine-symbols-$version-win-x64.tar.xz
tar -xf rusty-engine-symbols-$version-win-x64.tar.xz -C $HOME\.cache\rusty-engine\pairs\$version runtime-pack
```

Window output runs the desktop pack's host. Once the product has run in a
window, so that the pair has its `desktop-pack`, run the same `tar` command
without `runtime-pack` at the end to take both parts. Earlier than that it
would make a `desktop-pack` directory that `rusty` cannot install the pack
into. `pair-release.json` names the archives under `symbols` and
`targets."win-x64".symbols`.

On Linux the file/line mappings sit in `.debug/` beside the stripped binaries
(`bin/.debug/rusty-product-host.debug`,
`lib/.debug/librusty_engine_test_host.so.debug`), where perf, gdb and Rust
backtraces find them through each binary's debuglink. On Windows each `.pdb`
sits beside its binary under the name the binary records
(`bin/rusty_product_host.pdb`). `RUST_BACKTRACE=1` prints a backtrace with a
native panic. A contributor pack from `scripts/build-runtime-pack.sh` holds its
debug information already, and a [release](desktop-shell.md#shipping-a-product) never
does. Every pack's `symbols/build-info.txt`
records the source revision, dirty-state indication, compiler and profile
information. Keep the entire matching pack and its symbols with the profile. Ordinary product launch still
needs no source checkout. An investigator uses that revision's source for code
inspection. A dirty contributor pack is explicitly identified as such.

For native local-variable debugging, contributors can build a separate pack
with `CARGO_PROFILE_RELEASE_DEBUG=2 ./scripts/build-runtime-pack.sh --output NEW_DIR`.
This preserves optimization; some variables can still be optimized away.
See [Cargo debug profiles](https://doc.rust-lang.org/cargo/reference/profiles.html#debug).

Use a standard Linux `perf` installation. `perf_event_paranoid=2` permits
sampling this user's process in user mode:

```bash
# Start a disposable investigation session. Enable JIT symbol export only here.
DOTNET_PerfMapEnabled=3 /path/to/runtime-pack/bin/rusty dev \
  --project /path/to/Game.csproj --runtime /path/to/runtime-pack --live-debug

# In another terminal, rediscover the current managed/native runtime process.
python3 /path/to/rusty-engine/scripts/find-coreclr-runtime.py \
  --project /path/to/Game.csproj > /tmp/runtime.json
managed_pid=$(jq -r .pid /tmp/runtime.json)

# Capture outside watched product sources. CPU samples exclude sleeping time.
mkdir -p /tmp/runtime-profile
cd /tmp/runtime-profile
perf record -F 500 -e cpu-clock:u --call-graph dwarf,4096 \
  -p "$managed_pid" -o perf.data -- sleep 8
perf report --stdio --no-children -g none --full-source-path \
  --sort dso,symbol,srcline -i perf.data > hotspots.txt
perf script --no-inline -G -i perf.data -F ip,sym,dso > leaf-addresses.txt
```

`--call-graph dwarf` supports optimized Rust which may omit frame pointers.
The bounded stack dump can truncate deep stacks; a named native leaf/source line
is useful without claiming every managed/native transition unwinds completely.
Use child/inclusive views deliberately: summing parent and leaf percentages
counts the same samples repeatedly. See [perf record](https://man7.org/linux/man-pages/man1/perf-record.1.html)
and [kernel perf permissions](https://docs.kernel.org/admin-guide/perf-security.html).

CoreCLR's [perf map export](https://learn.microsoft.com/en-us/dotnet/core/runtime-config/debugging-profiling#export-perf-maps-and-jit-dumps)
records managed code address ranges and names. Keep `/tmp/perf-PID.map` with the
raw data and rendered report. Export has overhead while code is compiled, so
keep it opt-in. `perf report` resolves Rust but can leave managed
`memfd:doublemapper` addresses unnamed; match those leaf PCs against the
exported map, and use an EventPipe trace for a directly named managed report.
Do not attribute unresolved JIT samples to Rust. Complete automatic mixed-stack
symbolization is not provided.

Record diagnostics immediately before and after sampling. `runtime.json` includes
`runtimeInstanceId`; compare it to the callback sample binding. Also retain the matching pack's `runtime-manifest.json`,
`symbols/build-info.txt`, product DLL/PDBs, tool versions, and exact commands.
Rediscover after any restart, as described in the managed guide.

CPU samples distinguish scheduled native/managed work from waits. Pair them with
`System.Runtime` CPU-time counters and the elapsed callback durations to
identify time that needs further investigation. Ordinary EventPipe sampled
thread time includes waits and does not provide Rust CPU stacks. This user-mode
recipe does not capture kernel stacks or off-CPU wait stacks.

[Native-aware .NET collection](https://learn.microsoft.com/en-us/dotnet/core/diagnostics/dotnet-trace)
(`dotnet-trace collect-linux`) is an alternative where its tracefs access and
other platform requirements are met, not a dependency of this workflow.
NativeAOT remains a separate native-debugging lane.

## Heap by call site on Linux

The host's Rust code allocates from mimalloc, on Windows too. A profiler that stands in for
`malloc` (heaptrack, or jemalloc preloaded with `MALLOC_CONF=prof:true`)
therefore sees only what C and C++ code allocates. To see the Engine's memory
too, build a host without the `#[global_allocator]` in
`rust/crates/csharp-product-runtime/src/main.rs`. The managed heap is
`dotnet-gcdump`'s to show.
