# C# ocean

Package-consumer fixture for [oceans](../../docs/ocean.md). A sea runs onto a
beach. Eight buoys stand on the heights the product samples each update,
painted white above their waterline and red below it. Where the drawn sea is
the sampled one, the water meets each buoy where the paint changes.

```bash
RustyEngineFixtureSdkVersion=<version> RestoreAdditionalProjectSources=<feed> \
  rusty dev --project fixtures/csharp-ocean/CsharpOcean.csproj --live-debug
```

Live-debug commands:

- `ocean.inspect` is read-only: the sea's state and the water under the camera.
- `ocean.view deck|high|shore|lens|under` places the camera. `deck` rides the
  waves and `lens` is half under water.
- `ocean.sea ShelteredBay|OpenSwell|RoughSea` brings up another sea over 20
  seconds.
- `ocean.water Temperate|Tropical|Silty <foam>` changes the look.
- `ocean.show true|false` draws or hides the sea.

`engine.renderer.gpu.passes` and `gpu.ocean` in the renderer's inspection
report its cost ([what drawing costs](../../docs/ocean.md#what-drawing-costs)).
