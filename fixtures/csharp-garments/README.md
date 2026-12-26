# C# garments

Someone in a skirt and a cloak that the renderer moves as cloth
([solved garments](../../docs/garments.md)), on a walk that starts over every 27
seconds: she walks, turns, runs, wheels about, stops hard, sits down, and climbs
stairs. A friend in the same clothes stands some way off. One character at a
time is solved, the nearest, so the friend's clothes follow the pose.

```sh
rusty demo garments
```

| Key | Does |
| --- | --- |
| 1, 2, 3, 4 | watch from behind, the side, the front, a quarter |
| H | start the walk again |
| T | put her four metres to the side at once |

Escape opens the Engine's [options menu](../../docs/player-options.md), behind which
she walks on. "Cloth simulation" under Video turns the solving off and on.

Live-debug commands: `garments.play`, `garments.view <back|side|front|quarter>`,
`garments.teleport`, `garments.friend <true|false>` and the read-only
`garments.inspect`. `engine.renderer` says whose garments are solved
(`gpu.garments`) and what they cost (`garments` in `gpu.passes`).

`content/wearer.glb` is made by `derive.py` from the mage of the
[cloak comparison](../csharp-cloak-comparison/README.md) (body, texture, collar
line, idle, walk and jog) and three sitting clips of the same CC0 Quaternius
UAL1 set. The leggings, the skirt and the cloak's sheet are made there, with
what each states about being held.
