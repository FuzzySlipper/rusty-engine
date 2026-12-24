# Recording and replaying a play session

`rusty dev --record FOLDER` records a session, and `rusty dev --replay FOLDER`
plays it again: the product gets the same input at the same steps, takes in
the work of its workers in the order it did then, and publishes the same
world. A bug a player met can be watched again and debugged, a fight can be
filmed from another camera, and two builds can be timed on the same minutes.

```bash
rusty dev --record /tmp/takes/ford
```

```bash
rusty dev --replay /tmp/takes/ford
```

Every start of the product is a session of its own: a restage while recording
starts the next one in `FOLDER-2`.

## A game that leaves recording on

A product can keep its last sessions recorded wherever it runs, so a player's
last minutes are there when something goes wrong:

```xml
<RustyEngineProductRecordedSessions>5</RustyEngineProductRecordedSessions>
```

- **Where:** `play-recordings/` in the persistence root, a folder for each
  start named after its time in UTC. For a
  [release](desktop-shell.md#shipping-a-product) that is in the player's data
  directory. `--record` and `--replay` take its place for one run.
- **How many:** the newest five here; a new start clears the older ones away.
  Each is a whole session, however long: a replay starts where the session
  did, so the last minutes cannot be cut out of it, and loading a save in the
  game starts no new one.
- **A crash:** the recording reaches into the call that crashed, with what
  that call had taken in, and its replay runs into the same call. `rusty dev`
  then waits, and replays it again once the source is changed.
- **What a replay compares:** one update in sixteen, which costs less to leave
  on all the time. `--record` compares every one.
- **When it cannot be written,** the game says so in its output and plays on.

A bug report takes the session's whole folder along. It holds what the player
typed and pressed, and their saves and the UI page's stored data as the
session found them. On Windows, what a released game printed is in it too, as
`persistence/last-run.log`. The Engine sends it nowhere; asking the player for
it is the product's to do.

To replay it, check out what `recording.json` names: `build` is the product's
version with its commit, `engine` the commit whose first twelve digits end the
pair's version. Then run `rusty dev --replay FOLDER` on the same system. The
replay says which of them is another. A build from a checkout with uncommitted
changes names only the commit it stands on.

## What a recording holds

- `session.jsonl.zst`, the tape: what the host asked of the product and at
  what time (updates, input, pauses, debug commands), what each product call
  took in that the Engine does not decide itself, and a digest of what the
  call published. It is written out as it comes, so a crash is on it.
- `persistence/`: the saves and settings as the session found them. A replay
  starts from a copy, and leaves both the recording and your saves alone.
- `recording.json`: the product, its build, the Engine commit and the system.

What recording adds to an update, and ten minutes of it on the disk, for two
demos on a Ryzen AI Max+ 395:

| | update | left on | `--record` |
| --- | --- | --- | --- |
| `coastline` | 2.0 ms | under 0.01 ms, 3 MB | 0.04 ms, 5 MB |
| `quarter`, a hundred people | 1.1 ms | 0.04 ms, 4 MB | 0.3 ms, 6 MB |

A start links every save into the recording, on a laptop of 2017 with Windows
0.15 ms for each file, and copies the UI page's stored data.

What a call takes in passes a *door* (`rust/crates/runtime-replay`): finished
chunks, colliders, navigation grids, meshes cut and bodies built, vegetation
placed, sampled tiles and `Jobs` in C#, saves written, sound routes, the
renderer's and the sound device's reports, the page's size. For
[fire](fire.md), [voxel places](voxel-places.md) and
[water fields](water-fields.md) it is where their workers cut the admitted
time into batches, and which batches a call had. Recording writes
the answer down. In a replay the door gives the recorded answer, and waits
for the worker where the recorded run already had its work.

## Watching a replay

A replay drives itself. Whoever looks on may move the
[observer camera](playtest-inspection.md) and read `engine.renderer`, but
input and control are not taken. With `--live-debug`:

- `engine.replay`: how far it is, and what differs.
- `engine.replay.rate RATE`: times the recorded speed, `0` to hold, `max` for
  as fast as the product runs. `--replay-rate` sets it from the start.
- `engine.replay.to SECONDS`: runs there as fast as it can, and holds.

At its end a replay holds, and prints `RUSTY_REPLAY ended=` with the same
JSON as `engine.replay`: `comparedCalls` of all `calls` were compared, and
`differingCalls` published something else.

## Where a replay first differs

After each call that has one the replay compares the digest of what was
published, by part: each kind of frame operation, each field of a UI
projection, the view.
Each part is reported with the step and time of the first call it differs in,
and the diagnostics warn of it (`REPLAY_DIFFERS`):

```text
RUSTY_REPLAY the replay differs from the recording 0.32 s in, in update at step 5 (call 3): createStaticMeshInstance
```

The earliest names what the product or the Engine did that the tape does not
hold; what follows from it is reported after. A field that shows a measured
time or a name rolled by the product differs in every replay and says nothing.
A `door` that differs means that a worker was given other work than then, or
took more than two minutes over it; from there on every door answers live, and
only the input and the times are still the recorded ones.

## What is promised

- The same product build, on the same Engine pair and the same kind of
  machine, publishes the same frames, projections and saves.
- Another build of either gets the same input at the same steps. What it
  makes of it may differ, and the replay says where it first does.
- Pixels are not promised: the renderer draws at its own rate, and effects it
  keeps itself depend on the frames drawn.
- A product keeps a replay exact by taking a new game's seed from
  `engine.Random.NewSeed()`, its time from update facts and its work off the
  update from `Jobs`. What .NET rolls itself is not on the tape:
  `RandomNumberGenerator`, `Random.Shared`, `Guid.NewGuid`, `HashCode` and
  `string.GetHashCode` (each differs in every process), nor are the wall
  clock and `Task.Run`.
- Content edited after the recording is not on it either.

A replay reaches nothing outside the game. It joins no
[multiplayer session](multiplayer-sessions.md), sends no
[request](http-downloads.md), opens no folder dialog and runs no tool: what
those answered is on the tape. What they left on the disk is not, so a replay
of a session that downloaded or installed something finds what is there now.

A recording holds what was said, typed and saved, invitations included. Share
it as you would share the saves.

A session that is recorded or replayed lets a water field finish a batch it
would otherwise cut short by the wall clock.
