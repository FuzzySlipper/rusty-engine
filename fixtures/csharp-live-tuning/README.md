# C# live tuning

Package-consumer fixture for live tuning: [live loose
content](../../docs/csharp-product-project.md#live-loose-content), the
[content source](../../docs/csharp-product-project.md#content-source) and the
[tunables panel](../../docs/playtest-inspection.md#tunables-panel). A marker
cube stands on a floor; `content/tuning/marker.json` sets its size, height,
colour, spin and the floor's shade.

- The project declares `tuning` live, so under `rusty dev` an edit to that
  file reaches the running product as `ProductUpdate.ContentChanges` and the
  marker follows, with no runtime replacement. `content/notes.txt` is not
  declared: editing it restages the whole Product.
- The page mounts the developer shell with the tunables panel (over the
  product's `TunablesDebugModule`) and the scene tree; F3 toggles it.
  Each control applies live; Save writes the changed values into
  `content/tuning/marker.json` (and its staged copy) as one-line edits, and
  Reset sets them back from the file.

```bash
export RustyEngineFixtureSdkVersion=<pair-version>
dotnet restore CsharpLiveTuning.csproj --source /path/to/pair/sdk-feed
/path/to/pair/runtime-pack/bin/rusty dev --live-debug \
  --project CsharpLiveTuning.csproj --runtime /path/to/pair/runtime-pack
```

Live-debug commands, beside the panel's `tunables.*` and the Engine's
`engine.content.source.*`:

- `livetuning.observe` is read-only. It reports the applied tuning, the
  reloads the product took, the last change, a name for this product
  instance, which a runtime replacement would change, and the SHA-256 the
  Engine states for the tuning file it holds (the one staging wrote; compare
  it with `sha256sum` of the staged copy).
- `livetuning.source.size SIZE` saves a marker size through the C#
  ContentSource service and applies it.

Tuning without a page, with the module's commands:

```text
tunables.set-many marker.size=1.2,marker.color=teal,floor.shade=0.4
tunables.diff
tunables.save tuning/marker.json <sha256 from the diff>
```
