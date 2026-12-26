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
| `coastline` | sea, ship, terrain, woods and weather in one unbroken trip, with a tree felled into the water | [csharp-coastline](../fixtures/csharp-coastline/README.md) |
| `ocean` | the drawn sea against the sampled one; the shore, half under water, dry inside a hull | [csharp-ocean](../fixtures/csharp-ocean/README.md) |
| `forest` | thousands of trees, their cards and shadows, long views | [csharp-forest](../fixtures/csharp-forest/README.md) |
| `corridor` | voxel bodies breaking and falling, as meshes or volumes | [csharp-voxel-bodies](../fixtures/csharp-voxel-bodies/README.md) |
| `rockfall` | boulders blown out of a smooth voxel cliff: they fall, crack and settle with its surface | [csharp-rockfall](../fixtures/csharp-rockfall/README.md) |
| `cubes` | detail in small cubes on textured surfaces, inside and in open country: faces by the million, memory over visits, pieces that break off | [csharp-cube-look](../fixtures/csharp-cube-look/README.md) |
| `objects` | furniture of small cubes: a room of sixty-seven things that are shot, kicked, tipped, burnt and dropped with the floor under them | [csharp-cube-objects](../fixtures/csharp-cube-objects/README.md) |
| `impacts` | things of eight materials that sound as they hit, scrape, roll and break, a brick wall that comes down, a house that echoes, a panel to tune each material by ear, and the [options menu](player-options.md) with every part of it | [csharp-impacts](../fixtures/csharp-impacts/README.md) |
| `board` | the Engine's tweens on a small board, and an [options menu](player-options.md) in a game's own look without the parts the game does not have | [csharp-tweens](../fixtures/csharp-tweens/README.md) |
| `smoke` | smoke and heat that keep to rooms, doors and holes, drawn in fog; a wall warm on one half and cold on the other | [csharp-smoke-house](../fixtures/csharp-smoke-house/README.md) |
| `fire` | fire that spreads: a house that smokes, chars and comes down, a dry field with a front the wind drives, burning trees | [csharp-fire](../fixtures/csharp-fire/README.md) |
| `weather-house` | a cottage in the weather: a chimney's smoke that drifts off, wind in at one door and out at the other, rain through a shot roof | [csharp-weather-house](../fixtures/csharp-weather-house/README.md) |
| `weather-fronts` | a front that crosses a ridge: cloud over the climb, rain on one side of it, fog in the valleys at dawn, wet ground, and a forecast to check against it | [csharp-weather-fronts](../fixtures/csharp-weather-fronts/README.md) |
| `soft-ground` | ground that takes marks: a man, a horse and a cart through snow, mud and sand, and snow that fills their marks | [csharp-soft-ground](../fixtures/csharp-soft-ground/README.md) |
| `skirmish` | black-powder smoke over two firing lines and a battery; sparks, embers, dust, chips, leaves and splashes with what causes them | [csharp-skirmish](../fixtures/csharp-skirmish/README.md) |
| `blast` | a charge in one room of a house of stone, boards and glass: the front through the door and round a pillar, windows and walls that go, things, smoke and flames driven along; as pressure from above | [csharp-blast](../fixtures/csharp-blast/README.md) |
| `flood` | water that stacks, falls and goes through holes; crates afloat, someone who swims, a tank kept and built again | [csharp-flood](../fixtures/csharp-flood/README.md) |
| `city` | 47,000 parts in few materials, 1,200 lamps by day and lit, a sun that turns, things that move without a shadow | [csharp-city](../fixtures/csharp-city/README.md) |
| `townsfolk` | splat characters: many at once, on a pixel grid, lit, close up and far, coming and going | [csharp-townsfolk](../fixtures/csharp-townsfolk/README.md) |
| `crowds` | hundreds who walk round one another: a market, a jam at a door, a panic, a company in ranks | [csharp-crowds](../fixtures/csharp-crowds/README.md) |
| `reacting-room` | one small room that burns, floods and blows up: the least a product needs for all of it, and the example of [a world that reacts](reacting-worlds.md) | [csharp-reacting-room](../fixtures/csharp-reacting-room/README.md) |
| `quarter` | everything at once: fire, smoke, water, a blast, weather, loose things and a crowd in one town quarter, each acting on the others | [csharp-quarter](../fixtures/csharp-quarter/README.md) |
| `garments` | a skirt and a cloak moved as cloth: walking, turning, running, sitting, on stairs | [csharp-garments](../fixtures/csharp-garments/README.md) |
| `lighting` | lamps, shadows, indirect light, sky, clouds, fog, water, weather | [csharp-lighting-sky](../fixtures/csharp-lighting-sky/README.md) |
| `heightfield` | terrain streaming in under a flight, layers, snow, decals, the backdrop | [csharp-heightfield](../fixtures/csharp-heightfield/README.md) |
| `river` | simulated water rising and falling | [csharp-water-field](../fixtures/csharp-water-field/README.md) |
| `meadow` | grass and bushes in wind and rain, smooth voxel ground | [csharp-voxel-scatter](../fixtures/csharp-voxel-scatter/README.md) |
| `landscape` | voxel ground streaming in for kilometres, the world's origin moving along, bounced light that follows, a tunnel | [csharp-voxel-landscape](../fixtures/csharp-voxel-landscape/README.md) |
| `distance` | coarse meshes of far voxel chunks | [csharp-voxel-lod](../fixtures/csharp-voxel-lod/README.md) |

