# Rendering demos

Scenes to look at and to measure the renderer with, kept in this repository so
Engine work seldom needs a game. Each is an ordinary packaged C# product under
`fixtures/`, listed in `fixtures/demos.json`.

From anywhere in this checkout, on Linux or Windows:

```bash
rusty demo voyage
```

This builds the demo from the checkout on the newest published pair and opens
it in a window with live debug on. `rusty demo` alone lists them. `--pair
<version>` runs another published pair, and any `rusty dev` option may follow
the name, as `--output stream --headless`. It needs the .NET SDK and a `rusty`
that has the command ([installing it](csharp-distribution.md)).

| Demo | Use it for | Source |
| --- | --- | --- |
| `voyage` | the sea and what floats on it, a sky from noon to a storm at sunset, a ship's hold | [csharp-voyage](../fixtures/csharp-voyage/README.md) |
| `ocean` | the drawn sea against the sampled one; the shore, half under water, dry inside a hull | [csharp-ocean](../fixtures/csharp-ocean/README.md) |
| `forest` | thousands of trees, their cards and shadows, long views | [csharp-forest](../fixtures/csharp-forest/README.md) |
| `corridor` | voxel bodies breaking and falling, as meshes or volumes | [csharp-voxel-bodies](../fixtures/csharp-voxel-bodies/README.md) |
| `lighting` | lamps, shadows, indirect light, sky, clouds, fog, water, weather | [csharp-lighting-sky](../fixtures/csharp-lighting-sky/README.md) |
| `heightfield` | terrain streaming in under a flight, layers, snow, decals, the backdrop | [csharp-heightfield](../fixtures/csharp-heightfield/README.md) |
| `river` | simulated water rising and falling | [csharp-water-field](../fixtures/csharp-water-field/README.md) |
| `meadow` | grass and bushes in wind and rain, smooth voxel ground | [csharp-voxel-scatter](../fixtures/csharp-voxel-scatter/README.md) |
| `distance` | coarse meshes of far voxel chunks | [csharp-voxel-lod](../fixtures/csharp-voxel-lod/README.md) |

Each demo's README lists its keys and live-debug commands.
