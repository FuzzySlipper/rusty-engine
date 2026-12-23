# C# city

A market town to walk through by day or by lamplight: 1,400 houses from 400
meshes along twenty streets, with barrels, crates and fences about them and a
lamp at most doors. One seed makes it, the same every time.

It stands in for a Daggerfall city in Rusty Dagger, whose cost was many parts
in few materials under many ranged lamps. The shape of the work is Dagger's (the
code names the source of each piece); no building, texture or number of
Daggerfall's is here.

```bash
rusty demo city
```

| Key | Does |
| --- | --- |
| W, A, S, D, shift, mouse | walk, run, look; nothing stops you |
| 1, 2, 3 | the street, the market, over the roofs |
| P | walk through the town, 98 seconds |
| T | noon or night |
| L | the lantern in your hand |

What costs what:

- **Lamps** (`Town.Light`). By day they stay in the scene and give nothing, so
  what they cost at noon is the renderer finding that out.
- **Parts.** Nearly all are behind the first houses from the street, and in
  sight from the roofs.
- **Signs** swing in every update and cast no shadow: they should redraw none.
- **The lantern** is posed in every update though it is put away: it should
  have nothing listed again.
- **The sun** turns by a twentieth of a degree a second, each time redrawing its
  shadow.

Live-debug commands:

- `city.inspect` is read-only: parts, meshes, materials, lamps, the hour.
- `city.walk`, `city.view street|market|roofs`, `city.hour <0 to 24>`,
  `city.clock <rate>` (0 stops the sun).
- `city.rig true|false` and `city.signs true|false` turn those costs on and off.

`generate-textures.py` writes the textures and the skies.
