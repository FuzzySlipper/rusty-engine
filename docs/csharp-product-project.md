# C# product project, build and staging

The ordinary product project: package reference, product facts, bundled files, staging, the NativeAOT check and the host exercise contract. Run the product with `rusty dev`; see the [C# SDK guide](csharp-sdk.md).

## Build a product through the packaged surface

`Rusty.Engine` is one immutable NuGet package containing the public C# service
surface, managed helpers, generated contracts, and the product generator. An
ordinary Product repository pins one pair in its `Directory.Build.props`, which
also declares that pair's feed (see [distribution](csharp-distribution.md#use-a-pair-from-a-product)),
and references only the package, exactly:

```xml
<ItemGroup>
  <PackageReference Include="Rusty.Engine" Version="[$(RustyEnginePackageVersion)]" />
</ItemGroup>
```

The ordinary product project also declares the concrete product and its bundle
facts. A product has a shape like:

```xml
<PropertyGroup>
  <RustyEngineProductEntryType>Example.Game.ExampleProduct</RustyEngineProductEntryType>
  <RustyEngineProductId>example.game</RustyEngineProductId>
  <RustyEngineProductTitle>Example Game</RustyEngineProductTitle>
  <RustyEngineProductUiRoot>$(MSBuildProjectDirectory)/../../ui</RustyEngineProductUiRoot>
  <RustyEngineProductContentRoot>$(MSBuildProjectDirectory)/../../content</RustyEngineProductContentRoot>
  <RustyEngineProductFixedStepHz>60</RustyEngineProductFixedStepHz>
  <RustyEngineProductFixedStepMaxCatchUpSteps>4</RustyEngineProductFixedStepMaxCatchUpSteps>
</PropertyGroup>
```

Every product runs on the Engine's fixed-step clock; the two `FixedStep`
properties default to 60 Hz and 4 catch-up steps. A turn-based game holds and
advances that clock with [gameplay time](csharp-lifecycle.md#gameplay-time).

Input intents and mappings are `RustyEngineProductInputIntent` and
`RustyEngineProductInputMapping` items. An optional UI-projection identity is
the `RustyEngineProductUiProjectionStream` and
`RustyEngineProductUiProjectionContract` pair of properties; the SDK
[builds the value and reads intents back](csharp-helpers.md#ui-values-and-intents). A
`UiProjection` names only its stream and value: the Engine numbers each change
it publishes on a stream, and an unchanged value is not sent again. Declaring
`RustyEngineProductEntryType` makes that project the product root: the SDK's
generator adds its bind export and debug catalog to the project's own
compilation, and the project builds as a CoreCLR component (runtimeconfig and
dependencies beside the assembly). There is no second generated project. A
Product must not check in a `NativeProduct` bridge, generated bindings,
exports, or service-table code.

Product code implements `IEngineProduct`, accepts `ProductCreateContext`, and
keeps `IEngineContext` or the named services it needs. Exactly one concrete
`RustyEngineProductEntryType` is declared. The generator supplies both CoreCLR
and NativeAOT bind export without assembly scanning or product-side
registration infrastructure. The export is safe C#; the interop, service
implementations and product lifetime are compiled into `Rusty.Engine`, so a
product project needs no `AllowUnsafeBlocks`.

### Diagnosing native service refusals

Catch `EngineCallException` at the product boundary and inspect `Service`,
`Operation`, and `Diagnostics.Span`. Every refusal names its reason there; tell
refusals apart by the diagnostic's `Code`, since `Status` says only that the call
was refused. The message includes each returned Engine code and explanation. Generated wrappers copy the native diagnostics
into managed values before throwing, so the exception holds no native memory.
For example, an unadmitted audio clip reports
`CSHARP_AUDIO_CLIP_HANDLE`, and a stale sprite atlas reports
`CSHARP_SPRITE_ATLAS_HANDLE`. An exception escaping a product callback is
reported to runtime diagnostics with its complete text and managed stack trace,
and the host prints one line to stderr naming the callback, the exception type,
its message and the first product stack frame:

```text
rusty: product update faulted: CSHARP_PRODUCT_CALL: Spatial.ProposeCharacterStep returned status 0: EngineCallException: Rusty Engine Spatial.ProposeCharacterStep returned status 0. … (at Game.Movement.Step(…) in …/Movement.cs:line 42)
```

Pass `--diagnostics-log <file>` to `rusty dev` for the full record. An exception
thrown by the product's `Dispose` is printed the same way
(`rusty: product Dispose threw …`).

A refusal is operation-local: the refused operation leaves Engine state as it
was, and its exception is the only consequence. A product that catches
`EngineCallException` may continue the callback, and its other output is
published normally. An exception that escapes the callback does not undo what
the callback already did: that output is published too, and the runtime faults
the lifecycle. Simulation stops with the product loaded so you can inspect it;
resume (for example through `playtest` or the live-debug lifecycle route)
continues the same product, and restart resets it. The process is not replaced.
The
[caught-refusal fixture](../fixtures/csharp-caught-refusals/CaughtRefusalChecks.cs)
catches Graphics, Audio, CameraView, Dynamics and UI refusals, then performs
ordinary work in the same callback. Resource release still uses the exact
owning service.

### Runtime input remapping

Keyboard mappings use `key-a`–`key-z`, `digit-0`–`digit-9`, `space`, `enter`,
`escape`, `backspace`, `tab`, `caps-lock`, `f1` through `f12`, `arrow-up`,
`arrow-down`, `arrow-left`, `arrow-right`, the
`shift-left/right`, `control-left/right`, `alt-left/right` pairs, `insert`,
`delete`, `home`, `end`, `page-up`, `page-down`, the punctuation keys by their
place on a US keyboard (`backquote`, `minus`, `equal`, `bracket-left/right`,
`backslash`, `intl-backslash`, `semicolon`, `quote`, `comma`, `period`,
`slash`), and the number pad (`numpad-0`–`numpad-9`, `numpad-add`,
`numpad-subtract`, `numpad-multiply`, `numpad-divide`, `numpad-decimal`,
`numpad-enter`). C# has the same names, such as `KeyboardControl.ArrowUp`,
`KeyboardControl.BracketLeft` and `KeyboardControl.Numpad7`. The mouse has
`primary`, `secondary`, `middle` and its side buttons `back` and `forward`.
What a browser does with Backspace, Tab, the page and function keys is
suppressed during gameplay; text
entry and interface focus keep their normal Engine-owned input handling.
The manifest name for Enter is `enter`, not `key-enter`; arrow names use
`arrow-`, not `key-`. Arrow keys use the same Engine input path as other
keys.

Use `context.Engine.Input.ReplacePhysicalMappings(mappings)` to replace the
whole physical mapping set during product creation, Start, Pause, Resume,
Restart, or an admitted Update callback. The mappings are
`ProductInputMapping` values and must target the product's declared semantic
intents; remapping does not add intents
or change their value kinds or payload contracts. An empty set disables
physical mappings while leaving direct intents available.

`Staged` means the replacement takes effect when the callback finishes, even if
it then throws. The last valid replacement in that callback wins.
`InvalidMappings` leaves the current mapping set and any earlier valid
replacement unchanged. `Unavailable` reports a call
outside those supported callbacks (such as Attach, Shutdown, debug
or paused intents). Duplicate mapping IDs, unknown intents, incompatible value kinds,
and unsupported controls are invalid. Distinct mapping IDs may deliberately share a physical trigger.

At runtime, a successful replacement uses the lifecycle transition or advances
the input control revision and clears held and pending input through the
input lane. During creation it instead selects the initial map before the
lane admits input. Old bindings stop firing, and queued events from the
previous binding cannot trigger stale actions. Products receive the normal
clear fact and must release their derived held state. Focus and text-entry
suppression continue through the same lane. A mapping replacement, pause,
resume, or control replace/release keeps the renderer and its retained world:
only the input, UI and feedback binding moves, and each UI stream's latest
projection is republished under it.
`ProductCreateContext.Input` remains the initial composition snapshot; products
own their chosen settings, UI and persistence.

### Gameplay cursor mode

Keyboard-driven products without mouselook can opt into a free cursor:

```xml
<RustyEngineProductInputCursorMode>unlocked</RustyEngineProductInputCursorMode>
```

The default is `pointer-lock`, for FPS-style mouselook. The click that takes
the lock only takes it: the product sees neither its press nor its release, so
clicking into the game does not fire or use anything. In `unlocked` mode,
clicking the world view focuses gameplay keyboard input without requesting
pointer lock; pointer movement does not supply camera-look deltas. Marked DOM
controls remain usable, and Engine input still owns focus loss, clearing, and
rebinding. The setting is available as `context.Input.CursorMode` and is
carried in `product.json`. Invalid values reject staging.

`confined` keeps a visible cursor inside the game view, for edge scrolling,
cursor picking and top-down play. The first click confines it (and, like the
click that takes a lock, is not delivered); Escape, focus loss and interface
mode release it. Pointer input carries positions as in `unlocked`, never look
deltas. The Engine picks how, once per capture:

- The desktop window confines the real cursor to the window. Nothing is
  added to its latency and DOM UI under it behaves normally.
- A browser cannot confine a cursor, so it locks the pointer and draws one
  (`[data-rusty-application-cursor]`, which product CSS may restyle) that
  the lock's movement moves, clamped to the canvas, starting where the click
  was. It lags the real cursor by the page's compositing, and DOM UI under
  it gets no hover or click while it is shown: put menus in interface mode,
  which releases it. The desktop window uses this too where the platform has
  no confining grab (macOS).

A mouselook product can still offer a free-cursor screen (a map, a strategy
view): its UI calls `context.ui.setCursorMode('unlocked')` (or `'confined'`),
which releases pointer lock and keeps clicks from taking it again, and
`context.ui.setCursorMode('pointer-lock')` to return. A held pointer moves
straight to the new mode. `context.ui.cursorMode()` reads the current mode.

Whenever the pointer is not locked for look, pointer input carries the cursor
position on the Engine canvas, normalized and bottom-left based like a camera
viewport: `PointerButton` events in `unlocked` and `confined` mode have
`HasPosition` set with the position in `X`/`Y`, and cursor movement arrives as
`PointerPosition` events.
A click with the pointer locked for look has no position. Pass the position to
`CameraQueries.Ray` (with the canvas aspect from `CameraView.ReadSurface`) to
turn a click into a world ray.

### Default lighting

The Engine renderer lights the world and the viewmodel with neutral default
light rigs. A product can disable either rig independently through ordinary
build properties; retained lights created through `Graphics` are unaffected.

```xml
<PropertyGroup>
  <RustyEngineProductDefaultWorldLights>disabled</RustyEngineProductDefaultWorldLights>
  <RustyEngineProductDefaultViewmodelLights>neutral</RustyEngineProductDefaultViewmodelLights>
</PropertyGroup>
```

Each value is `neutral` or `disabled`. These are host defaults, not product
lights: disabling the world rig does not change the viewmodel setting or remove
product-owned point, directional, or spot lights. Invalid values reject staging.

### Output

The runtime draws the world and plays its audio itself. Two build properties
select where, and are carried in `product.json` as `renderer.output` and
`audio.output`:

```xml
<PropertyGroup>
  <RustyEngineProductRenderOutput>window</RustyEngineProductRenderOutput>
  <RustyEngineProductAudioOutput>device-required</RustyEngineProductAudioOutput>
</PropertyGroup>
```

`RustyEngineProductRenderOutput` is `stream` (the default: frames streamed to
the browser shell page) or `window` (a native [desktop window](desktop-shell.md)).
`RustyEngineProductAudioOutput` is `stream` (the default with `stream`
output: the pages watching the frames play the sound), `device-optional` (the
default with `window` output: the runtime's audio device plays it, and a
machine without one runs silent) or `device-required` (the load fails without
a device). `stream` needs `stream` output. `rusty dev --output` and `--audio-output` set them for one launch.
Invalid values reject staging.

`RustyEngineProductRecordedSessions`, such as `5`, keeps the last play
sessions recorded for a replay
([a game that leaves recording on](replay.md#a-game-that-leaves-recording-on)).

## Read bundled product files

Set `RustyEngineProductContentRoot` to the authored or build-generated content
directory. Generate build-time files before `StageRustyEngineCoreClrProduct`
runs. The SDK stages that tree under the Product bundle's `content/`; the host
resolves the manifest location and supplies `ProductCreateContext.Content`.
Game code does not need executable-relative paths, working directories or URLs.

```csharp
ProductContent content = context.Content;
var rules = JsonSerializer.Deserialize<CombatRules>(
    content.ReadBytes("rules/combat.json").Span);

foreach (ProductContentFile file in content.ReadDirectory("rules/enemies"))
{
    // RelativePath is content-root-relative; Name is the final filename.
    // Deserialize with the product's own types/options or source-gen context.
    var enemy = JsonSerializer.Deserialize<EnemyDefinition>(file.Bytes.Span);
    enemies.Add(enemy.Id, enemy);
}
```

`ReadFile` returns path and bytes; `TryReadFile` handles optional files without
an exception. `ReadBytes` returns admitted memory and `ReadText` decodes UTF-8
(including an optional UTF-8 BOM). Required reads throw `FileNotFoundException`
with the missing logical path. Names are case-sensitive and use `/` separators.

`ReadDirectory` returns an array sorted by full relative path using ordinal
comparison. It reads immediate children by default; pass `recursive: true`
for descendants. `""` selects the root; a trailing slash is optional. An absent
or empty directory returns an empty array. Files such as `_index.json` have no
special Engine meaning: a product may find that conventional filename, read
authored ordering/IDs and build its own dictionary without embedding each
definition's filename in code. Do not depend on an index occupying element zero.

Staging also writes Engine-owned `.rusty-content.json` beside the content:
every staged file's path, length, write time and SHA-256, bundle members
included. The content is the files it lists, and each file's identity is the
SHA-256 it states; the running product hashes no content body. A restage
hashes a file again unless its length and write time both equal its entry's,
in parallel for the rest. Do not author that file. A loose content directory
without one was never staged and refuses at launch with
`CSHARP_CONTENT_UNSTAGED`; run `rusty dev` or build the product and launch
the staged Product. A listed file missing at launch stops it, naming the file.

`Files` exposes the whole snapshot as UTF-8 `Path` and `Bytes` pairs. Content
is an eagerly admitted memory snapshot, held once: `Bytes` reads the Engine's
own copy in place, which stays until the product is gone, so do not keep it
past `Dispose`. In a release a file stored raw in `product.rpak` is read from
the container's map and takes no heap. These helpers add no filesystem reads,
streaming, parsing framework or writable store. Treat retained path/payload
memory as read-only. A loose content edit
under `rusty dev` replaces the runtime to supply a new snapshot, unless the
product declared the file live (below); bundle content (below) reloads without
one.

### Live loose content

A product declares the loose content it reloads in place under `rusty dev`,
as files or directories relative to the content root:

```xml
<ItemGroup>
  <RustyEngineLiveContent Include="tuning" />
  <RustyEngineLiveContent Include="rules/arms.json" />
</ItemGroup>
```

Staging writes the list into `product.json` as `content.live`, which
`rusty dev` reads. An edit to a declared file restages that file and
re-admits it in the running product: `ProductContent` reads the new bytes from then on (earlier reads keep
theirs), and the next `Update` lists it in `ProductUpdate.ContentChanges` as a
`ContentChange` with its path and new length. The restage states its new
SHA-256 and the running product hashes nothing. The owner of that file reads it again and
applies it (Read, Decide, Apply, Publish). Held time, the camera, the runtime
binding and the step count are untouched. A product whose time is held, by
`GameplayTime` or by `engine.time.mode manual`, gets the change in an `Update`
that admits no step. Deleting a declared file, and editing undeclared loose
content, restage the whole Product. `fixtures/csharp-live-tuning`
is the example.

### Content source

In a `rusty dev` session a product, or a developer tool through live debug,
can read its source content and save edits into it. `rusty dev` staging names
the source content root in the staged `product.json`
(`development.contentSource`); no other staging does, so in packaged, AOT,
`rusty build` and direct launches every call refuses with
`CONTENT_SOURCE_UNAVAILABLE`.

```csharp
ContentSourceDocument read = engine.ContentSource.ReadDocument("tuning/marker.json");
engine.ContentSource.Edit(read,
    ContentSourceEdit.Replace("/marker/size", JsonValue.Create(1.25f)),
    ContentSourceEdit.Add("/marker/tags/-", JsonValue.Create("tuned")));
```

Paths are content-root-relative. `Read` returns the source bytes;
`ReadDocument` adds their SHA-256. `Edit` takes the SHA-256 of what was read
and JSON pointer edits: replace a value, add an object member or array element
(`-` appends), or remove one. The Engine changes only the text of the edited
values and keeps every other byte: key order, indentation, number spelling and
untouched lines, so saving one slider is a one-line diff. New values are
written compactly. It writes the staged copy and then the source file, each
atomically (a temporary file, then a rename), and reports the write in the
runtime diagnostics (`CONTENT_SOURCE_WRITTEN`). Because the staged copy
already holds the new bytes, `rusty dev` neither restages nor reloads for the
write, and the session keeps running; the product applies the value itself.

Refusals: `CONTENT_SOURCE_STALE` (the file changed since it was read),
`CONTENT_SOURCE_MISSING`, `CONTENT_SOURCE_NOT_JSON` (not JSON text, so no
pointer edit), `CONTENT_SOURCE_POINTER` (a pointer names no value),
`CONTENT_SOURCE_EDITS` (malformed edits) and `CONTENT_SOURCE_WRITE`.

The same service is two Engine live-debug commands, for pages, agents and
crew-services:

- `engine.content.source.read <path>` answers
  `{"path","sha256","text"}`, with the SHA-256 as hex.
- `engine.content.source.edit <path> <sha256> <edits>` takes the rest of the
  line as a JSON array of RFC 6902 `replace`, `add` and `remove` operations
  (`{"op":"replace","path":"/marker/size","value":1.25}`) and answers
  `{"path","sha256"}`.

### Independently loaded content bundles

Declare groups beneath `RustyEngineProductContentRoot` in the ordinary product
project; omit `Root` when it equals the bundle ID:

```xml
<ItemGroup>
  <RustyEngineContentBundle Include="procgen" />
  <RustyEngineContentBundle Include="ui-art" Root="media/ui" />
</ItemGroup>
```

SDK staging recursively inventories each declared directory, recording file
names, lengths and SHA-256 identities in Engine-owned `.rusty-bundles.json`.
Do not author that file. Restaging regenerates it after edits, additions or
removals; JSON and asset bytes retain their formats. A root is a directory
relative to the content root, and an ID may be declared once.

#### Leaving authoring files out of a bundle

A bundle that keeps what made it but never runs (rig workspaces, source
paintings, tool output) names those files in a `.rusty-exclude` file in its
root:

```text
# authoring sources
source/**
**/Thumbs.db
```

Staging does not copy them, so they are not in `.rusty-bundles.json` or the
bundle's identity; `rusty dev` neither restages nor reloads when they are
edited, added or removed; and `rusty pack-content` (and
`ProductContentBundle.PackContainer`) applies the `.rusty-exclude` of the
directory it packs, so a module's container has its staged bundle's identity.
`.rusty-exclude` itself is always left out. Editing it restages the bundle.

The rule, for a product that lists the same files itself:

- Only the bundle root's `.rusty-exclude` is read. It is UTF-8, one pattern
  per line; each line is trimmed of surrounding whitespace, and blank lines
  and lines starting with `#` are skipped.
- A pattern matches a file's path relative to the bundle root, with `/`
  separators, and is anchored at the root. Split on `/`, a `**` segment
  matches zero or more whole path segments; any other segment matches exactly
  one, where `*` matches any run of characters (possibly none) and every other
  character matches itself, compared ordinally on every OS. There is no `?`,
  `[...]` or negation. A file is left out when any pattern matches it.
- A bundle's identity (`ProductContentBundle.Identity`, and `identity` from
  `rusty inspect-content`) is SHA-256 over the files that remain, in order of
  their UTF-8 relative paths compared bytewise: for each, its UTF-8 path, one
  zero byte, and the 32 bytes of the SHA-256 of its contents.

```csharp
ReadOnlyMemory<ContentBundleInfo> available = context.Content.ListBundles(); // metadata only
using ProductContentBundle bundle = context.Content.OpenBundle("procgen");
foreach (ContentReferenceInfo entry in bundle.Entries.Span) { /* metadata only */ }
var index = bundle.ReadText("_index.json");
ProductContentFile[] definitions = bundle.ReadDirectory("rooms", recursive: true);
// Native content consumers can avoid a managed byte copy:
using ContentReference source = bundle.OpenReference("rooms/entrance.json");
```

Declared bundle files are excluded from the `ProductContent.Files` snapshot
and its named reads. Discovery
reads only the inventory, and so does opening a bundle: each file is read
when used, and the bundle keeps no copy of it, so an open costs its inventory
and not its bodies. The inventory's SHA-256 is each
file's identity and is not recomputed. A file missing since staging throws
`EngineCallException` (`PRODUCT_SOURCE_MISSING`) when read; reopen the bundle
after restaging. `Entries` exposes copied metadata; `ReadFile`, `ReadBytes`,
`ReadText` and `ReadDirectory` copy the requested bodies. A read borrows the Rust
source for the call and copies it once into managed storage, with no
intermediate chunk buffers; the managed copy is the only one left after the
call. A `ContentReference` holds its file's bytes until it is disposed, and a
resource made from it (a texture, mesh, clip or UI image) holds them until the
resource is released; reading the same file again reads it again. Bundle/file inventories already arrive in Engine UTF-8 path
order; helpers do not sort them again or list every bundle before an open.
Directory semantics
match ProductContent, with **bundle-relative** paths; bundle ordering follows UTF-8 path order.
Each open has independent ownership; a second open is not a global cached mount.
A product's tests open the same bundles under `EngineTestHost` when they
supply the staged inventory with the files ([test](csharp-sdk.md#test)).

Disposing a bundle releases its collection ownership and prevents further
helper reads. Previously returned managed bytes remain valid. An independently
opened `ContentReference`, admitted authored catalog, or created Engine resource
has its own lifetime and must be disposed separately; bundle closure does not
cascade-delete resources or invalidate consumers. Retained reference identity
uses the original content-root-relative path and hash; `ResolveReference` can
resolve it while its owning bundle is open. Cross-bundle dependencies are
explicit product composition: open the required bundles and pass their content
references to the typed services. A reference also retains its source
collection's immutable dependency context: GLB companion images/buffers resolve
relative to that GLB inside the same bundle. A companion URI is looked up as
written, after percent-decoding and with its `.` and `..` segments resolved,
among that bundle's content files and no others. A missing image, including
one above the content root, draws the renderer's white fallback, with one
`CSHARP_ANIMATION_GLB_MISSING_IMAGE` warning per GLB naming each missing
image. So does an image with no `mimeType` and no `.png`, `.jpg` or `.jpeg`
extension, whose kind nothing declares, with one
`CSHARP_ANIMATION_GLB_IMAGE_KIND` warning. A missing buffer refuses with
`CSHARP_ANIMATION_GLB_CLOSURE`. A buffer file longer than its declared
`byteLength` is packed as it is. One shorter reads zeros for the rest, with one
`CSHARP_ANIMATION_GLB_SHORT_BUFFER` warning naming the buffer and both lengths.
Opening
an unrelated bundle cannot change resolution. After admission, the Engine resource retains its own payload
and does not need the source reference or bundle. Appearance keeps imported
results for the current service lifetime so repeated opens of the same admitted
source avoid decoding, packing and hashing again. Reuse checks immutable buffer
identity, including each GLB dependency. A newly admitted source snapshot is
imported afresh; service reload discards these derived results. Resource handles
still acquire and release their own per-open ownership.

### Content containers installed beside the product

Content that ships on its own (a ruleset, an asset set or a campaign, each
installed or replaced independently of the product) is a content container:
the [release container](#release-container) format holding just one
directory's files, with no manifest, UI or code. Pack one with:

```bash
rusty pack-content modules/srd-ruleset --output library/srd-ruleset.rpak --compress
```

A product or its tool packs the same container in process, with no `rusty` to
find:

```csharp
ProductContentBundle.PackContainer(engine.Content, "modules/srd-ruleset", "library/srd-ruleset.rpak", compress: true);
```

Every file keeps its directory-relative path, length and SHA-256, except the
files the directory's [`.rusty-exclude`](#leaving-authoring-files-out-of-a-bundle)
leaves out; `--compress`
(`compress`) works as for `--pack`. An output inside the directory throws
`EngineCallException` with `PRODUCT_PACK_OVERLAP`. The file appears by rename once complete, so replace an
installed container by packing or copying a new file and renaming it into
place, never by rewriting it while a product has it open.

A running product opens a container it located, at any filesystem path it
chose (a module library, a download location), as an ordinary bundle. A
relative path names a container installed beside the product, the same way
under `rusty dev` and in a release:

- in a release (`--product <release>/product.rpak`), it resolves in the
  directory that holds `product.rpak`;
- under `rusty dev`, it resolves in `RustyEngineProductInstalledContent`, the
  project directory unless the project sets another (relative to the project):

```xml
<RustyEngineProductInstalledContent>local</RustyEngineProductInstalledContent>
```

The staged product under `obj/` is never that directory. A tool's
`EngineTestHost` has no product, so its relative paths resolve in the process
working directory. A missing container throws `PRODUCT_SOURCE_IO`, and its
message names the absolute path that was looked at, which a product can show
the player. `PackContainer` paths are used as given.

```csharp
using ProductContentBundle data = context.Content.OpenContainer("game-data.rpak");
```

```csharp
using ProductContentBundle module = context.Content.OpenContainer(path);
ContentSha256 identity = module.Identity;
var manifest = module.ReadText("module.json"); // the product's own format
using ContentReference wall = module.OpenReference("walls/stone.png");
```

Everything in the bundle section above applies: bundle-relative paths, reads,
`OpenReference`, the typed content consumers, GLB dependencies resolved inside
the same container, and references that outlive the bundle. Opening maps the
file and checks its header and inventory, so opening every installed container
to read its manifest and its `Entries` is cheap. A file stored raw is served
from the map, which the container, its references and resources made from
them share without a heap copy; a compressed file is decompressed on each
read, and the decompressed bytes go with the reference or resource that holds
them. Nothing read is kept for the open container itself, so a product can keep
a large container open for the whole session and hold only what it is using. `Identity`, also on build
bundles, is the SHA-256 over each file's path and SHA-256 in path order: it
follows the files, not how they are stored. It is built from the inventory,
reading no file, the first time a product asks for it. A missing file, a truncated one or
an inventory that cannot be read throws `EngineCallException` with
`PRODUCT_SOURCE_IO`, `PRODUCT_CONTAINER_TRUNCATED` or
`PRODUCT_CONTAINER_CORRUPT`, naming the file; the magic is not read. A compressed file that no longer
decompresses is found when it is read: that read (`ReadFile`, `OpenReference`,
`ResolveReference`, or a GLB dependency) throws `EngineCallException` with
`PRODUCT_CONTAINER_CORRUPT`, naming the container and the file. Opening works the same whether
the product itself runs loose under `rusty dev` or from a release container.

What a module is, its ID, version and requirements, which containers to open
and in what order are the product's: the Engine knows only containers and their
identities. A product's own tool packs and opens containers the same way, through
`ProductContentBundle.PackContainer` and `OpenContainer(host.Engine.Content, …)` inside an
`EngineTestHost` call (see [tools](csharp-sdk.md#tools)).

### Reading a container without the Engine

A tool or build step with no Engine host reads a container through the
`rusty` CLI:

```bash
rusty inspect-content library/srd-ruleset.rpak
rusty unpack-content library/srd-ruleset.rpak --output build/modules/srd-ruleset
```

`inspect-content` reads only the header and inventory and prints one JSON
object, `{"path", "identity", "entries": [{"path", "byteLength", "sha256"}]}`,
whose `identity` is `Identity` as 64 hex digits. `unpack-content` writes
every file, uncompressed, at its relative path in a new directory, which
`pack-content` packs back into a container of the same identity. The
directory appears by rename once complete; an existing directory is refused
with `PRODUCT_UNPACK_EXISTS`, and an entry whose path is not relative and
normalized with `PRODUCT_SOURCE_PATH`. A build that ships loose files (a
browser build, say) unpacks at build time.

The format, as the pair that wrote a container reads it:

- a 32-byte header: the magic `RUSTYPAK` (written for tools, not read), then the inventory's offset, the
  inventory's length and the file's length, each a little-endian `u64`;
- each file's stored bytes at a 64-byte-aligned offset, in path order;
- the inventory, JSON:
  `{"entries": [{"path", "byteLength", "sha256", "offset", "bundle"?, "zstdLength"?}], "bundles": [{"id", "root"}]}`.
  `byteLength` and `sha256` (hex) describe the file uncompressed. A file
  written with compression that zstd shrinks by at least a tenth is stored
  as one zstd frame of `zstdLength` bytes; any other is stored raw;
- the identity is not stored: it is SHA-256 over each entry's UTF-8 path, a
  zero byte and its 32-byte SHA-256, in path order, built from the
  inventory's values without hashing the files.

The format carries no version and has no stability
guarantee: a pair reads its own output, and tools run the pinned pair's
`rusty` (`runtime-pack/bin/rusty` under the cache `rusty status` shows). A
product that reads containers with code of its own follows this description
and keeps up with it.

### Setup steps: choosing a folder and running a tool

A product that needs a one-time setup step, such as converting the player's
own files into a container, offers it on its own entry screen. The `Host`
service shows the platform's folder picker and runs the product's declared
tools (`RustyEngineProductTool`, see
[shipping a product](desktop-shell.md#shipping-a-product)). Both run on Engine
threads and never call the product: each product call reads them as they were
when it began, so the product follows them from `Update` and starts no thread
of its own.

```csharp
FolderChoice choice = engine.Host.ChooseFolder("Choose your game files");
// in later updates
FolderChoiceReadout picked = engine.Host.ReadFolderChoice(choice);
if (picked.State == FolderChoiceState.Chosen)
    run = engine.Host.RunTool("DataImport", engine.Host.ReadPathText(choice), engine.Host.ReadInstalledContentText());
// in later updates
ToolRunReadout readout = engine.Host.ReadToolRun(run);
string output = engine.Host.ReadOutputText(run); // its recent lines
if (readout.State == ToolRunState.Exited && readout.ExitCode == 0)
    data = ProductContentBundle.OpenContainer(engine.Content, "game-data.rpak");
```

- **The folder picker** is xdg-desktop-portal on Linux, drawn by the
  desktop's own portal backend, and the Windows folder dialog on Windows.
  `ReadFolderChoice` reads `Pending` while it is open, then `Chosen`
  (`ReadPathText` gives the absolute path), `Cancelled`, or `Unavailable`
  when no picker could be shown, for example on Linux without a running
  portal (`ReadDiagnosticText` says why). Disposing the choice forgets it; an
  open dialog stays until the player answers it.
- **A tool run** starts the declared tool by its project name with the
  product's arguments, as a child process with no console window: in a
  release `tools/<name>/<name>`, under `rusty dev` the tool's build output
  (`rusty dev` builds each declared tool when it stages). An undeclared name
  throws `EngineCallException` with `ENGINE_HOST_TOOL_UNDECLARED`; nothing
  else can be run.
  - It runs in the installed-content directory, which
    `ReadInstalledContentText` names: beside `product.rpak` in a release,
    `RustyEngineProductInstalledContent` under `rusty dev`. Pass it to a tool
    that installs a container, since the tool's own `../..` is its release
    directory only in a release.
  - `ReadToolRun` reads `Running`, `Exited` with the `ExitCode` (-1 when a
    signal ended it), `Cancelled`, or `FailedToStart` (the executable is
    missing; its output says why). `OutputLines` counts every line written to
    standard output and error, so it changes when there is new output.
  - `ReadOutputText` gives the last 64 lines, oldest first: enough for
    progress and a failure's message.
  - `CancelToolRun` asks the tool to end. The run keeps reading `Running`
    until the tool has stopped, then `Cancelled`, so once it reads
    `Cancelled` the tool writes nothing more; a tool that exited first keeps
    its `Exited` code. Disposing a run that is still going cancels it, and so
    does the product ending.
  - Cancelling undoes nothing the tool finished before it stopped. A
    `PackContainer` stopped part way leaves only its hidden pending file,
    which the next pack of that name removes; one that had finished has
    already put its container in place.
- **Opening the result.** A container the tool installed opens by its
  relative name with `OpenContainer` as soon as the run reads `Exited`, with
  no restart. A product closes its own bundles of a container before running
  a tool that replaces it, and opens the new one afterwards.

[`fixtures/csharp-release`](../fixtures/csharp-release) is an entry screen
that does this: Import, the tool's output while it packs, then the opened
container.

### Live content from product-owned sources

An editor can read a mutable file or generated bytes after startup and admit an
immutable snapshot without rebuilding the product bundle:

```csharp
using ContentReference source = engine.Content.AdmitReference(
    new ContentAdmissionRequest("preview/model.glb", modelBytes,
        new ContentSourceFile[] { new("preview/texture.png", textureBytes) }));
RenderResource model = engine.Animation.OpenAnimatedMeshFromContent(
    new AnimationContentRequest(source));
Appearance appearance = engine.Animation.CreateAnimatedMeshAppearance(
    new AnimatedMeshAppearanceRequest(model));
```

The product owns file selection and reading. Paths are logical, relative names,
not filesystem access instructions. Dependency names are in the same logical
root as the source; GLB URIs resolve relative to its directory. Use an empty
dependency array for a self-contained GLB. Admission copies the source and
companions once into Engine ownership and never changes the startup catalog or
other references. Nothing states a digest for supplied bytes and the Engine
does not hash them: `ReadReferenceInfo` reports `HasSha256` false, with a zero
`Sha256`, and resources made from them are named by a counted id.
`ResolveReference` does not reopen a transient snapshot;
re-admit current bytes when restoring an editor selection.

The animated-mesh path preserves materials, textures, skins and clips;
`Animation.ReadMeshInfo(resource)` exposes admitted bounds and
material/joint/clip counts; `ReadClips(resource)` copies each clip ID, name and
duration. `ReadAssetExtras(resource)` copies what the file's exporter wrote in
the GLB's `asset.extras`, as UTF-8 JSON (empty without any), from a model or a
clip pack; the Engine reads nothing in it.

`Animation.QueryModelSurface` and `Animation.CastModelRays` answer exact
questions about a GLB model's own triangles. Each takes the resource, where the
model stands (`Transform`) in a space of the caller's choosing, and a batch of
points or rays in that same space. The model's mesh nodes are taken under
their node transforms, at rest (an animated or skinned model in its bind
pose).
- A point within `MaxDistance` of the surface finds its nearest surface
  point, the distance to it, and the outward normal (by winding) of the
  triangle it lies on. `Inside` says the point is behind that surface: inside
  the model when the mesh is closed.
- A ray finds the first surface within `MaxDistance` along it, its distance
  and normal. `BackFace` says the ray met that triangle from behind, from
  inside a closed mesh.

Nothing enters collision, so a held viewmodel can be measured in camera
space against hand joints from
[`ReadJointPose`](skeleton-poses.md#fitting-to-a-held-model). The first call
builds the model's surface, a cost that grows with its triangles, which the
resource keeps until it is released; content reloaded in place opens as a
new resource and answers with its new triangles. A placement with the same
scale on every axis then answers each point or ray quickly. A scale that
differs between axes builds a placed copy on every call, so keep such calls
to developer commands and fitting tools.

```csharp
Transform shown = new(gripOffset, gripTurn, Vector3.One); // the model as drawn
ReadOnlySpan<ModelSurfacePoint> near = engine.Animation.QueryModelSurface(
    new(weaponResource, shown, fingertipProbes, MaxDistance: .02f)).Span;
// near[i].Found, .Distance, .Inside: how far each probe is from the grip, and
// whether it passed into it.
```

`Animation.UpdateAnimatedMeshMaterialFactors` gives one appearance its own
factors for embedded material slots, keeping the slots' textures, maps and
texture transforms. Each `MeshMaterialFactors` names a slot and replaces its
`baseColorFactor` (linear RGBA, not negative, alpha 0 to 1) and/or its
`emissiveFactor` (not negative) and emissive strength (0 or more). The
textures still multiply them. Several appearances of one resource each carry
their own set, so one GLB can take every palette a level uses without a second
decoded copy. Each call replaces the appearance's whole set; an empty set
restores the GLB's own factors. A change updates the drawn instance in place.
A slot marked `KHR_materials_unlit` draws no emission, overridden or not.

```csharp
engine.Animation.UpdateAnimatedMeshMaterialFactors(new(appearance, new MeshMaterialFactors[]
{
    new(MaterialSlot: 0, OverrideBaseColor: true, BaseColor: new(0.8f, 0.3f, 0.2f, 1),
        OverrideEmission: true, EmissiveFactor: new(1, 0.6f, 0.2f), EmissiveStrength: 2),
}));
```

Use the ordinary instance/playback APIs for animation, and
[pose controls](skeleton-poses.md) to drive joints over them. Dispose
instances, publish the snapshot without their appearances, then dispose
appearances and resources. Direct-instance teardown also accepts an already
published removal snapshot and sends no stop to that removed target. The source
reference can be disposed immediately after resource admission. Transient
animation imports do not enter the startup-source import cache, so closing the
reference and resource releases these snapshots. A malformed or incomplete GLB throws `EngineCallException`
with operation diagnostics without failing the surrounding product callback.
Admit the replacement before releasing the previous selection to keep it visible
when an import fails.

Use the same asset admissions during Create or a later product update:

| Asset | Bundle consumer | Format |
| --- | --- | --- |
| Images and textures | `Graphics.OpenResourceFromContent` | PNG |
| Packed static geometry | `Graphics.OpenResourceFromContent` | `.rmesh` |
| Authored static mesh | `Graphics.CreateStaticMeshFromContentReference` | StaticMeshAsset JSON with inline payload, or its [binary form](#binary-static-meshes) |
| Animated meshes and animation packs | `Animation.OpenAnimatedMeshFromContent`, `OpenAnimationClipPackFromContent` | GLB, including same-bundle relative dependencies |
| Fonts | `Graphics.OpenResourceFromContent` | WOFF2 |
| Audio clips | `Audio.OpenClipFromContent` | WAV, Ogg Vorbis, Ogg Opus, MP3, FLAC ([memory policy](recorded-audio.md)) |
| Full-viewport video | `Video.PlayFromContent`, `Video.Stop`, `Video.Skip` | WebM (`video/webm`; VP9+Opus or video-only VP9) |
| Voxel assets | `VoxelContent.LoadAssetFromContent` | Voxel asset JSON |
| Asset catalogs and spatial artifacts | Typed `ContentReference` consumers | Their Engine document formats |
| Text and arbitrary bytes | Bundle `ReadText`, `ReadBytes`, `ReadDirectory`, or Content reference reads | No asset decoder required |

The bundle is a source container; an admission still applies the relevant
Engine format rules. It does not make arbitrary image, model or audio formats
supported. The Engine hands admitted resource bytes to its renderer, audio and
video, including assets first loaded after startup. Products do not extract
bundle files or build renderer URLs.

Missing bundles/files report their logical names. A bundle whose file lengths
do not match its staged inventory fails to open; rebuild/restage it. Bundles
are directories in a staged Product and inventory entries in a [release
container](#release-container); both open the same way. Closing a collection does not
free independent GPU resources or force managed garbage collection. Bundle
discovery does not produce URLs for DOM images or fonts; grant them, or open a
loose content subtree to the UI ([files the product UI
loads](#files-the-product-ui-loads)).

To show a bundle's or container's image in DOM UI (a portrait, an item icon),
grant it to the UI: `UiImage image = engine.Ui.OpenImage(new
UiImageRequest(reference))` takes an open `ContentReference` to a PNG, JPEG, GIF,
WebP, AVIF or SVG image and keeps its bytes, so the reference and its bundle
may be released. `image.Url()` is a same-origin URL the product puts in its
projection for an `<img src>`; the host serves the image there with its content
type until the product disposes the image, and answers 404 afterwards. The UI
never receives image bytes through a projection. The path's extension says
what the file is served as (`.png`, `.jpg`/`.jpeg`, `.gif`, `.webp`, `.avif`,
`.svg`; `.ttf`, `.otf`, `.woff`, `.woff2`); the bytes are not read, and any
other extension is served as `application/octet-stream`.

A font for DOM UI (a skin's TTF, OTF, WOFF or WOFF2) is granted the same way:
`UiFont font = engine.Ui.OpenFont(new UiFontRequest(reference))`, and
`font.Url()` is a same-origin URL for a CSS `@font-face` `src`, served with
the font's content type until the font is disposed.

### Deferred textures and meshes

A texture opened with `Graphics.OpenResourceFromContent`, a mesh created
with `Graphics.CreateStaticMeshFromContentReference` and an animated mesh
opened with `Animation.OpenAnimatedMesh` or `OpenAnimatedMeshFromContent` are
decoded and uploaded in the call that publishes them. A world that brings many
in at once, such as a location arriving in a streaming window, can set
`Deferred` on any of these requests instead. The renderer then decodes the PNG
or GLB, reads the mesh's streams and uploads them on its own workers, off the
update. It takes them in at the start of a
later product call, so the window, the stream and a capture all show them from
the same call on.

Until then, whatever draws them draws nothing. An object whose static mesh is
being prepared is not drawn, and neither is an object with a new material that
samples a texture being prepared, nor an instance of an animated mesh being
prepared. A material updated to sample a texture being prepared stays as it
was until the texture is in, for every object drawing it, new ones too. The
Engine still imports a deferred animated mesh in the call, so its clips, joints and morph targets read, and its instances animate and pose,
at once; only drawing waits. Nothing appears half-built or with a fallback
colour. Other users of a texture still being prepared, such as a sky, a sprite
or a decal, draw as they would before it was defined.

A deferred texture or mesh is published when the call that opens it ends, so
preparation starts then, whether or not anything samples or shows it yet. A
product can open a location's resources ahead of building it.

`Graphics.CreateFoliageMesh` and `Graphics.CreateCubeMesh` with `Deferred` make
the mesh itself on a worker, then upload it like these
([lighter meshes](vegetation-fields.md#lighter-meshes),
[trees of cubes](vegetation-fields.md#trees-of-cubes)).

A product shader is always compiled this way, with no flag: a call that
creates or updates a material shaded by one joins a batch, and the renderer
compiles the shader on its workers from when the call ends. An object drawing
with a new material draws nothing until then; one whose material is updated in
place stays as it was until then. A material that nothing draws yet is compiled
ahead, after everything that something draws, and no batch waits for that
([product shaders](materials-and-shaders.md#product-shaders)).

The pipelines an object draws with are made this way too, with no flag, for
the standard shader as for a product one. A call that publishes a new object
joins a batch; the renderer makes the pipelines its objects need and do not
have yet on its workers, and a new object draws nothing until its own are
taken in. Pipelines follow the objects that draw, so a level's are made once
its objects are published, not when its materials are defined. An object
already drawing never leaves the picture: when a material, mesh or
appearance changed under it needs a standard pipeline not made yet, that one
is made in the call, as a long update where the driver's shader cache is
cold. A product shader's variant is never compiled in a call: an object
whose material or mesh is updated to one that needs a variant not compiled
yet goes on drawing as it did until it is, then swaps, and so does a static
mesh object whose appearance is replaced or whose material bindings are
updated onto one: it draws its old appearance until the new one is in. An
animated mesh's or a field's new appearance draws nothing until then, so make
its material in an earlier call.

Each product call that opens anything deferred, or brings the renderer
something new to draw (a new object, or a mesh for one, whether Graphics,
terrain, vegetation or water stages it), is a preparation batch, numbered in
order. A batch is drawn once every texture, mesh and pipeline in it has been
taken in:

```csharp
using ContentReference reference = content.ResolveReference(new(path, sha256));
RenderResourceInfo texture = engine.Graphics.OpenResourceFromContent(
    new RenderResourceContentRequest(reference, TextureFilter.Nearest, TextureWrap.Repeat,
        TextureColorSpace.Srgb, "", Deferred: true));
// ... the location's other textures, materials and meshes, Deferred: true ...
// ... and, behind the loading screen, the publish that creates its objects ...
ulong batch = engine.Graphics.ReadResourcePreparation().LastBatch;
// Later, in any call:
bool drawn = engine.Graphics.ReadResourcePreparation().CompletedBatch >= batch;
```

`ReadResourcePreparation` reports:

- `LastBatch`: the latest batch, including the current call's once it has
  opened something deferred or published a new object through Graphics.
  Heightfields, voxel scenes, vegetation and water stage what they draw as a
  call ends, so their call's batch reads from the next call on; a tile their
  workers make later belongs to the call that takes it in.
- `CompletedBatch`: every batch numbered up to it is drawn, or has failed. It
  never goes back, even when the renderer is rebuilt and prepares the committed
  world again.
- `PendingResources`: the deferred textures and meshes, and the sets of
  pipelines, those made ahead too, the renderer had not
  taken in as of the start of this call, and the deferred mesh partitions still
  being cut ([deferred partitions](csharp-lifecycle.md#runtime-generated-geometry))
  and character bodies still being built
  ([parahuman characters](parahuman-characters.md#bodies)).
- `FailedResources`: those that could not be prepared, for example a PNG that
  does not decode. The renderer's skipped ops name why, and whatever draws a
  failed resource draws as it would for one the renderer could not realize.

A batch is usually drawn one or two updates after it is opened, and seconds
after where it brings pipelines the driver's shader cache does not hold: the
first time the game runs on a machine, and the first after a new graphics
driver. The small cubes demo's hall is whole 3.2 s after the process began on
an RTX 3080 then, 5 to 8 s after on a GTX 1050 with a processor of four
threads and 1 s after on a Radeon 8060S, against 1.1, 2.3 and 0.4 s at every
later start.
Most of that is compiling, on up to eight threads, so a game with a title
screen or a menu publishes its first level behind it. A
product that needs a location visible before the player reaches it publishes
the location's objects behind its loading screen and waits for that call's
batch: the frame that first shows the location then compiles none of the
pipelines its objects draw with. A product that shows a location in the
update that publishes it sees its objects appear as their pipelines are
made, a few frames on, in short frames.

The batch waits as well for the passes that take a driver the longest, seconds
each and on an RTX 3080 over ten the first time: those that trace rays
(lamps, the sun, ambient occlusion, fog, global illumination) and the sea. A
scene that gets a sea or its first traced sun while the player looks draws
without until they are there, lit by shadow maps meanwhile, and a graphics
setting that needs them takes effect once they are; the picture never stops
for them. Only the ray a surface sends for its reflection (water, glass, under
ray-traced reflections) no batch waits for: half a minute on that PC. The
surface draws at once with the reflection it has without rays, and with the
traced one when that is made. The window's very first picture is prepared beside the window
([desktop shell](desktop-shell.md#shape)).

Pipelines are made without what only an outdoor scene needs until there is
some: the shadows of a directional light, the shade of clouds, wet and snowy
surfaces. From the first of them on they have all three, for good, so a day of
changing weather makes none. Where a sun or rain comes into a level already
shown, the level stays as it is, without that light or wetness, until its
pipelines are there: some frames, or seconds where the driver has not seen
them. A level that will have a sun has it from the start if its light is there
with it, `Enabled` or not.

A place entered again, whose pipelines are there from the last visit, needs no
second wait. In one update, open all it shows with `Deferred` and note
`LastBatch`; in the first update whose `CompletedBatch` reaches it, publish
its objects, all of them at once. That includes what is easily left out:
meshes the product makes itself (`CreateMeshResource`) and the characters'
GLBs. The frame that shows the place then only puts its objects in the scene,
some microseconds for each, and opens nothing. The
[townsfolk demo](../fixtures/csharp-townsfolk/README.md) enters its town so
(`Product.Enter`, `Product.Show`).

A loading screen in the page goes when the picture beneath it is there, not
when the fact arrives: facts reach the page some pictures before the picture of
the same update does. The product publishes that it has loaded, and the page waits for
that value's picture:

```js
context.projection.subscribe(async (projection) => {
  if (projection === null) return;
  if (projection.value.loading) { cover.hidden = false; return; }
  await context.projection.shown(projection);
  // Loading may have begun again meanwhile.
  if (context.projection.current()?.value.loading === false) cover.hidden = true;
});
```

`shown(projection)` resolves once the player sees a picture of the world as the
update that published `projection` left it, or a later one. It works in the
browser, in the desktop window and in a web build, in a held world too, and
costs nothing while no page waits. It says that the update was drawn, not that
everything in it was: a deferred resource or a new object may still be on its
way, so publish the fact once `CompletedBatch` is there. While
nothing is drawn (a minimized window, drawing on demand) it waits. When no
picture will follow any more, because the graphics card is gone, it resolves.

Read `LastBatch` once, when the wait starts, after everything the location
shows has been published and its terrain and vegetation report nothing
pending. A game that creates something every update raises `LastBatch`
every update, so a wait that reads it again each time never ends.

The pipelines a batch holds are those of the targets the output's settings
draw into, ray-traced settings' included, and with shadows on the shadow
pipelines of the objects that can cast one: a first-person view's objects, and
those of a node that casts no shadow, have none made. A setting changed
while a level draws that needs pipelines not made yet (antialiasing 4x to
temporal, shadows turned on, a ray-traced setting) has them made the same way:
the picture goes on drawing under the setting it had until they are in, a
few frames on (seconds with a cold driver cache), then changes. The video
options show the player's new choice at once, and what is in effect
(`RendererSettings.Read().Effective`) changes with the picture. A world sun
published after the level is drawn has its ray-traced shadows the same way,
drawing shadow maps until then.
Without a renderer (no window or stream), nothing is prepared or drawn, so
`CompletedBatch` equals `LastBatch` straight away.

A deferred resource keeps its usual ownership. Disposing it, or a mesh
appearance, before its batch is drawn drops the work. Opening a texture that is
already open, with the same sampling, returns the open one, deferred or not. A scene snapshot
(`engine.renderer.snapshot`) first takes in everything still being prepared,
so the live scene and the snapshot show the same thing from then on. An
offline image render waits for the deferred resources in its frozen scene.

### Binary static meshes

A large static mesh can skip the JSON parse. The same call admits a binary
file that carries the JSON form's static mesh document, with its payload read
from the Engine's packed mesh resource that follows it. The `.rstatmsh`
extension declares this form; any other path is read as the JSON form.
Little-endian:

| Field | Encoding |
| --- | --- |
| Magic | `RSTATMSH` (8 bytes, written by tools, not read) |
| Descriptor length | u32 |
| Descriptor | the static mesh JSON document, its `payload.source` a `resource` source: `resource` and `identity` strings (required, values ignored), `byteLength`, `encoding` and each stream's byte offset |
| Packed mesh resource | `byteLength` bytes, to the end of the file |

The packed mesh resource is the Engine's `.rmesh` body: an 8-byte magic
(`RMSHLE01` for positions and normals, `RMSHLE02` with UVs, `RMSHLE03` with
colors; encoding `packedStreamsLeV1`/`V2`/`V3`), its total byte length and its
payload count (1) as u32, then f32 positions, normals, UVs and colors and u32
indices. The admitted mesh and its bytes are the JSON form's. Admission checks
only what reading the streams needs: that the descriptor and the resource lie
inside the file, that the descriptor's streams lie inside the resource, and
that every index names a vertex (`CSHARP_STATIC_MESH_PACK` otherwise); it does
not read the resource header or the other streams. The Engine names the
resource by the file's own content identity, as it names the resource a JSON
static mesh packs to, so the descriptor's `resource` and `identity` must be
present but their values are ignored: a stale value from a tool cannot make two
different files share a resource. A group whose material slot the document
does not bind draws with the lit fallback.
[`triangle.rstatmsh`](../fixtures/csharp-static-mesh/triangle.rstatmsh) is
`triangle.static-mesh.json` in this form. `rusty asset lighten` reads either
form and writes this one
([lighter meshes](vegetation-fields.md#lighter-meshes)).

A loose `.rmesh` opened with `Graphics.OpenResourceFromContent` is admitted by
its extension, unread. `Graphics.CreateStaticMesh` pairs it
with the request's counts, stream offsets and groups, checks them against the
resource and reads its index stream once so every index names a vertex
(`CSHARP_STATIC_MESH_LAYOUT` otherwise); the other streams are not read.

## Run and package

`rusty install` installs the pinned [SDK/runtime pair](csharp-distribution.md):
the SDK feed and runtime pack together. Ordinary consumption does not need an
Engine checkout, Cargo, binding generation, or copied Engine browser files.
The development command runs the product on the pinned pair's runtime:

```bash
rusty dev --project src/Example.Game/Example.Game.csproj
```

With `<RustyEngineProject>src/Example.Game/Example.Game.csproj</RustyEngineProject>`
in the repository's `Directory.Build.props`, plain `rusty dev` and `rusty build`
run that project; `--project` still selects another.

It restores, builds and stages the ordinary project in one MSBuild invocation
with no nested build, then launches the packaged host through CoreCLR. Staging
copies only changed UI and content, removes deleted files, and writes
`product.json` last.

The declared inputs are `RustyEngineWatchPaths`. By default the SDK declares
the project directory, the UI source root, the content root, and the directory
of every project the product references, directly or transitively. The Engine
projects that a source-development override references are not declared. A
product that sets `RustyEngineWatchPaths` declares the whole list itself.
Beneath each path, `rusty dev` skips `bin`, `obj`, `node_modules` and other
build or tool directories.

When declared inputs change, `rusty dev` routes the edit:

- **UI or content-bundle edits only.** These are files under
  `RustyEngineProductUiSourceRoot`, `RustyEngineProductUiRoot`, or a
  `RustyEngineContentBundle` root. `rusty dev` runs only
  `StageRustyEngineProductAssets` (no C# build) and the running runtime
  reloads them. The product keeps running.
  - UI is served `no-store`, so the next page load gets the new files.
  - The next `OpenBundle` sees edited, added and deleted bundle files under
    their new content identities. Bundles and references opened earlier keep
    their bytes.
  - If the stage or the reload fails, the old UI and bundle inventory stay in
    place until the next edit.
- **Live loose content.** Files under a `RustyEngineLiveContent` path, when
  they still exist. They restage with the UI and bundles, the runtime
  re-admits each one and prints `RUSTY_HOST content-reloaded <path>`, and the
  product hears of them on its next update ([live loose
  content](#live-loose-content)). The page is not reloaded. If the stage or the
  read fails, the old file stays in place and the failure is printed.
- **Already staged.** A content file whose bytes equal its staged copy needs
  no restage and no reload: the [content source](#content-source) service
  writes both, so its saves stay quiet. A file that an asset restage copied
  while it was being edited is not quiet: the next poll still reloads it, or
  replaces the runtime for undeclared content.
- **Anything else** (C# in the product or a referenced project, a project
  file, undeclared loose content) restages the whole
  Product and replaces the runtime. Loose content is the create-time snapshot
  described above.

A product whose UI is compiled declares the compiler command once. The SDK
runs it only when a file under the UI source root, the project file, or an
added `RustyEngineProductUiInput` is newer than the last successful build, or
the UI entry output is missing. An unchanged or C#-only build therefore skips
the UI compiler:

```xml
<PropertyGroup>
  <RustyEngineProductUiRoot>$(MSBuildProjectDirectory)/../ui/generated</RustyEngineProductUiRoot>
  <RustyEngineProductUiSourceRoot>$(MSBuildProjectDirectory)/../ui</RustyEngineProductUiSourceRoot>
  <RustyEngineProductUiBuildCommand>pnpm --dir "$(MSBuildProjectDirectory)/../.." exec tsc --project "$(MSBuildProjectDirectory)/../ui/tsconfig.json"</RustyEngineProductUiBuildCommand>
</PropertyGroup>
<ItemGroup>
  <!-- Dependencies outside the UI source root. -->
  <RustyEngineProductUiInput Include="$(MSBuildProjectDirectory)/../../package.json;$(MSBuildProjectDirectory)/../../pnpm-lock.yaml" />
</ItemGroup>
```

A TypeScript UI types what the Engine passes it against the pair's own
declarations. Pass `$(RustyEngineProductUiTypes)` to `tsc` as one more input
(or list it in the UI tsconfig's `files`), then import from the modules it
declares:

```ts
import type { RustyApplicationUiMount } from '@rusty-engine/product-ui';
import { mountLiveDebugPanel } from '@rusty-engine/live-debug';

export const mountProductUi: RustyApplicationUiMount = (root, context) => { /* ... */ };
```

`@rusty-engine/product-ui` holds the mount signature, the context ports
(`RustyApplicationUiContext`: `ui`, `projection`, `intents`, `input`) and the
projection envelope. A claim's product payload takes the product's own typed
data. `@rusty-engine/live-debug`, `@rusty-engine/options-menu` and
`@rusty-engine/screen-navigation` are resolved at run time by the shell's
import map. Add the file to `RustyEngineProductUiInput` so a pair move rebuilds
the UI.

`mountTunablesPanel(element)` from `@rusty-engine/live-debug` mounts the
[tunables panel](playtest-inspection.md#tunables-panel) over the product's
`TunablesDebugModule`: live sliders, toggles and choices, with Save and Reset
for values bound to source content.

### Options menu

`addOptionsMenu(root, { context })` from `@rusty-engine/options-menu` is the
game's whole options menu, with the renderer's settings, the sound levels, the
keys and the game's own options ([player options](player-options.md)).

The SDK runs the command with MSBuild `Exec`: under `cmd.exe` on Windows and
`/bin/sh` on Linux. Keep it one invocation both run, with quoted paths and no
shell utilities, globs or `bash`. Run tools through node by path
(`node "…/node_modules/typescript/bin/tsc"`, `node <script>.mjs`): `npm exec`
needs the `.cmd` shims only a Windows install writes, so it fails on a checkout
installed from Linux. Copy files (the pair's declarations, stylesheets) with
MSBuild in a target that runs `BeforeTargets="BuildRustyEngineProductUi"`. A
copy into the source tree is made only when its content differs, since two
machines sharing a checkout see the pair's file with different times.
`SkipUnchangedFiles` compares those times, so it writes the file with every
build, and `rusty dev` then reloads the page once more after each edit:

```xml
<Target Name="CopyEngineUiTypes" BeforeTargets="BuildRustyEngineProductUi">
  <PropertyGroup>
    <_EngineUiTypesCopy>$(MSBuildProjectDirectory)/../ui/engine-types/rusty-engine-product-ui.d.ts</_EngineUiTypesCopy>
  </PropertyGroup>
  <GetFileHash Files="$(RustyEngineProductUiTypes)">
    <Output TaskParameter="Hash" PropertyName="_EngineUiTypesHash" />
  </GetFileHash>
  <GetFileHash Files="$(_EngineUiTypesCopy)" Condition="Exists('$(_EngineUiTypesCopy)')">
    <Output TaskParameter="Hash" PropertyName="_EngineUiTypesCopyHash" />
  </GetFileHash>
  <Copy SourceFiles="$(RustyEngineProductUiTypes)" DestinationFiles="$(_EngineUiTypesCopy)"
        Condition="'$(_EngineUiTypesHash)' != '$(_EngineUiTypesCopyHash)'" />
</Target>
```

Do not hook a UI compiler onto the SDK's staging or validation targets
yourself; that reruns it on every C# edit. `--bind-host`, `--port`, and
`--live-debug` override the corresponding staging properties for a development
session. See [CoreCLR diagnostics](coreclr-diagnostics.md) for managed
breakpoints, runtime process discovery and profiling.

For explicit staging without launching, run
`rusty build --project /path/to/Example.Game.csproj` (the SDK target
`StageRustyEngineCoreClrProduct`).
A plain `dotnet build` produces a loadable product assembly but does not stage
it. Use the target (or `rusty dev`) to regenerate `obj/Rusty.Engine/Product`.
Staging runs `ValidateRustyEngineProduct`, the project's ordinary `Build`, and
`StageRustyEngineProductAssets` in that one invocation. A compiled UI uses
`RustyEngineProductUiBuildCommand` as shown above.

The Product directory has `product.json`, the project's build output under
`coreclr/` (the product assembly keeps its own name), and Product-owned `ui/`
and `content/`. The manifest's `coreclr` and `nativeAot` paths are relative to
the Product directory (the container's directory for a packed release) and are
loaded by path, so a symlinked artifact loads as its target, and a missing or
unloadable one fails at load naming the path. Each stage copies the build
output into a fresh `coreclr/` directory, because a running worker keeps the
previous files mapped until the supervisor replaces it. Engine JavaScript and host binaries stay in
the runtime pack. Product UI is DOM UI and accessibility only; the Engine
renderer owns non-UI presentation.

### Files the product UI loads

The host serves every file under the UI root at `product-ui/<path>`, so a
module loads its own stylesheets, images and fonts with
`new URL('./icons/lamp.svg', import.meta.url)`. The type comes from the
extension, ignoring case: HTML, JavaScript, CSS, JSON and source maps, text,
SVG, PNG, JPEG, GIF, WebP, AVIF, ICO, TTF, OTF, WOFF, WOFF2, WAV, Ogg, MP3,
FLAC, WebM and WebAssembly. Any other file is served as
`application/octet-stream`. A path may use letters, digits and `. - _ @ + ~`.

Presentation assets that belong beside content (an icon per item, a portrait
per character) stay in the content root and are opened to the UI by subtree:

```xml
<ItemGroup>
  <RustyEngineProductUiContent Include="supplies/icons" />
</ItemGroup>
```

Each item names a directory under `RustyEngineProductContentRoot`, written
with `/`. Its files are served read-only at `product-content/<path within the
content root>`, so `content/supplies/icons/lamp.svg` is
`product-content/supplies/icons/lamp.svg`. The page is at the origin root, so
an `<img src="product-content/supplies/icons/lamp.svg">` resolves there from
any module. Nothing else in the content root is reachable from the page, and
the UI has no write path. The files are the ones staged with the product, in
`rusty dev`, staged builds, release containers and a browser page
(`rusty build --web`) alike; an edit restages the product. These are pictures and fonts for the facts the UI shows, not world
presentation, which stays with the Engine renderer. For images in an
independently loaded bundle or container, use `Ui.OpenImage`.

### Release container

A release ships the Product as one container file instead of the loose
directory:

```bash
rusty build --project /path/to/Example.Game.csproj --pack release
rusty-product-host --product release/product.rpak --loader coreclr
```

`--pack` (with or without `--aot`) stages as usual, then writes
`release/product.rpak` holding `product.json`, `ui/` and `content/`, and copies
`coreclr/` or `native/` loose beside it: hostfxr and the dynamic loader take
file paths. The container is a header, each file's bytes at a 64-byte-aligned
offset, and an inventory of path, length, SHA-256 and bundle membership; the
host maps it read-only and reads the manifest, UI, content and bundles from it
as it reads a loose directory. The inventory's SHA-256 is each file's identity;
there is no second checksum or version field (a pair reads its own output). A
truncated file, or an inventory whose paths are out of order or whose byte
ranges overlap or leave the file, stops the host at start with
`PRODUCT_CONTAINER_TRUNCATED` or `PRODUCT_CONTAINER_CORRUPT`; the magic is
written for tools and not read. `rusty dev` keeps the loose directory, so a UI
or bundle restage still reloads in place. `--release` writes the same
container into a complete release a player runs, with the host, the .NET
runtime, the product's tools and a launcher (see
[shipping a product](desktop-shell.md#shipping-a-product)).

Files are stored raw, so the host borrows them from the mapped file. `--pack
--compress` stores each file that zstd shrinks by at least a tenth compressed
instead (JSON and other text; images, audio and video stay raw), and the host
decompresses it when it reads the file. That suits a product with much JSON
content: it trades a smaller release for decompression at startup.

The package and runtime pack carry exact generated ABI identities. A mismatch
is rejected before product construction. Use a package and runtime pack built
from the same Engine release; do not add version negotiation, copy a host into
the Product, or repair the mismatch with handwritten interop.

NativeAOT is an explicit fidelity/release check, not the edit-run loop:

```bash
rusty build --project /path/to/Example.Game.csproj --aot
```

(`rusty build --aot` runs the SDK target `VerifyRustyEngineAot`.)

It publishes the project for `linux-x64` as a NativeAOT shared library and
stages `native/<Product>.so` with the Product UI and content. It does not build
or stage CoreCLR, and its `product.json` lists only `nativeAot`. Each staging
target's manifest lists exactly the runtime artifacts that target staged, and
it removes a loader an earlier target left, so a release ships only its own. To
run both loaders against one bundle (for example, to compare them), use
`-t:StageRustyEngineCombinedProduct`, which stages both and lists both.

`Rusty.Engine` itself publishes with no trim or AOT analysis warnings, so a
product can build with `TreatWarningsAsErrors`. The one SDK member that
warns is `JsonProductStateCodec<T>`'s `JsonSerializerOptions` constructor,
which uses reflection; under NativeAOT pass a source-generated
`JsonTypeInfo<T>`.

Engine contributors may run `rusty dev --engine-source
/absolute/rusty-engine`. That explicit option selects the source checkout's
runtime pack and passes `RustyEngineUseSourceDevelopment=true` plus the
absolute `RustyEngineSourceDevelopmentPath` to MSBuild; the SDK then references
the checkout's `Rusty.Engine` and product generator projects. The
`Rusty.Engine` package reference must set
`<ExcludeAssets Condition="'$(RustyEngineUseSourceDevelopment)' == 'true'">compile;runtime</ExcludeAssets>`,
or the build stops with an error naming it. Never make this override, an
adjacent checkout, or downstream binding generation the normal product setup.

The fixtures in this repository are provider proof scaffolding. They are
useful when changing the ABI/generator/runtime, but they are not a template
for a downstream repository's launch topology.

### Camera views under UI elements

`context.viewport.anchor(name, element)` ties a camera the product anchors
under `name` to a UI element, and `context.ui.scale()`/`setScale()` read and
set the UI scale ([views that follow the product UI](csharp-lifecycle.md#views-that-follow-the-product-ui)).

### Pause and resume from product UI

`context.lifecycle` pauses and resumes the Engine runtime. `pause()` and
`resume()` resolve to the Engine's answer, `{ accepted, state, code?,
diagnostic? }`. A request for a runtime that has since been restarted or
replaced is not accepted. They reject when the host has failed or is disposed.
`state()` and `subscribe(listener)` follow the state the Engine reports
(`'running'`, `'paused'` and so on), including a pause made elsewhere, so a
pause menu shows what the Engine did rather than what was clicked. Pause stops
simulation and the product's `Update` and runs `Pause`. Held and pending
gameplay input is cleared and is not replayed on resume, and paused time does
not catch up. A `context.intents.claim` made while paused reaches the
product's `HandlePausedIntents` once
([actions while paused](csharp-lifecycle.md#actions-while-paused)), so a pause
or inventory menu can act and show the product's answer. A menu that has the
game stand calls `pauseForMenu()`; `pausedForMenu()` is then true in every page
until the game goes on, so a page that finds it true as it starts shows the
menu, in whichever tab or browser that was open before. The Engine's options
menu does both. To return to play after `resume()`, call
`context.ui.setInteractionMode('gameplay')` and `context.ui.focusGameplay()`.
`fixtures/csharp-controller-interaction` has a minimal Pause/Resume control.

### Controller input in product menus

With selected-controller input enabled, `mountUi` receives an optional
`context.input.subscribe(observer)` port. The host controller cadence
delivers immutable `{ context: 'interface', fact }` observations while
`context.ui.setInteractionMode('interface')` owns input. Facts use the Engine's
normalized `controller-button` pressed/released edges, `controller-axis`
samples, and `controller-button-value` pressure changes. UI owns their menu
meaning; these are not Rust-mapped gameplay intents. Unsubscribe on UI disposal.

Interface observations never enter the gameplay queue or consume its sequence
numbers. Use `context.intents.claim` for actions that need product processing;
it is the sole ordered command lane. Losing pointer lock, focus or gameplay
mode releases held input but keeps the claims already made, so a menu that
claims and then asks for the interface reaches the product exactly once. In
the desktop window this holds as the window takes or gives back the pointer
too: a claim made in a `pointerlockchange` handler as Escape ends the lock, or
just before `context.ui.focusGameplay()`, reaches the product exactly once. A
restart, or another control change (a harness claim, input recovery) before
delivery, drops them. No downstream gamepad polling or
animation loop is needed. Gameplay mode keeps ordinary Engine input delivery;
modal mode and loss of browser focus suppress controller observation. Mode
changes adopt already-held controller state without replaying its press, so a
menu-opening button does not immediately activate or close the new menu.

### Host exercise contract

`rusty-product-host --exercise` runs the Engine's provider fixture assertions,
not a general product health check. It expects fixture-specific behavior,
including create-time and Start UI projections, a retained voxel baseline,
configured exercise input, and deliberate fault/restart behavior. See `fixtures/csharp-nativeaot-trial/Product.cs` for
the fixture used by the Engine's package checks. Ordinary products do not need
to implement these assertions.

The attachment assertion requires `defineMaterial`, `create`, and
`replaceMeshPayload` together in one retained frame, then checks that a second
attachment preserves the voxel baseline and runtime readout. Its failure
reports observed and missing operation kinds for each frame (or that no frame
was published). The fixture builds that baseline during construction/Start
with a `Spatial` session, nonempty `Voxel` edits, bound material slots and a
retained `VoxelScenePresentation.ProjectSceneDirectional` projection. This is
a fixture expectation, not a universal shape for valid graphics.

A product with static meshes, sprites, or no mesh content should not add dummy
voxels or fixture callbacks to pass this check. Launch normally with
`rusty dev --project <product.csproj>`, or run the matched host with
`rusty-product-host --product <staged-Product-directory|product.rpak> --loader coreclr`
without `--exercise`. Verify the product's actual startup and interactions
through that host; fixture success is not evidence of gameplay correctness.

### Renderer settings

The properties below select the renderer's pipeline features and quality.
They are the renderer's initial values, written into the staged manifest; a
product reads and changes the same settings at runtime through
`RendererSettings` ([renderer settings](renderer-settings.md#renderer-settings)),
so a graphics menu starts from them. The manifest's `renderer.settings`
holds each property a project sets, as its text; one left out has the
Engine's default. Staging has the pair's own `rusty check-product` read
them, so a value the renderer does not know fails `rusty dev`, `rusty build`
and `dotnet msbuild -t:StageRustyEngineCoreClrProduct` with a message naming
the property. With `--engine-source` the checkout's own `rusty` reads them,
or the one that was called while the checkout has no runtime pack. Plain
`dotnet build` stages nothing and checks nothing.

`RustyEngineProductAntialiasing` sets how the streamed frame or the window
smooths its edges: `off`, `2x` or `4x` (the default) samples per pixel, or
`temporal`, the [temporal upscale stage](renderer-settings.md#temporal-upscaling-taau),
or `dlss`, [NVIDIA DLSS](renderer-settings.md#dlss) on RTX GPUs in an Engine
built with it (`temporal` draws where it is refused).
Offscreen camera targets and image captures are single-sample.
`RustyEngineProductRenderScale` (`1`, the default, down to `0.33`) is the
fraction of the frame's size the world, viewmodel, labels and effects draw at
before being upscaled into it.
`RustyEngineProductVsync`, `enabled` (the default) or `disabled`, says
whether window output waits for the display's refresh before presenting;
streamed output has no display.

`RustyEngineProductWindowMode` sets how the desktop window first shows:
`windowed`, `maximized` (the default) or `fullscreen` (borderless, at the
desktop's resolution). `RustyEngineProductWindowSize`, such as `1920x1080`,
is the windowed size in physical pixels, kept within the monitor; unset, a
windowed window opens at three quarters of the monitor. A remembered
placement wins over both ([window placement](desktop-shell.md#shape)).

### Requested scene shadows

Set `RustyEngineProductSceneShadows` to `enabled` to render scene shadow maps
for lights with `LightShadowIntent.Requested`. The default is `disabled`.
It applies to streamed and native-window output, including skinned meshes and
joint-attached meshes. Only requesting lights allocate maps: four cascades for
a directional light, one map for a spot light, six for a point light and one
sky layer for an ambient light. A directional light's cascades follow the
camera out to its `Range` (100 m by default). Set
`RustyEngineProductShadowBudget` to a number of shadow layers to have the
Engine choose which requesting lights cast in full, by `ShadowPriority` then
distance (0, the default, for no limit); the lamps left out keep a small shadow.
`RustyEngineProductBackdropShadows`, `enabled` (the default) or `disabled`,
lets the brightest casting sun shadow
[the backdrop](skies.md#the-backdrop) too. See
[shadows](lighting.md#shadows) for resolution, softness and the
budget. `RustyEngineProductHeightfieldShadows`, `disabled` (the default) or
`enabled`, carries the shadows of
[heightfield terrain](heightfield-terrain.md#long-shadows) past that sun's
cascades. `RustyEngineProductSteadySunShadows`, `disabled` (the default) or
`enabled`, holds the suns' shadow maps to the world while the camera moves
([steady sun shadows](lighting.md#steady-sun-shadows)).

`RustyEngineProductVoxelVolumes`, `enabled` (the default) or `disabled`, lets
[voxel bodies](voxel-bodies.md#without-volumes) be drawn as volumes; without it
every one is meshes. `RustyEngineProductSmallestCube`, 2 by default, is how
many pixels wide the cubes of a
[scene of cubes](smooth-voxel-surfaces.md#scenes-of-cubes) stay on the screen
before wider ones stand in for them; 0 draws every cube.
`RustyEngineProductSurfaceRelief`, `enabled` (the default) or `disabled`, lets cubes
near the viewer show the
[relief](smooth-voxel-surfaces.md#relief-of-half-cubes) their materials have.

`RustyEngineProductRayTracedShadows`, `disabled` (the default) or `enabled`,
traces the brightest casting sun's
shadows as rays in place of its cascades, on a Vulkan GPU with ray queries
([ray-traced sun shadows](lighting.md#ray-traced-sun-shadows)).
The device asks for ray queries only when the setting is selected at
start, so a player choosing it later takes effect after a restart.

`RustyEngineProductRayTracedDirectLight`, `disabled` (the default) or
`enabled`, brings every casting light and what glows to opaque surfaces by rays
in place of shadow maps, on the same GPUs and from the next start
([ray-traced direct light](lighting.md#ray-traced-direct-light)).

`RustyEngineProductRayTracedReflections`, `disabled` (the default) or
`enabled`, sends a ray wherever water, glass or a glossy material mirrors what
the view does not show, on the same GPUs and from the next start
([ray-traced reflections](lighting.md#ray-traced-reflections)).

`RustyEngineProductGlobalIllumination`, `off` (the default) or `rayTraced`,
traces the world's indirect light in
place of the probe volume and the sky's light, under `Dlss` antialiasing on a
GPU with DLSS Ray Reconstruction
([ray-traced global illumination](lighting.md#indirect-light-ray-traced-global-illumination)).
It needs a restart as ray-traced shadows do.

### Volumetric fog

`RustyEngineProductVolumetricFog` is `off` (the default), `low` or `high`:
the resolution of the froxel grid that
lights the scene's fog medium and fog volumes
([volumetric fog](weather.md#volumetric-fog)). A software adapter or
one without compute shaders draws without it and says so in the
`RendererSettings` readout.

### Volumetric clouds

`RustyEngineProductVolumetricClouds` is `off` (the default), `low` or `high`:
the cloud layer drawn with depth, its regions as storms with their rain,
instead of as a sheet
([volumetric clouds](skies.md#volumetric-clouds)). A software
adapter draws the flat layer and says so in the `RendererSettings` readout.

### Screen reflections

`RustyEngineProductScreenReflections` is `off`, `low` (the default) or `high`:
water materials, and materials
with `MaterialRequest.ScreenReflection`, reflect what the view shows,
marched in screen space
([screen reflections](materials-and-shaders.md#screen-reflections)). A software
adapter, or a device that binds too few textures for a reflecting
material's pass, reflects the sky and probes alone and says so in the
`RendererSettings` readout.

### Specular antialiasing

`RustyEngineProductSpecularAntialiasing` (default `enabled`)
widens the standard shade stage's
specular roughness where the shading normal turns faster than a pixel, so
glossy highlights on ripples, beads and curves stop popping between pixels
([glossy highlights](materials-and-shaders.md#glossy-highlights-specular-antialiasing)).
`disabled` shades every surface with its roughness as given.

### Garment solving

`RustyEngineProductGarmentSolving` (default `disabled`) moves the skirt, robe
or cloak of the character nearest the camera as cloth, where the character
[has garments made for it](garments.md). A player can choose it in the video
options as "Cloth simulation". A device without 16-bit floats in shaders and a
software adapter draw them on their pose and say so in the `RendererSettings`
readout.

### Splat card level bias

`RustyEngineProductSplatCardLevelBias` (default `-0.5`)
is how many levels sharper (negative) or
softer than its footprint a minified splat card reads its atlas, for
every card asset: −2 to 1
([cards](splat-characters.md)). 0 is the smoothest and shimmers least;
−0.5 keeps a far figure's eyes and ink.

### Screen-space ambient occlusion

`RustyEngineProductAmbientOcclusion` turns ambient occlusion on world views
`enabled` (screen-space), `distanceField`, `rayTraced`
([ray-traced occlusion](lighting.md#contact-darkening-ray-traced-ambient-occlusion),
asked for at start as ray-traced shadows are) or `disabled` (the default);
`RustyEngineProductAmbientOcclusionStrength` scales how far it darkens the
ambient and hemisphere light: `0` draws without it, `1` (the default) is the
full occlusion. `RustyEngineProductAmbientOcclusionRadius` is how far a
surface darkens its neighbours, in world units (`0.75` by default). Direct
light, unlit materials, blended parts and the viewmodel layer are not
darkened. `engine.renderer` reports each of its passes' GPU time.

`distanceField` traces cones through coarse signed distance fields the voxel
chunks build with their meshes (8³ cells over each chunk, for chunk sizes
that are multiples of 8), so a wall darkens the floor at its foot whether or
not the wall is on screen, and a surface's occlusion does not change as the
camera turns. The fields exist only while this mode draws: selecting it
(here or through `RendererSettings`) builds every resident chunk's field and
republishes it, deselecting it drops them, and a scene whose product never
selects it pays nothing for them. It needs compute shaders; a device without them takes the
screen-space path. Only voxel chunks carry fields: static meshes and voxel
objects neither occlude nor are occluded by them. `engine.renderer` reports
the field atlas (`distanceFields`) beside the occlusion path.

### Clustered lighting

`RustyEngineProductClusteredLighting` (default `enabled`) makes each world
view bin its lights into a 16×9×24 view-frustum cluster grid in a compute
pass, so a fragment shades from its cluster's lights instead of every light
of the pass. `disabled` loops over every light; a device without compute
shaders loops regardless, a world view with no ranged light loops (there is
nothing to bin), and so does a world view with more than 63
unbounded lights (ambient, hemisphere, directional, and point or spot
lights without a range), since the global list names at most that many.
`engine.renderer` reports the clusters' light counts, the binning pass's
GPU time, and why a view looped (`lightClusters.fallback`).

### GPU culling

`RustyEngineProductGpuCulling` set to `enabled` makes each view test its
opaque parts against the frustum in a compute pass and draw the visible ones
through indirect draw arguments, so a camera move does not rebuild the
draw list on the CPU; blended parts still sort on the CPU. Scatter copies
are selected by their own GPU pass whatever this setting
([levels of detail and thinning](vegetation-fields.md#levels-of-detail-and-thinning)).
The default is
`disabled`; a device without indirect draws keeps the CPU list regardless.
`engine.renderer` reports the candidates, visible instances, batches and the cull's GPU time.

### Occlusion culling

`RustyEngineProductOcclusionCulling` set to `enabled` starts the product
with the renderer setting `OcclusionCulling` on: each world view skips the
opaque parts, scatter copies and splats hidden behind nearer opaque
geometry ([performance](performance.md#occlusion-culling),
[splat characters](splat-characters.md#devices-and-cost)). The default is
`disabled`. The player's video option and `RendererSettings.Set` apply over
it, so it stays the switch to turn the culling off.
