# C# SDK/runtime distribution

An ordinary downstream product consumes one exact release pair: an
archive for its platform (linux-x64, [win-x64](#windows) or
[osx-arm64](#macos)) containing a local `Rusty.Engine` NuGet feed, its
matching runtime pack, and a pairing manifest. Every pair has a version derived from one Engine
commit, for example `0.1.0-dev.abc123def456`. The archive name, package
version, SDK-generated ABI metadata, and runtime manifest all name that same
revision. A published pair also carries a desktop runtime pack: the same host
built with the desktop shell and both UI engines (Servo and Chromium), for
window mode; Chromium's runtime is an optional archive beside it. Do not combine
artifacts from different pairs or add compatibility negotiation.

## Use a pair from a product

The `rusty` command owns installing, updating, inspecting and running a
product's pair; `rusty --help` and each command's `--help` are the reference.
Get it once, then refresh it the same way:

```bash
curl -fsSL https://raw.githubusercontent.com/FuzzySlipper/rusty-engine/main/scripts/install-rusty.sh | bash
```

On Windows, `scripts/install-rusty.ps1` does the same from PowerShell:

```powershell
irm https://raw.githubusercontent.com/FuzzySlipper/rusty-engine/main/scripts/install-rusty.ps1 | iex
```

The bootstrap downloads the newest pair, checks its SHA-256, puts that pair's
`rusty` in `~/.local/bin` (`--bin-dir`; `-BinDir` on Windows, which also adds
it to the user PATH), and installs the pair into the shared cache. It hashes
the archive once, before running that `rusty`, and hands the digest to
`rusty install --archive --verified-sha256` (a pair's `rusty` without that
option hashes the archive again itself). On Windows
the newest pair may not have its Windows archive yet (see
[Windows](#windows)); the script then says so. Service managers and Den brokers that start commands with their
own `PATH` may not include `~/.local/bin`; launch configurations use
`PATH="$HOME/.local/bin:$PATH" exec rusty dev --project …`.

A pair's `rusty` is newer than the one on `PATH` once `rusty update` moves the
pin past it. The older command still installs the pair and hands `rusty dev`
and `rusty build` over to the pair's own copy (below); its other commands are
its own, so `rusty update`, `install` and `status` print the bootstrap command
above to refresh it.

A product pins exactly one pair with one element in its `Directory.Build.props`.
The same file declares that pair's feed in the shared cache, and every project
references the package exactly (brackets; a bare version is a NuGet minimum and
can resolve a different dev pair from `~/.nuget/packages`):

```xml
<Project>
  <PropertyGroup>
    <RustyEnginePackageVersion>0.1.0-dev.abc123def456</RustyEnginePackageVersion>
    <RustyEngineCache Condition="'$(RustyEngineCache)' == '' and '$(XDG_CACHE_HOME)' != ''">$(XDG_CACHE_HOME)/rusty-engine</RustyEngineCache>
    <RustyEngineCache Condition="'$(RustyEngineCache)' == '' and '$(HOME)' != ''">$(HOME)/.cache/rusty-engine</RustyEngineCache>
    <RustyEngineCache Condition="'$(RustyEngineCache)' == ''">$(USERPROFILE)/.cache/rusty-engine</RustyEngineCache>
    <RestoreAdditionalProjectSources>$(RestoreAdditionalProjectSources);$(RustyEngineCache)/pairs/$(RustyEnginePackageVersion)/sdk-feed</RestoreAdditionalProjectSources>
  </PropertyGroup>
  <Target Name="RequireRustyEnginePair" BeforeTargets="Restore;_GenerateRestoreGraph" Condition="!Exists('$(RustyEngineCache)/pairs/$(RustyEnginePackageVersion)/sdk-feed')">
    <Error Text="Rusty Engine pair $(RustyEnginePackageVersion) is not installed: run `rusty install` in this repository." />
  </Target>
</Project>
```

```xml
<PackageReference Include="Rusty.Engine" Version="[$(RustyEnginePackageVersion)]" />
```

`rusty update` rewrites only the version element. `rusty status` reports a
product whose feed declaration or references are missing and prints the fix.

From the product repository:

```bash
rusty status
rusty install
rusty dev --project src/Game/Game.csproj
rusty update --check
rusty update
```

- `rusty install` downloads the pinned pair once into
  `~/.cache/rusty-engine/pairs/<version>` (`$XDG_CACHE_HOME/rusty-engine`
  when that is set), checking the archive's SHA-256 and the manifest's package identity.
  Every product shares the cache, and an installed pair needs no network.
  `--archive <pair.tar.gz>` installs an archive obtained another way; keep its
  `.sha256` beside it.
- Every restore, `rusty build` and plain `dotnet build`/`test`/`run` alike,
  resolves exactly the pin from the cached pair's `sdk-feed`; an uninstalled pin
  fails with "run `rusty install`".
- `rusty dev`, `rusty dev start` and `rusty build` are run by the pinned
  pair's own `runtime-pack/bin/rusty`, whichever `rusty` is on `PATH`: its
  supervisor matches its host, and its release and page assembly match its
  SDK and packs. It gets the arguments as given, and `--help` there is its
  own. An option an older pair does not have is refused by that pair's
  `rusty`, under a line naming the pair. `--runtime` and
  `--engine-source` keep the command with the `rusty` that was called.
- `rusty dev` sets `DOTNET_ROOT` from `dotnet` on `PATH` when it is unset.
  When the staged manifest's `renderer.output` is `window`
  (`RustyEngineProductRenderOutput`, or `rusty dev --output window`), the
  first run downloads the pair's desktop pack into `pairs/<version>/desktop-pack` and checks its SHA-256 and
  ABI identity. When the product's window UI is Chromium
  (`RustyEngineProductWindowUi`, or `--window-ui chromium`), that run also
  downloads and checks [Chromium's runtime](desktop-shell.md#running); no other
  product downloads it. `rusty build --release` fetches the same two.
  The first `rusty build --web` downloads the pair's web pack
  (`rusty-engine-web-pack-<version>.tar.xz`, one for every platform) into
  `pairs/<version>/web-pack` and checks its SHA-256
  ([a product's page](../web/README.md#a-products-page)).
  `rusty install` and `rusty update` fetch neither, so run the product in a
  window once before going offline.
- `rusty update` is the only thing that moves the pin. It installs the target
  pair (the newest, or `--to <version>`), rewrites the pin, and lists the
  release notes between the old pin and the new one. Commit the changed
  `Directory.Build.props`.
- `rusty status` shows the pin and its file, whether the pair is installed, the
  runtime pack and feed paths, the cached pairs, and missing or mismatched
  prerequisites (the .NET 10 SDK; `curl` and `tar` for installing). It exits 1
  when the product cannot run yet.

Normal downstream consumption needs neither an Engine checkout, Cargo, binding
generation, copied host/browser files, nor a source-development override.
Engine contributors select a runtime explicitly with `rusty dev --runtime
<runtime-pack>` or `--engine-source <checkout>`.

### What a machine needs

On Linux a pair needs glibc 2.43 or later (Ubuntu 26.04) and the ALSA library
(`libasound.so.2`, Ubuntu's `libasound2t64`), also for a silent game. A
product that opens a window needs `libudev.so.1`, `libfontconfig.so.1`,
`libstdc++.so.6` and `libz.so.1` too. The same holds for a player's machine,
since a [release](desktop-shell.md#shipping-a-product) carries the pair's
host. Ubuntu 26.04 is the oldest supported for now, and `pair.yml` names it as
the image it builds on. `rusty` itself starts from glibc 2.39 (Ubuntu 24.04),
so it can say what is missing: `rusty status` lists it, and `rusty dev` ends
with `RUSTY_DEV_HOST_LOAD` and the system loader's message.

## Verify a pair by hand

The CI consumer check exercises every published archive before publication,
and the host refuses a product built against another pair's ABI when it binds
(`CSHARP_PRODUCT_ABI_MISMATCH`). To check an extracted pair's full payload
yourself, run its bundled verifier:

```bash
./rusty-engine-csharp-pair-0.1.0-dev.abc123def456-linux-x64/verify-pair.sh \
  --directory ./rusty-engine-csharp-pair-0.1.0-dev.abc123def456-linux-x64
```

It checks all pair payload hashes, SDK nuspec/props identity, runtime manifest,
and the runtime host's `--identity` output. A `RUSTY_ENGINE_PAIR_*` error means
replace the entire pair with one unmodified matching release artifact.

## Find a published pair

CI publishes every pair as GitHub release `csharp-sdk-v<version>` with the
archive, the desktop pack
(`rusty-engine-desktop-pack-<version>-linux-x64.tar.xz`), Chromium's runtime
(`rusty-engine-chromium-<version>-linux-x64.tar.xz`), their checksums, and
a small `pair-release.json` that names the version, source revision, archive
URL and SHA-256, ABI identity, `desktopPack` and `chromium`. The packs' debug information
is in an optional archive, `symbols` there, that only profiling and native
debugging need ([unpacking it](runtime-profiling.md#optimized-linux-native-capture)). The newest published pair is GitHub's Latest release, so these two URLs are stable:

```text
https://github.com/FuzzySlipper/rusty-engine/releases/latest/download/pair-release.json
https://github.com/FuzzySlipper/rusty-engine/releases/download/csharp-sdk-v<version>/pair-release.json
```

### Windows

A pair can also carry win-x64 archives:
`rusty-engine-csharp-pair-<version>-win-x64.tar.gz` and
`rusty-engine-desktop-pack-<version>-win-x64.tar.xz`, with their checksums.
`pair-release.json` names them under `targets."win-x64"`. On Windows, `rusty
install`, `update`, `status` and `dev` use these archives. The win-x64 pair
holds the same SDK package as the Linux one and a runtime pack built at the
same source revision.

- **Where they are built:** in the pair workflow. Beside the Linux pair, the
  `pair-windows` job builds the win-x64 pair from the same SDK package
  (`scripts/build-windows-pair.sh`) on den-oldxps, a self-hosted Actions
  runner (`server-access`' `den-oldxps/README.md`), and checks it with the
  pair's bundled verifier. den-win11 stands in for it
  ([how pairs are published](#how-pairs-are-published)). The `pair` job then publishes both targets at
  once. A pair is published only when both build, so a Windows break fails
  `pair` on the commit that caused it, and publication waits while the
  machine is offline. Only a push to `main` and a manual dispatch reach the runner,
  never a pull request; a dispatch from another branch builds both targets
  and publishes nothing. GitHub refuses the workflow a release on a commit
  whose workflow files no branch head has: when `main`'s change during a
  build, `pair` passes without publishing and a newer `main` pair carries the
  revision, dispatched if none is waiting.
- **Which pairs:** a pair whose `pair-release.json` has no
  `targets."win-x64"` has no Windows archives.
- **Running the build there:** the runner needs the MSVC build tools, Git
  Bash, Rust, .NET, Node and pnpm, cmake and ninja, and Python 3.
- **DLSS:** with `--dlss <C:/path>`, the win-x64 runtime and desktop packs are
  built with NVIDIA DLSS from the DLSS SDK at that path on the build machine
  ([DLSS](renderer-settings.md#dlss)); the pair workflow passes the
  one in the runner's home. The SDK is not redistributable and never leaves our
  machines: the packs
  carry only NVIDIA's signed library and its licence text. Linux pairs have
  no DLSS.

### macOS

macOS builds are off by default and made on request. A pair that has one
also carries an osx-arm64 archive,
`rusty-engine-csharp-pair-<version>-osx-arm64.tar.gz`, its desktop pack and
Chromium archives and its symbols archive, each with its checksum. On an Apple Silicon Mac, `install-rusty.sh`
and `rusty install`, `update`, `status`, `dev` and `build --release` use it.

- **Window output with Chromium only:** the macOS desktop pack has no
  Servo, so a product with `RenderOutput=window` runs and releases there
  with `RustyEngineProductWindowUi=chromium`. A Servo product's host
  refuses to start there ([desktop shell](desktop-shell.md#platforms)). Ray-traced lighting
  settings refuse on Metal.
- **Built on request:** nothing waits on macOS. Dispatching the `pair-macos`
  workflow with a published pair's version builds its revision on GitHub's
  `macos-15` runner from the SDK package in the release's Linux pair
  (`scripts/build-macos-pair.sh`, with GNU coreutils, tar, findutils and sed
  first on `PATH`), checks it with the pair's bundled verifier, and adds the
  archives to the release, in 15–45 minutes once GitHub has a free Mac
  runner, which can take hours. `pair-release.json`
  does not change: tools find a target's archive by its name.
- **Most pairs lack osx-arm64.** On a Mac, `install-rusty.sh`, `rusty
  install` and `rusty update` to such a pair say so and install nothing; name
  a pair that has it with `--version`. To build every pair again, see
  [verification](verification.md#macos-pair).
- **Signed ad hoc, not notarized:** binaries are stripped, their `.dSYM`s go
  to the symbols archive, and each is signed ad hoc, as arm64 macOS requires
  to run it at all. There is no Apple Developer ID, so a release downloaded in
  a browser is quarantined and Gatekeeper refuses its first launch. To run it
  anyway, open System Settings → Privacy & Security and choose "Open Anyway",
  or clear the quarantine: `xattr -dr com.apple.quarantine <release-dir>`.
  `curl`, `rusty` and CI downloads are not quarantined.

Latest only makes an update available. A product keeps its explicit pin until
someone runs `rusty update`. To use another copy of this releases layout,
bootstrap with `install-rusty.sh --releases <url>` (`-Releases` on Windows):
it records the mirror in the cache's `config.json` (`{"releases": "<url>"}`),
which the CLI reads.

## What changed in a pair

Each release also carries release information, linked from
`pair-release.json` under `releaseInfo`:

- `release-notes.md`, which is also the release description. It names this pair
  and the previous published pair, gathers the authored migration notes, and
  summarizes the API changes.
- `api-diff.diff`: the public `Rusty.Engine` surface against the previous pair.
  It is absent when the surface did not change or there is no previous pair.
- `api-surface.txt`: this pair's full public surface.

The notes cover one step. `rusty update` follows `releaseInfo.previous` back to
the pinned version and lists each release's notes; a pair published without
release information ends the chain with a source comparison link. The
API diff shows signatures only. The authored notes carry behaviour, lifecycle
and default changes.

**Writing a note (Engine contributors).** End the commit message with a line
that begins with `Migration:`; everything after that is the note, on the same
line or below it. A note that says only "none" is left out. The next pair
includes the note of every commit since the previous pair, oldest first, under
the commit's subject. Say what product code changes, with before/after code
where it helps. Name the affected downstream products when you know them. List
new public types of `Rusty.Engine`, and new members that a product's own static
helper may hide: a product may have one of the same name. Say so, too, where a
fix works only once a product calls something new. Commit with `-m` or `-F`,
not an editor, if the note has lines starting with `#`: an editor's default
cleanup strips them.

To compare any two pairs locally:

```bash
./scripts/build-csharp-release-info.sh --pair new.tar.gz --previous old.tar.gz --output /tmp/release-info
```

## How pairs are published

The `pair` workflow (`.github/workflows/pair.yml`) owns publication. For each
`main` push that changes Rust, C#, the browser shell, fixtures, or the pair
scripts, its `sdk-feed` job packs the SDK, and the other jobs start from that
package. `pair-linux` builds the pair with
`scripts/build-csharp-release-pair.sh`, exercises that archive with
`scripts/test-csharp-release-pair.sh`, builds the
desktop pack with `scripts/build-desktop-runtime-pack-archive.sh` and checks
that its ABI matches the pair's, and builds release information against the
current Latest pair. `pair-web` builds the web pack with
`scripts/build-web-pack-archive.sh`, and `web-page` checks it with
`scripts/test-web-pack.sh`, which installs the Linux pair, builds the
Gameplay Time fixture's page with `rusty build --web` and opens it in headless
Chromium. `verify-web` lints and tests the `web/` workspace
(`scripts/verify-web.sh`), and `verify-desktop` the desktop window's UI code
(`scripts/verify-desktop.sh`). When all of them passed, `pair` publishes the
same archives with `scripts/publish-csharp-release-pair.sh`, the web pack as
`web` in `pair-release.json`.

The builders also leave `pair-manifest.json` and `runtime-manifest.json`
beside their respective archives, so CI compares the ABI without decompressing
the archives again. The consumer exercise still verifies and runs the exact
pair archive that is published. The desktop archive uses xz's fast preset 1;
its format and installation path are unchanged. Build logs time native compilation, browser
bundling, staging, inventory generation and compression separately.

The repository variable `LINUX_PAIR_RUNNER` names the machine for the SDK
package, `pair-linux` and `verify-desktop`. gpu-lab is a self-hosted runner for
them that keeps its builds warm (`server-access`' `gpu-lab/engine-runner`). When
it is off or busy, delete the variable, and the next release builds on GitHub's
image; cancel a run that already waits for it:

```bash
gh variable set LINUX_PAIR_RUNNER --body '["self-hosted", "linux", "gpu-lab"]'
gh variable delete LINUX_PAIR_RUNNER
```

The repository variable `WINDOWS_PAIR_RUNNER` names the machine for
`pair-windows`: den-oldxps, which leaves den-win11's RTX 3080 to those who need
it. When den-oldxps is off, delete the variable, and the next release builds on
den-win11, which keeps its runner; cancel a run that already waits:

```bash
gh variable set WINDOWS_PAIR_RUNNER --body '["self-hosted", "windows", "den-oldxps"]'
gh variable delete WINDOWS_PAIR_RUNNER
```

The Windows build takes its turn on its machine, where others time their work. It
books a place on the Resources board (den-services `docs/resources-operations.md`)
and starts when the running job has ended, before the jobs that wait there. After
a Windows build one of those goes first, so two builds never follow each other
while someone waits. It waits at most 30 minutes and then starts beside whatever
runs.

- **What to expect:** a release takes about 15 to 30 minutes, the more
  crates changed the longer, and up to 30 more when den-oldxps is in use. On
  den-win11 the same build takes about half as long. One release at a time is
  under way; pushes meanwhile go out together in the next one.
- **A release at once:** start an urgent one, which builds for Windows without
  waiting and disturbs what is being timed there. It takes the place of the
  release that is next in line. A release that still waits for its turn holds it
  up, so cancel that one; its commits are in the urgent one.

  ```bash
  gh workflow run pair.yml --ref main -f urgent=true
  gh run list --workflow pair.yml --status in_progress
  gh run cancel <run-id>
  ```

On GitHub's image, sccache spares unchanged Rust library compilation across
fresh checkouts; final binary and test-host linking still runs. The pinned cbindgen
tool lives under `${XDG_CACHE_HOME:-$HOME/.cache}/rusty-engine/tools`, outside
the disposable Cargo target directory, and CI caches it by version and platform.

Documentation-only changes do not produce a pair. Run the workflow by hand
(`gh workflow run pair.yml`) to retry a failed publication.

- A revision that already has a published release is skipped; its bytes never
  change.
- Assets are uploaded to a draft, then one edit publishes the release and moves
  Latest. A failed build, consumer check or upload leaves Latest where it was.
- Latest only moves forward: a late publication of an older revision stays
  available by tag without replacing a newer pair.

Contributors do not publish pairs by hand. To inspect a pair locally, build one
from a clean checkout into a new directory and exercise it:

```bash
./scripts/build-csharp-release-pair.sh --output /tmp/rusty-engine-release
./scripts/test-csharp-release-pair.sh /tmp/rusty-engine-release/*.tar.gz
```

Ordinary C# CI exercises the generated SDK/CoreCLR path. When NativeAOT
fidelity needs verification, run `./scripts/verify-csharp.sh --aot` or dispatch
the C# workflow with its `nativeaot` input, or pass `--aot` to
`test-csharp-release-pair.sh`.
