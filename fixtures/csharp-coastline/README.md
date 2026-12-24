# C# coastline

One coast with everything outdoors on it at once: a ship runs before a storm
into the lee of a headland and anchors in a cove. Whoever is aboard walks to
the bow and climbs down into the hold and up again while she rolls, jumps over
the rail, climbs onto a small raft, comes up through the surf, fells a tree
that rolls into the sea and floats out to the ship, and walks through the woods
to a bluff that looks back over it all.

```bash
rusty demo coastline
```

Click the view first: it takes the mouse, and with it the keys. J then makes
the whole trip by itself, by the same route each time, in one shot of some six
minutes. By hand:

| Where | Key | Does |
| --- | --- | --- |
| anywhere | mouse | look about |
| | J, R | the trip; back to the wheel in the storm |
| | T | a storm, or a clear evening |
| at the wheel | W, S and A, D | engine ahead, astern; rudder |
| | G | let the anchor go, or weigh it |
| | E | leave the wheel, or take it standing beside it |
| on foot | W, A, S, D and Space | walk and jump, over the rail too |
| | E | take hold of a ladder: in the hatch, on the ship's port side, or the raft's edge |
| on a ladder | W, S | up and down |
| | Space, E | jump off; let go |
| in the water | W, A, S, D and Space, C | swim, up and down |
| ashore | F | fell the tree ahead, away from you |

What to look at in the code:

- `Land.cs` is one function of a place. The [drawn ground](../../docs/heightfield-terrain.md),
  the ground that collides, the [sea's bed and shelter](../../docs/ocean.md)
  and the [trees](../../docs/vegetation-fields.md) are readings of it, so the
  waterline lies where the beach meets the sea.
- `Weather.cs` has one wind. It raises the sea, drives rain and clouds, bends
  trees and grass, fills the flags and pushes the ship and what floats; all of
  it turns together as the storm passes. The storm is a cloud region: it builds
  on the horizon up the wind, rain hanging under it, and comes in overhead.
- `Timber.cs` turns a tree of the woods into a body: `RemoveCopies` takes the
  standing one, a tapering bole with its boughs falls in its place, and it
  floats at the draft its own density gives. A dead tree's stubs snap off as it
  lands and lie about as bodies of their own. It meets the ship's planks where
  they are drawn: both are bodies made of
  [several shapes](../../docs/rope-physics.md#bodies-made-of-several-shapes).
- `Chain.cs` and `Helm.cs` hold the ship by the weight of her chain, as an
  anchor does.
- `Watcher.cs` is whoever is aboard, moved by the Engine's
  [character steps](../../docs/csharp-lifecycle.md#character-steps) from the wheel to the
  bluff. The world steps first and they step after it, so they meet the deck
  where it now is; what they give the bodies they touch goes into the world's
  next step. The view leans with a little over half of what the deck does.
- `Gangway.cs` knows the places about the ship and the ways between them.
- `Raft.cs` is six logs on a tether in the cove. It dips under the weight of
  whoever climbs over its edge, and tilts to the side they stand on.
- `Journey.cs` is the trip. It goes on when each thing is done, not by the clock.
- The ship is the [voyage](../csharp-voyage/README.md)'s and the trees are the
  [forest](../csharp-forest/README.md)'s: the project compiles their files.

Live-debug commands:

- `coastline.inspect` is read-only: the trip, the ship, the felled tree, the
  weather, the sea at the eye, and how long the last 512 Dynamics steps and
  character steps took.
- `coastline.journey`, `coastline.restart`.
- `coastline.feature <name> true|false` switches one feature: Sea, Ground,
  Trees, Ship, Tower, Flags, Rain, Clouds, Mist, Shadows, Reflections,
  Occlusion, Rays, Mirrors or Bounces. The last four start off unless the
  game is staged with them, and `coastline.inspect` lists what is off.
- The last three need a GPU that
  [can trace rays](../../docs/lighting.md#ray-traced-direct-light), and one of
  their settings in the environment when the game is staged:
  - Rays bring direct light in place of shadow maps
    (`RustyEngineProductRayTracedDirectLight=enabled`).
  - Mirrors show in the water what the view does not
    (`RustyEngineProductRayTracedReflections=enabled`).
  - Bounces light the cliff and the hull from the sea and the sand
    (`RustyEngineProductGlobalIllumination=rayTraced`). They need an RTX card
    with DLSS, which smooths the picture while they are on.
- `coastline.stand <x> <z> <bearing>`, `coastline.walk <x> <z>`,
  `coastline.fell <x> <z> <radius> <bearing>`, `coastline.anchor`.
- `coastline.go <place>` walks and climbs to a place aboard: Helm, DoorInside,
  DoorOutside, SideAft, SideMiddle, Rail, HatchCorner, HatchHead, Mast, Bow,
  HoldFoot, HoldMiddle or HoldAft. `coastline.jump` jumps.
- `coastline.look <x> <y> <z> <atX> <atY> <atZ>` holds the camera, and
  `coastline.free` lets it go.
- `coastline.weather <hour 0 to 1> <storm 0 to 1> <windX> <windZ>`.

`generate-ground.py` writes the ground's pictures.
