# Lighting and sky mechanism fixture

Uses only packaged `Rusty.Engine` C# APIs. Build/stage with the explicit test
SDK version and its local feed, inherited by generated child builds:

```sh
RustyEngineFixtureSdkVersion=<version> RestoreAdditionalProjectSources=<feed> \
  dotnet msbuild CsharpLightingSky.csproj -restore -t:VerifyRustyEngineAot
```

Run the staged bundle with the matching runtime pack. The rest of its debug
commands are [below](#commands).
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
the default) and erode by that detail (0 for the default),
and `lighting.clouds.region <id> <x> <z> <radius> <coverage> <darkness>` and
`lighting.clouds.region.remove <id>` a drifting storm over the layer;
`lighting.clouds.storm <id> <x> <z> <radius> <thickness> <rain> <glow>` one
tall storm of its own shape with rain under it and light within it, and
`lighting.clouds.wisps <coverage> <wisps>` a fair layer under high streaks
of ice;
`lighting.lantern <intensity>` lights a lit sprite and a sprite batch from one
atlas by an emission map, the torch and the sun out and bloom on: only the
flames stay bright, on the side the frame draws them, and calling it again
changes the intensity while the playback runs (below 0 clears them);
`lighting.torch true` then lights the iron around them;
`lighting.corridor true` shows a brick corridor 64 m long under 50 hanging
lanterns, each a ranged point light that asks for shadows, with crates and
three figures held mid-run, the torch and the sun out (`false` clears it);
nothing in it moves, and the GPU lane draws it for clustered lighting and the
shadow budget. `lighting.corridor.flicker 0.12` puts an indirect light volume
over it and has its lamps flicker by that share, as Rusty Dagger's do (0 holds
them steady): `gpu.indirectLight.bakes` in `engine.renderer` must then stand
still (#11831). `generate-corridor.py` writes its four textures, and
`content/body.glb` is the Kenney character of
`fixtures/render/assets/kenney-retro-character`;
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

## Commands

The scene is a voxel room, a retained torch light, a persistence round-trip
and two deterministic authored panoramas. `lighting.inspect`, `lighting.torch true|false`, `lighting.sky 0..1`,
`lighting.room`, `lighting.cave` (from the back wall toward the doorway),
`lighting.indirect sky|floor|off` (the probe volume over the room),
`lighting.dig <x> <y> <z>` (clear one of the room's voxels: its chunk
re-meshes and only the probe bricks around it rebake),
`lighting.follow <x> <y> <z>` (move the volume's centre),
`lighting.fog <density>` (0 turns it off),
`lighting.exposure <exposure>` (ACES filmic), `lighting.atmosphere true|false`
(height fog, sun haze, disc and halo), `lighting.panorama` and
`lighting.torch.flame true|false` (a fire by the wall: a soft additive flame
flipbook, soft additive embers and soft alpha smoke, with the camera on it;
`lighting.torch.softness 0` gives them hard depth edges again and 1 the
authored softness; [particle bursts](../../docs/csharp-lifecycle.md#particle-bursts)
describes the two options), `lighting.facets true|false` (a welded
low-poly sphere and the fixture's low-poly tree twice: their authored smooth
normals on the left, the flat-shading material on the right, by the torch),
and `lighting.wind <strength>` (the tree under a material with a wind bend,
a clump of grass cards whose vertex alpha weights their flutter, and a
banner a product displace stage (`content/wave.wgsl`) waves, with the
camera on them; 0 stills the wind, below 0 clears the scene),
`lighting.water 3|2|1|0|-1` (a dual-contoured sand bank sloping into a water
slab with a cube pier, seen from the bank under the sun: 1 the water
feature with the fixture's foam and ripple textures, 2 the same water
absorbing and refracting the sand behind it, 3 an opaque glossy ice slab
reflecting through `ScreenReflection`, 0 the same slab as a plain
blended material, below 0 clears the scene),
`lighting.reflections off|low|high` (the renderer's screen
reflections: the bank and the pier in the water or the ice), and
`lighting.vertexocclusion <strength>` (the room's cube vertices darkened by
the voxels around them, with the camera on the room's far corner), and
`lighting.flash <strength> <shimmer>` (an image effect from
`content/flash.wgsl`),
`lighting.precipitation <drops> <shape> <pixelSize>` (rain, shape 0, or snow,
shape 1, around the camera, as hard blocks of that many pixels or smooth at 0;
none in the room under its roof),
`lighting.wetness <wetness> <puddles>` (the room's surfaces wet after rain),
`lighting.frozen <frozen>` (their puddles frozen, keeping the wetness in
force),
`lighting.snow <amount> <texels per metre>` (snow on the mesa and the open
ground, none on the room's floor under its roof),
`lighting.clouds <coverage>` (a drifting cloud layer over the panorama, with
the camera up toward it; 0 clears it, and `lighting.sky` moves the sun that
lights it from noon to dusk),
`lighting.moon <phase> <radiance>` (the moon beside the sun, with the
camera up toward it; radiance 0 takes it away),
`lighting.stars <limit> <spin>` (the star field from
`content/sky.stars.json` with its band, to that limiting magnitude, turned
that many degrees about a pole 40° up, with the camera on the pole; a limit
below -30 takes it away),
`lighting.twilight <elevation> <radiance>` (the sky's sun apart from the
ground's light at that elevation, below the horizon when negative, its disc
blooming at that radiance, over clouds lit through an 8° twilight;
`lighting.atmosphere true` restores the light's sun),
`lighting.backdrop <scale>` (ranges ringing the room 1.5 to 6 km out, a
heightfield mesh, and a dual-contoured mesa, drawn behind the world at
1:`scale` and seen out of the doorway; 0 removes them), with
`lighting.backdrop.shadows <enabled>` (the sun's shadow over them, under
`lighting.shadows`).
`generate-particles.py` regenerates its three authored sprites and
`generate-water.py` the foam and ripple textures.
`lighting.sky` also moves the fixture's sun from noon at 0 to a low dusk sun
at 1.
