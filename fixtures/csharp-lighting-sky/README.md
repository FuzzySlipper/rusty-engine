# Lighting and sky mechanism fixture

Uses only packaged `Rusty.Engine` C# APIs. Build/stage with the explicit test
SDK version and its local feed, inherited by generated child builds:

```sh
RustyEngineFixtureSdkVersion=<version> RestoreAdditionalProjectSources=<feed> \
  dotnet msbuild CsharpLightingSky.csproj -restore -t:VerifyRustyEngineAot
```

Run the staged bundle with the matching runtime pack. Debug commands and the
bounded proof contract are in [lighting and skies](../../docs/lighting-and-sky.md).
`generate-skies.py` regenerates the two small authored PNG fixture panoramas,
and `generate-particles.py` the torch's flame flipbook, ember and smoke sprites
and the lantern's two-frame atlas and emission map.
`content/tree.glb` is rusty-craftsurvive's normalized low-poly broadleaf tree
(`content/map-models/broadleaf.glb`, a Tripo generation recorded in that
repository's `content/map-models.sources.json`), the flat-shading pair's prop
(`lighting.facets`) and the tree the wind bends (`lighting.wind`).
`content/wave.wgsl` is the banner's product shader: a displace stage that
waves the card from its pole edge by the scene's wind. `content/moss.wgsl`
mosses two spheres (`lighting.shader true`): the next update opens it and its
`SWAY` keyword variant for the first time and makes their materials, and
`lighting.shader.readout` reports the milliseconds that update spent in those
calls and how many updates passed before the renderer, compiling the shader on
its workers, drew them. `generate-water.py`
regenerates `content/foam.png` and `content/ripples.png`, the shore's foam
mask and ripple normal map (`lighting.water`; `lighting.water 2` absorbs and
refracts the sand, `lighting.water 3` freezes it into an opaque glossy slab
that reflects through its material's `ScreenReflection`, and
`lighting.reflections off|low|high` sets how both mirror the bank and pier).
`lighting.volumetric off|low|high` sets the volumetric fog setting,
`lighting.fog.medium <density> <anisotropy>` the fog medium, and
`lighting.fog.volume <id> <x> <y> <z> <radius> <density> <glow>` and
`lighting.fog.remove <id>` a drifting, glowing fog volume;
`lighting.clouds.pixels <coverage> <metres> <steps> <degrees per second>` draws
the layer in world-anchored cells of that side and that many shades, turning
the camera to show they hold;
`lighting.clouds.volumetric off|low|high` draws the cloud layer raymarched,
`lighting.clouds.edges <coverage> <sharpness> <erosion>` a 2 km
cumulonimbus layer whose volumetric rims rise at that edge sharpness (0 for
the default) and erode by that detail (0 for none),
and `lighting.clouds.region <id> <x> <z> <radius> <coverage> <darkness>` and
`lighting.clouds.region.remove <id>` a drifting storm over the layer;
`lighting.lantern <intensity>` lights a lit sprite and a sprite batch from one
atlas by an emission map, the torch and the sun out and bloom on: only the
flames stay bright, on the side the frame draws them, and calling it again
changes the intensity while the playback runs (below 0 clears them);
`lighting.torch true` then lights the iron around them;
`lighting.moon <phase> <radiance>` puts the moon in the sky beside the sun;
`lighting.moons <degrees per second> <frame>` shows two moons: a large one in
slot 0 drawing that frame of `content/moon-phases.png` with nearest filtering,
and a small plain blue one in slot 1 crossing in front of it (0 clears them);
`lighting.stars <limit> <spin>` draws the star field (`content/sky.stars.json`
with the `content/band.png` band, both from `generate-stars.py`) to that
limiting magnitude, turned about its pole;
`lighting.twilight <elevation> <radiance>` places the sky's sun apart from the
ground's light (below the horizon when negative), its disc blooming at that
radiance, over clouds lit through an 8° twilight; the panel behind
the "Video options" button is the Engine's video options panel with one
option of the fixture's own.
The fixture owns the supplied clock value and source light descriptor; Engine
owns rendering, light sampling, scene persistence primitives and GPU resources.
