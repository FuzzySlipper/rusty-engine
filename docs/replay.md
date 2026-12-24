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

## What a recording holds

- `session.jsonl.zst`, the tape: what the host asked of the product and at
  what time (updates, input, pauses, debug commands), what each product call
  took in that the Engine does not decide itself, and a digest of what each
  call published. It is written once a second, so a crash loses little.
- `persistence/`: the saves and settings as the session found them. A replay
  starts from a copy, and leaves both the recording and your saves alone.
- `recording.json`: the product, the Engine commit and the system.

Ten minutes of play take 1 to 3 MB. Recording adds some 0.05 ms to an update
of the `coastline` demo (1.8 ms, on a Ryzen AI Max+ 395).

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
JSON as `engine.replay`.

## Where a replay first differs

After each call the replay compares the digest of what was published, by
part: each kind of frame operation, each field of a UI projection, the view.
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
