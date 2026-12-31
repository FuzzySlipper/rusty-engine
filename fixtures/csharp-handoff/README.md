# Two villagers hand something over

A packaged C# product in which two people of one [crowd](../../docs/crowds.md)
walk to where both can stand, face one another, pass a cup from hand to hand
and go on. Barrels come and go while they walk; one may be late, decline or
stand too far off. The cup is one object, and it is never in two hands' care.
A foot that is on the ground does not move.

## Content

The people are Worlds Chaos' and the hands' clips are made from Asset Studio's
standing takes; neither is committed. With numpy, from this folder:

```sh
python3 extract-content.py --people <worlds-chaos>/content/people --takes <takes>
```

`<takes>` is Studio's `workspace/motionbricks-chair/standing/standing-handoffs.zip`, unpacked.
Both folders are only read. `content/` then has the four bodies with their
motions, for each pair the giver's `Give` and the receiver's `Take` on their
own skeletons, `Refuse`, and `handoff.json`: how each pair stands about the
cup, how the cup sits in each hand, when the hands touch, change and part, and
for each body how far its walking clip goes and when each foot is lifted and
put down in it. The project builds without it, and does not run without it.

```sh
RustyEngineFixtureSdkVersion=<version> RestoreAdditionalProjectSources=<feed> \
  rusty dev --project fixtures/csharp-handoff/CsharpHandoff.csproj --live-debug
```

## Keys and commands

`N` and `P` go to the next scene and the one before, `R` plays it again, `G`
takes another pair, `V` another view, `B` puts a barrel in the way, `C` takes
all barrels away and `X` calls it off.

| command | |
| --- | --- |
| `handoff.scenes`, `handoff.scene N` | the scenes by number; begins one |
| `handoff.pair N` | man to woman, woman to man, keeper to maid |
| `handoff.view NAME` | `square`, `near`, the hands from `left` and `right`, low at the `feet`, or beside the `giver` or the `receiver` |
| `handoff.put N X Z`, `handoff.take N` | puts down, moves or takes away a barrel |
| `handoff.off` | calls it off |
| `handoff.inspect` | phase, places, who has the cup, how well the hands met, how far a planted foot moved, and what it cost |
| `handoff.log` | what happened, by the step it happened in |

## What is whose

The Engine moves both bodies (`Crowd`, stepped by the product once a fixed
step), answers where one can stand and whether there is a way (`Spatial`'s
navigation grids), and evaluates and draws the poses (`Animation`). All else is
this product's, in files that know nothing of how it looks and can be copied:

- `Square.cs`: two navigation grids over one floor. The narrow one is for
  walking; the wide one says where there is room to stand. A barrel is a solid
  area of both.
- `MeetingPlanner.cs`: where to meet. The two stances were fitted to one
  another, so they are turned and moved as a whole. Places along the way
  between the two are tried in the order of the least they could cost, and what
  is left after the first that will do is only looked at while it could be
  cheaper. It is asked when they set out and when the ground changes.
- `Walker.cs`: one body's goals: turn to where the way begins, go, turn to
  the other, stand. It says where the body will be a moment from now, which is
  what the feet go by.
- `Steps.cs`: where both feet are. One is moved only while it is its turn in the
  walking clip, to where the body will be in the middle of the time it then
  stands. The same rule walks, turns on the spot and comes to a stop.
- `Handoff.cs`: who waits for whom and for how long, consent, the clock both
  sets of hands move by, and whose the thing is. `HandoffRules` has the times
  and tolerances. The hands begin when both stand, look and have both feet
  down. The receiver's hand has to have hold for 0.22 s without a break; until
  then the giver keeps it, whatever happens. When something is put down where
  they stand or reach, they take their hands back and look for another place.
- `Scenes.cs`, `Play.cs`: the scenes, and one of them stepped.

`csharp/Rusty.Engine.Handoff.Example` plays every scene with these files and
nobody drawn, twice, and holds the two runs against one another.

`Company.cs` and `Villager.cs` draw it. Each step feels with the poses of that
step where the giver's hand has the cup and whether the receiver's arm gets
there. The cup hangs from the giver's hand; when it changes hands it is hung
from the receiver's in the same update, where it is. The legs are set to where
the feet are by two-bone IK, and a body goes lower where a step is wide.

The views come within a metre of a shoulder, so the sun's shadow is asked for
in 2048 texels, over 20 m and with the soft filter. At the default 1024 over
40 m a collar's shadow on a sleeve has teeth.

## Limits

Two people on level ground. The step's rolls and lifts are written down in
`Steps.cs` for a walk and do for no run. The clothes are skinned and not
simulated: the woman's have torn edges at the armholes and the belt, the
keeper's and the maid's at the apron, and the keeper's forearm comes through
the edge of his cuff while he reaches.

A barrel put down against somebody moves that body out of it in one step. The
body is the crowd's, so nothing here corrects it: a foot is left behind for a
moment and `handoff.inspect` says so.
