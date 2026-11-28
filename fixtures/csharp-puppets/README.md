# Puppets

Package-consumer fixture for [Catchlight puppets](../../docs/csharp-capabilities.md#catchlight-puppets-trial),
a trial feature.

- `content/puppets/hero_sword.clm` is puppet-studio's poselock-trio hero
  (`examples/poselock-trio/hero_sword/build/puppet.clm`, MIT OR Apache-2.0),
  with its embedded `idle`, `attack`, `recoil` and `combat_reel` clips. The
  product reads its bytes from content and creates the puppet from them.
- Two heroes stand in the scene as `Cylindrical` billboards: one facing, one
  mirrored by a negative x scale. A third is a portrait on `RenderLayer.Ui`,
  placed in the lower left of the viewport with `SetSpriteViewport`. Each is
  its own appearance, drawn by the Engine into its own 832×1024 texture, and
  loops `idle`.

```bash
RustyEngineFixtureSdkVersion=<version> RestoreAdditionalProjectSources=<feed> \
  rusty dev --project fixtures/csharp-puppets/CsharpPuppets.csproj --live-debug
```

Live-debug commands:

- `puppets.observe` is read-only: the hero's bounds, clips and params, and
  each puppet's playback (state, clip time, whether it is attacking).
- `puppets.attack <facing|mirrored|portrait> <speed>` plays `attack` once;
  the product returns the puppet to `idle` when the playback completes.
- `puppets.param <facing|mirrored|portrait> <name> <value>` sets a param
  (`windup`, `attack`, `recoil`, `breath`, `sway`); a clip that keys it plays
  over it.
- `puppets.pause <facing|mirrored|portrait> <true|false>` pauses or resumes.
- `puppets.cycle` creates and disposes a puppet, an appearance and a playback
  50 times in one call; `gpu.puppets` in the renderer readout keeps counting
  three textures.