Each demo's README lists its keys and live-debug commands.

While `main` is ahead of the newest pair, a demo may use what that pair lacks.
One changed since the pair was built then runs as it stood at the pair's
commit, which the command says; `--here` runs the checkout's all the same.

## Comparing two Engine versions

```bash
cargo run --release -p render-verify --bin rusty-gpu-lane -- demos \
  --baseline <pair> --candidate <pair> --out <directory>
```

A pair is an installed version (`rusty demo voyage --pair <version>` installs a
published one) or a directory from `scripts/gpu-lane-pair.sh`, for a commit that
is not published. `--demo voyage` or `--demo voyage/ship` (repeatable) plays
some of them, and `--repeats N` sets how often each side plays, 3 by default.

Every demo has plays in `fixtures/demos.json`: the commands that start one,
cues along the way, and the moments whose pictures are compared. A play runs
on [held time](playtest-inspection.md) from the same step, so both versions
show the same moments. It draws the frames a player would see, at 1920×1080, so
auto exposure adapts and fog and clouds build up as they do in a window. Before
the first frame and at each moment it waits until every shader, texture and mesh
is ready, so nothing is missing from a picture on a slow machine. The
pictures compared are lossless [captures](presentation-capture.md) of the
moments, without temporal anti-aliasing. `report.md` first says what got slower or looks different, then gives
for every moment:

- **Changed**: the share of pixels that differ. A play that does not repeat
  exactly is judged above its own noise, as in
  [the GPU lane](verification.md#the-gpu-lane).
- **Frame** and **update**: wall milliseconds to draw a frame and to advance the
  world to it, medians since the moment before; and the **slowest** of each.
  The slowest frame is the one that is slow in every repeat, so a stall that
  one run had is not it. `report.json` says how far into the play it was.
- **GPU**: the renderer's pass medians. Every pass is in `report.json`, and one
  that got slower is named at the top.
- **Memory** and **card memory**: what the program holds at the moment, on Linux,
  the card's where its driver tells (AMD and Intel). Nothing judges them. A leak
  shows as growth that does not end, as over the visits of `townsfolk/trips`;
  one reading alone can be far off.

Wall times need a machine with nothing else on it. GPU times need the graphics
card alone, and at least two repeats. The pictures hold on a busy machine, but
for the river's: its water runs on a worker in steps that follow the wall
clock, so 0.2 to 3% of its pixels differ between two runs of one version. So
does the smoke of the weather house while its doors are open: up to 4%.

It exits 0 when nothing got slower or looks different, 1 when something did
(with `review-prompt.md`, as the lane writes) and 2 when the candidate could
not play. A pair too old to build a demo plays it as it stood at its own
commit, which the report says: then a difference may be the demo's.

## Adding a demo

A demo is a packaged C# product under `fixtures/`, on held time the same at
every run, with its line in the table above and its entry in
`fixtures/demos.json`: at least one play, whose moments each show something the
Engine could get wrong. Play it on one pair as both sides first: what then
differs is the demo's own noise. What comes from a game is copied once, its
source commit named in the code, and never its data.

## What no demo shows

These still need a game:

| To see | Game |
| --- | --- |
| Splat characters by the dozen, each its own asset, opened and let go as they are met | Rusty Dagger |
| A game's own mix: its update, its UI and its sounds beside the frame | both |
