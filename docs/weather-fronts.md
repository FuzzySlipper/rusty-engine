# Weather from fronts

`engine.Weather` is the weather a game's fronts bring, as the hills shape it. It
rains more on the slope that faces the wind and less behind the ridge, cloud
stands over the climb, fog lies in the valleys after a clear night, and the ground
is wet where it rained and dry where it did not. The sky, the wet ground and the
fog on the land are drawn from it, and the game asks the same weather about any
place at any hour, so a forecast agrees with the weather that comes.

Nothing is simulated or remembered. The weather follows from the fronts, the land
and the hour alone, so a clock can jump, and a save holds none of it.

```csharp
engine.Weather.SetLand(new WeatherLandRequest(cornerX, cornerZ, Cell: 512, width, depth, heights));
engine.Weather.SetFair(WeatherFair.Mild with { Wind = new(4, 0) });
engine.Weather.SetFronts(tracks);                              // when they change
engine.Weather.SetClock(new(hours, HoursPerSecond: 1.0 / 120)); // when it is set or its pace changes
engine.Weather.Show(session, fogColor);

WeatherAir there = engine.Weather.Ask(town.X, town.Z, hours + 6);
```

Places and heights are in the world, in metres, x and z over the ground: not in a
[session's scene](world-streaming-contract.md), whose origin moves. Hours are the
game's own, 24 a day with the sun highest at 12, on for any number of days.

## What the game gives

- **Fronts.** A front is a disc of weather on its way: where its centre is at
  `BornHours` and every `StepHours` after, how strong it is at each of those
  points, its `Radius`, and the share of that it is at full strength in (`Core`).
  `Brings` says what comes with it: cloud, rain in millimetres an hour over flat
  land (1 is light, 5 heavy), a bank of fog, a gust on top of the fair wind, warmth.
  Lay them down ahead as far as the game wants to forecast.
  `SetFronts` takes all there are in place of those before. Leave out only those that
  have not touched the parts drawn or asked about since 16 hours before the hour
  of interest, for the ground is still wet from them.
- **Fair weather**, the air between fronts: a little cloud, a wind, a temperature,
  and `ValleyFog`, how thick the fog of a clear night grows (0: none).
- **Land.** The mean height of cells of 512 to 1000 metres, once, as wide as the
  world is or as the game cares. Past its edges, and without any, the world is a
  flat sea and the fronts' weather comes as they bring it. A worker works out what
  it does to the air for 16 winds: about half a second for 400 × 400 cells and two for
  800 × 800. The scene draws no weather until then, and `Ask`
  waits for it; `Read().LandReady` says when.
- **The clock.** `SetClock` says what hour it is and how many pass in a second.
  The Engine counts on from there with presentation time, so call it when the
  clock is set, stops, or goes at another pace, not each update. A clock set to
  another hour or pace is drawn as soon as a worker has made its maps.

## What it answers

`Ask` gives the weather at places at one hour of the past, now, or to come:

| Field | Is |
| --- | --- |
| `Rain`, `Snow` | millimetres an hour of water, and the share of it that falls as snow; a millimetre is about a centimetre of snow |
| `RainShare` | what falls here for 1 of the fronts' own: 2 on a slope in the wind, 0.4 behind a ridge |
| `Cover`, `Kind`, `Base`, `Top`, `Darkness`, `High` | the cloud over the place |
| `Fog`, `FogTop` | how much a metre of fog takes of the light, and how high it reaches |
| `Wind`, `Warmth`, `Temperature` | near the ground |
| `Wet` | how wet the ground is, 0 to 1 |

A thousand places at one hour take some milliseconds, and one place a few
hundredths of one: ask about a town a few times an hour of the game's, not each update.
Snow that lies is the game's to count, from `Rain` and `Snow`; the Engine draws it
with [`SetSnow`](weather.md#snow-cover).

What goes on about the player follows from an ask at the camera: [rain or snow
that falls](weather.md#precipitation), the [wind](weather.md#wind) in the trees,
the sound of it, and the weather a [voxel place](voxel-places.md#the-weather-outside)
stands in:

```csharp
WeatherAir here = engine.Weather.Ask(eye.X, eye.Z, hours);
engine.VoxelPlace.SetWeather(house, new(here.Wind.X, 0, here.Wind.Y), indoors - here.Temperature, here.Rain);
```

## What it draws

`Show` puts the weather into the scene and keeps it there as the camera and the
session's origin move; `Hide` takes it out. While it is shown:

- **The clouds** take their cover, kind, heights, darkness and rain from it, out to
  160 km each way, finer within 40 km. `CameraView.SetClouds` still says how they look
  (their `Scale`, `Drift`, light and [volumetric](skies.md#volumetric-clouds) shape),
  and there are none without it. A [cloud region](skies.md#cloud-regions) that is a
  thunderstorm keeps its own tower and glow, and its rain comes from the
  fronts; other regions are left out.
- **Lightning** in a front's storm is a
  [light within the clouds](skies.md#lights-within-the-clouds), set for a few frames
  where the game's storm is. Fronts say nothing of it: when and where it strikes is
  the game's.
- **Wet ground.** Surfaces are as wet as the ground under them is there, in place of
  `SetWetness`'s one `Wetness`. Its `Puddles` and `Frozen` still say what stands on
  wet ground, and [what stays dry](weather.md#wet-surfaces) under a roof does.
- **Fog on the land** lies over everything drawn and thins out over the 30 metres
  under its top. It takes the distance fog's colour, or the one given to
  `Show` while the scene has none.

The scene goes over from one weather to the next every four seconds, or sooner
where the clock runs faster than a quarter of an hour in that. A worker makes each,
about the primary view's camera.

Fronts, fair weather or land that are set are gone over to in the same way. The weather on
its way is drawn first, so the new is seen whole after 8 to 12 seconds, while `Ask` answers
with it at once. Weather that is set outright, as from a menu or by a story, can be drawn as
soon as a worker has made its maps:

```csharp
engine.Weather.SetFronts(tracks);
engine.Weather.SetFair(fair);
engine.Weather.DrawAtOnce(); // the clouds, the wet ground and the fog, once, also while the clock stands
```

```csharp
// A strike in the storm of a front, for the few frames `flicker` lasts.
engine.CameraView.SetCloudLight(new(Id: 1, Center: new(storm.X, storm.Y), Reach: 4000,
    Color: new Vector3(1.3f, 1.5f, 2f) * flicker));
engine.CameraView.RemoveCloudLight(new(1));
```

`fixtures/csharp-weather-fronts` (`rusty demo weather-fronts`) shows a day of it.

## What it costs

On the worker, a Ryzen AI Max 395: 21 ms for the finer map and 18 ms for the coarser,
every four seconds, and 1 to 3 ms where the camera only moved on. The land's part takes 17 MB
for 400 × 400 cells and 69 MB for 800 × 800. The maps take 2 MB of graphics memory.

On the graphics card at 1920 × 1080 the clouds cost what they do from regions. The fog on the
land adds 0.16 ms to the `finish` pass seen from in it and 0.35 ms from five kilometres up on an
RTX 3090, 0.3 ms from there on a Radeon 8060S, and nothing where no fog lies on the map. The
wet ground is read once a lit pixel, in `world`.

`engine.renderer` reports the maps drawn as `gpu.weatherMap`, and why where a device
cannot hold them (it must bind 3 MiB at once): the scene's own cloud layer
and wetness are drawn then. `Weather.Read` says the hour drawn and what the worker took.
It is the same on a server, where only `Ask` matters.
