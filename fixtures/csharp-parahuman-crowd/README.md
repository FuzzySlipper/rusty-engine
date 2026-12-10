# Parahuman crowd

Ordinary packaged C# product drawing twelve [parahuman
characters](../../docs/parahuman-characters.md): seeded recipes from one
bundle, each body created with `Characters.CreateBody` at `Low` detail,
fitted to the rest of the cloak comparison's clip pack (CC0 Quaternius UAL1
clips on Mixamo joints), associated by joint names, its hips fitted by the
body's `HipsScale`, and walking.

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
