# C# voyage

A 30 m coaster to sail out of a cove and into weather, on
[one ocean](../../docs/ocean.md) that the hull floats on, the camera and the
buoys read, and the Engine draws.

```bash
rusty demo voyage
```

Click the view first: it takes the mouse, and with it the keys.

| Key | Does |
| --- | --- |
| W, S | engine ahead, astern; it stays where it is put |
| A, D | rudder |
| mouse | look about |
| 1 to 9, C | views: helm, astern, bow, deck, hold, round the ship, the waterline, under the keel, the headland |
| F, T | the next weather; noon or sunset |
| P, O | sail a route; touching the helm takes it back |
| R | back to the berth |

- **The passage** (P, 162 seconds) leaves the sheltered cove at noon, meets the
  open swell, and runs into a storm as the sun goes down.
- **The ship** (O, 110 seconds) goes round one coaster in a rough sea, then
  stands on its deck, in its hold, beside it as the camera sinks through the
  surface, and under its keel.

What to look at in the code:

- `CoasterLook.cs` has one `HullForm`. The planking is drawn from it,
  `Coaster.cs` floats the body by its `Cells`, and the sea stays out of its
  `Inside`. The lantern in the hold hangs plumb, so it shows the roll.
- `CoasterLook.Body` is what is solid of her, added by the calls that draw it: her
  planks, deck, hatch, ribs, bulkheads, wheelhouse, mast and lashed cargo, one
  body of about a hundred shapes. `Barrels.cs` has the four barrels in the hold:
  bodies of their own, which roll and fall over as she does.
- `Coaster.cs` sets the mass by the draft (`HullForm.At`), puts the centre of
  mass low, and drives the ship with one force and one torque a step.
- `Coastline.cs` is one height function: the drawn ground, the ocean's bed and
  what a keel runs aground on.
- `ChannelBuoys.cs` are plain capsules on the same ocean, moored to the bed.

Live-debug commands:

- `voyage.inspect` is read-only: the ship, where the barrels lie in it, the sea
  at the camera, the ocean's costs, and how long the last 512 Dynamics steps
  took.
- `voyage.play passage|ship`, `voyage.view <view>`, `voyage.helm <ahead>`.
- `voyage.weather ShelteredBay|OpenSwell|RoughSea`, `voyage.day <0 to 1>`.
- `voyage.ships <count>` puts out up to 16 coasters. `0` leaves the coast to
  the ocean alone, with no Dynamics world, to compare what each costs.
- `voyage.sea true|false` draws or hides the sea; the ships float on.
