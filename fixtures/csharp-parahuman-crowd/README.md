# Parahuman crowd

Ordinary packaged C# product drawing twelve [parahuman
characters](../../docs/parahuman-characters.md): seeded recipes from one
bundle, each body created with `Characters.CreateBody` at `Low` detail,
fitted to the rest of the cloak comparison's clip pack (CC0 Quaternius UAL1
clips on Mixamo joints), associated by joint names, its hips fitted by the
body's `HipsScale`, and walking, clothed and with eyes.

`content/` is not committed. The build copies `mage.clips.glb` into it from
`../csharp-cloak-comparison/content`; copy an Asset Studio
`studio export-parahuman-data` bundle into `content/parahuman/` (its
`manifest.json` at `content/parahuman/manifest.json`) before staging.

```sh
RustyEngineFixtureSdkVersion=<version> RestoreAdditionalProjectSources=<feed> \
  rusty dev --project fixtures/csharp-parahuman-crowd/CsharpParahumanCrowd.csproj --live-debug
```

Live debug commands:

- `crowd.inspect` lists each character's recipe key, height and hips
  scale, and what the last build cost.
- `crowd.build <seed> <textureSize> <medium>` rebuilds the crowd from
  seeds `seed` to `seed + 11`, with a composited skin texture of that side
  (0 for the skin tone alone) and at `Medium` detail when `medium` is true.
- `crowd.portrait <seed> <textureSize> <mood> <speech>` replaces the crowd
  with one `Medium` body standing in the pack's rest, the camera close on
  its face, and
  plays its face as a portrait (`Characters.SetPortrait`) in `mood`
  (`neutral`, `happy`, `stern`, `surprised`, `angry` or `wink`), blinking,
  and talking at `speech` (0 silent to 1).
- `crowd.beard <seed> <textureSize> <beardId> <tintHex> <mood> <speech>`
  shows one `Medium` body wearing a tintable 3D beard piece from the bundle
  with `tintHex` applied, standing in the pack's rest, close up.
- `crowd.speech <level>` sets the portrait's speech level.
- `crowd.gaze <index> <yaw> <pitch>` turns character `index`'s eyes `yaw`
  degrees to its left (negative: right) and `pitch` up from its head
  (`Characters.SetGaze`), clamped to the bundle's eye limits.
- `crowd.hero <seed> <textureSize> <cloakTexture>` replaces the crowd with
  one walking `Medium` adventurer wearing the garments-index texture
  `cloakTexture` (such as `amiga-nordic-fur`) as a soft cloak: the body is
  built with `SoftSlots = "cloak"`, and once it is posed its cloak is read
  with `Characters.ReadSoftGarment`, made a `SoftBodies` surface held to the
  body's joints, and drawn with `Characters.CreateSoftGarmentMaterial`.
