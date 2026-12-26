# Recorded audio containers

`Audio.OpenClip`, `OpenClipFromContent`, and `PreloadOptional` share one
Engine container admission. Every container uses the same C# requests and
playback handles.

| Extension | Container | MIME | Device decoding |
| --- | --- | --- | --- |
| `.wav` | RIFF/WAVE | `audio/wav` | Decoded once per clip |
| `.ogg` | Ogg Vorbis | `audio/ogg` | Streamed per voice (symphonia) |
| `.opus` | Ogg Opus | `audio/ogg` | Streamed per voice (`opus-decoder`) |
| `.mp3` | MPEG Layer III | `audio/mpeg` | Streamed per voice (symphonia) |
| `.flac` | FLAC | `audio/flac` | Streamed per voice (symphonia) |

The clip's extension declares its container
(`render_model::AudioContainer::from_path`), and the clip reference carries it
to the device, where it picks the decoder. Admission does not read the bytes.
A clip with another extension is admitted with no container and streams
through symphonia, which reads its own headers. A body that is not what its
extension says, or not audio, produces a `DecodeFailed` realization diagnostic
from the device on the op that played it. Ogg video and AAC/M4A are not
decoded.

## Memory and execution

The Engine sets no clip count or encoded-byte budget; the product decides what
to load. Reopening identical bytes acquires another owner of the same clip.
Optional preload reports a missing resource as a receipt.

WAV decodes once per clip, which suits short latency-sensitive effects; its
decoded float PCM can exceed its input size. Vorbis, Opus, MP3 and FLAC stream
from their encoded bytes per voice, so decoded residency is bounded by the
active voices' decoder buffers rather than track duration. Decoding runs on the
audio device's threads, not in an admitted C# update or Rust simulation step;
publication does not await a whole-track decode. Compressed looping is not a
sample-accurate, gapless-loop guarantee. Release, reset and disposal stop the
voice and release its decoder; dropping clip ownership releases the clip's
bytes.

## Realization

One realizer (`render-audio`, kira) plays the committed audio wherever the
manifest's `audio.output` says. Audio ops are taken out of each call's
publications before anything else sees them. Each bus follows a clock (see
[buses](#buses)), and the device plays its voices and one-shots on it, so
device positions keep pace with the Engine cursors:

- `World` buses play only while world time moves: they hold while
  [gameplay time](csharp-lifecycle.md#gameplay-time) is held, resume where
  they held, and play at the gameplay rate times their own pitch in slow
  motion. That resamples (pitch falls with the rate); there is no time
  stretch. The video soundtrack follows world time too, as its picture does.
- `Host` buses play on at their own pitch through holds and rate changes;
  their Engine cursors advance by the update's `HostElapsedSeconds`.
- Every bus holds while the runtime admits no host time: it is not running,
  or playtest inspection owns time.

World time admitted while the device holds (a playtest inspection advance)
moves every held `World` sound, one-shot and the soundtrack on by that much,
so they resume at the world moment the advance reached, and a one-shot it
carries past its end completes then; `Host` sounds stay where they held, as
an inspection step admits no host time. Each sound holds on its own while its
bus keeps running, so a sound stopped during a hold ends then, along with its
decoder thread. On resume a streaming clip (Ogg, Opus, a soundtrack) is
started again at that moment, once per hold, rather than sought, so it
resumes without first playing what its decoder had buffered. A binding
change (Start, Restart, fault) replays the committed baseline, and Shutdown
stops every voice. Natural completions and realization diagnostics become
realization facts the product reads through `Audio`. It also plays a playing video clip's Opus soundtrack
(demuxed by `render-video`) from the clip's start, outside the Engine buses.

`Audio.Emit` returns an Engine signal handle for each one-shot, including
repeated signal labels. A product that ends that playback early may call
`Audio.RetireOneShot` with the handle. Retirement stops the active device
playback, releases the pending clip owner, and produces no natural-completion
fact; repeated or already-completed retirement is harmless. Shutdown silences
the output and clears these pending realization owners before product disposal,
so products can release their final clip references in `Dispose`.

- `stream`, the default with streamed frames: the runtime opens no device. It
  mixes in real time, in 10 ms blocks, and the host serves the mix at
  `GET /__rusty/product/runtime/audio` as one long response of interleaved
  stereo 16-bit little-endian PCM at 48 kHz. The shell page starts listening on
  its first pointer press or key press, since a browser lets a page play sound
  only after a gesture, and plays from a 60 ms jitter buffer that it trims
  whenever more than 250 ms pile up. Every watching page that has had a gesture
  plays the same mix; a page that falls behind skips ahead rather than queueing
  sound. Voices advance and complete on the runtime's clock whether or not a
  page listens, so completion facts read the same with no page watching.
- `device-optional`, the default with window output: the runtime plays on its
  default output device (on Linux the host links `libasound.so.2`). The device
  opens when the runtime loads and closes when it drops. A machine with no
  output device (a CI runner, a headless server) runs silent after one warning:
  its audio ops are dropped and report no completions.
- `device-required` (`RustyEngineProductAudioOutput`, or `rusty dev
  --audio-output device-required`) fails the load without a device.

Opus streams through symphonia's Ogg demuxer and seeking, and the pure-Rust
`opus-decoder` (MIT/Apache-2.0, no FFI) decodes it, applying the OpusHead
output gain. The Engine carries it with faster transforms
(`rust/vendor/opus-decoder/RUSTY_PATCH.md`). Its output matches libopus for the fixtures, and seeks decode
80 ms of pre-roll. The Engine carries kira too (`rust/vendor/kira/RUSTY_PATCH.md`), so that a compressed clip
whose file holds less than it declares ends in silence at its declared length. The listener follows the camera of the lowest-ordered
primary view in the committed view composition, and an entity-attached voice
follows the committed graphics node published for its entity
(`source_entity`, as `EntityGraphicsProjection` publishes it) plus its offset.
An entity with no published node reports `HostFailure`.

## Buses

Every voice and one-shot plays on one of four buses, `Sfx`, `Ambient`, `Ui` and
`Music`, each with its own volume, mute, clock and low-pass
(`Audio.SetBusVolume`, `SetBusMuted`, `SetBusClock`, `SetBusLowPass`, and
`ReadBus` for all four), which are the product's own mix. The player's levels,
one overall and one for each bus, lie over it: the Engine keeps them ([player
options](player-options.md)) and multiplies them in, also over a video's sound,
so a product neither stores nor applies them.

A bus's clock (`AudioClock`) says which time its sounds follow. `Sfx` follows
`World` and `Ambient`, `Ui` and `Music` follow `Host`, so a menu, inventory or
dialogue that holds gameplay time keeps its music, ambience and interface
sounds while effects wait for the world. A product that wants otherwise sets a
bus's clock at runtime, once at setup or whenever its needs change; sounds
already playing on the bus follow the new clock from then on:

```csharp
// Ambience in this game is the world's: it pauses with it.
engine.Audio.SetBusClock(new AudioBusClockRequest(AudioBus.Ambient, AudioClock.World));
```

A sound that should pause with the world goes on a `World` bus; there are no
other tags.

A bus's low-pass muffles everything on it at once, as ears under water hear it:

```csharp
// Going under; 20,000 Hz is unfiltered and opens it again.
engine.Audio.SetBusLowPass(new AudioBusLowPassRequest(AudioBus.Sfx, LowPassHz: 500, Seconds: 0.15f));
```

What is above the cutoff loses 12 dB an octave. It lies over what walls take from
each sound (below), and the bus's reverb goes through it too. The cutoff glides
there evenly by ear in `Seconds`, in real time and also while the world holds;
the shortest glide is 20 ms, so that no change clicks, and one on its way turns
round from where it is. Buses the product leaves alone keep all of theirs, so
music and the interface stay clear. An open one costs nothing.

## Spatial range

A `World3d` or `EntityAttached` source's `AudioSourceDescriptor.MaxDistance`
is its audible range in world units, and `Rolloff` is how its level falls
with its distance from the listener. It plays at its full volume within the
reference distance, `min(1, MaxDistance / 2)`, and is silent at and beyond
`MaxDistance`; a voice that moves across that bound reaches silence within one
128-frame audio block (2.7 ms at 48 kHz). Between the two, `AudioRolloff.Linear`
lowers the amplitude linearly, and `LinearDecibels` lowers the level linearly
in decibels to -60 dB. `MaxDistance` must be positive and finite, or the call
refuses with `CSHARP_AUDIO_PROJECTION`. The range applies whatever the
`SpatialBlend`, which only sets how strongly the source pans; a `Global2d`
source has no range. To change a retained voice's range, `UpdateVoice` with the
new descriptor: the device replays it from its cursor with the new range. The
product chooses a source's range and any rule that scales it.

## World acoustics

`Audio.SetAcousticSpace(session, reverbLevel)` names the spatial session the
listener and every spatial source are in; its collision (voxels and static
meshes, built work and heightfield tiles included; entity boxes take no part)
and its [sound solids](#doors) then act on every `World3d` and `EntityAttached` source whose descriptor's
`Acoustics` is `World`, the default. `Dry` plays a source as before. A product
that moves the player into another session (a dungeon) names that one;
`ClearAcousticSpace`, or that session's disposal, plays everything dry again.
While a space is named such a sound starts 5 ms late, so that a wall muffles it
from its first moment.

A sound reaches the listener the louder of two ways:

- **Straight through.** It falls off with distance, and solid on the line
  costs 6 dB plus 10 dB per metre and low-passes it from 20 kHz, halving the
  cutoff every 0.25 m down to 250 Hz: a metre of rock is about -16 dB at
  1.25 kHz, muffled rather than silent. Through solid, the centre ray is
  averaged with two rays 0.3 m to either side, so the edge of a wall muffles
  part of a sound rather than all of it at once. A static mesh is solid
  behind its triangles' front faces (wound outward by the right-hand rule, as
  a renderer culls them); overlapping or touching meshes count once, a line
  that only grazes a face or edge crosses no solid, and a sound inside rock
  counts the rock it starts in.
- **Round, by open air.** A route over the session's air graph (below)
  finds the shortest open path; the sound falls off with that path's length,
  unfiltered, and is heard from the way the path leaves the listener. (What goes off is
  heard too far for that to quiet it: [a bang](blast.md#what-is-heard) loses by the corners.)

The listener's space adds reverb on each bus by how enclosed it is: thirteen
24 m rays (up, eight level bearings, four rising) set the send (the share
that meets collision, times `reverbLevel`) and how long it rings (their mean
free length). Open ground does not ring; a cave does. What is below 90 Hz stays
out of it, since all the echoes add up there. A bus's reverb follows its volume
and mute.

`Audio.QueryArrival(session, source, range, points, rolloff)` answers, by the
same model, how a sound made at `source` arrives at each point: its `Gain`
(the amplitude playback would play it at, before the source's volume and
bus), `LowPassHz`, `Path` (`Silent`, `Open`, `Occluded` or `Around`),
`PathMetres` and `ArrivesFrom` (about three metres back along its path, or
the source). The product owns what loud means: its range, any threshold, and
what a listener does with what arrives. Code that asks every step passes
`arrivals:`, [memory of its own](csharp-product-style.md#asking-every-step-without-new-memory)
for the answer.

### The air graph

Each spatial session that acoustics use keeps a graph of its open air on an
Engine worker thread. Space is cut into 16 m chunks of 0.5 m cells: a cell is
open when no collidable solid holds its centre, and two neighbouring cells
join when nothing solid lies on the segment between their centres, so a door
thinner than a cell still closes its doorway. A gap wider than 0.5 m always
stays open; a slit narrower than that may close. Each chunk keeps its
**pockets** (the air its joined cells connect) and its **ports**, where a
pocket meets a chunk face, in tiles 4 m square. A chunk with no solid in it,
or no air, is kept without cells. Between two points within 16 m of each other
a route goes over the cells themselves, and beyond that over ports; either is
then pulled straight. Among houses with one doorway each, 99 of 100 near ways
came out within 0.4 m of the shortest and the worst 1.6 m too long. A far way
passes each opening by one middle cell: there it is typically 1.5 m too long,
one in ten by 5 m or more, and one in a hundred by 13 m. Allow for that in a
hearing threshold beyond 16 m.

Chunks are built within 64 m of the listener and of recent query sources,
nearest first, and dropped once all of those are 80 m away; at most 512
chunks holding both air and solid are kept. A collision change (a voxel
edit, static-mesh residency such as a door, built work or a heightfield
tile) rebuilds the chunks it reaches. Until then a sound goes by the air as it
was, and where a chunk is not yet built it reads as occluded.

A query answers at once from what is built. Its `Truncated` says that the
search came to a chunk that is not built, or not again since a change made
before the call. An answer that is not `Truncated` is, to the last digit, the
one the finished air gives, whatever else is built or was asked before. Where
that matters, as for what a guard hears, ask again until it is not, in later
updates or, where the step must be the same on every machine, in the same one
with a short sleep between, since the worker builds on meanwhile. After a door
that takes a chunk or two, and when a scene begins the chunks round the
source, nearest first (what each takes is below); asking once ahead of need
starts them. Keep `range` to 55 m for this, and to eight places far apart at a
time: air farther than 64 m from the last eight asked about may not be built,
and a search that comes to it stays `Truncated`.

A static mesh is read as solid as above, so rock admitted
only as surfaces facing the air reads as air deep inside wherever no line
through a cell meets a surface: such pockets never join real air, but they
cost build time. Admit rock as closed meshes.

Limits and cost:

- Playback refreshes acoustics ten times a second for the 32 nearest audible
  sounds, and for a new sound in the call that starts it; changes glide over
  100 ms. Routes from the listener to its occluded sounds are found on a
  worker thread whenever the listener, an occluded sound or the graph moves
  on; the update casts each sound's straight rays and reads the latest
  routes.
- A query routes on the calling update. It takes at most 64 points and
  routes only when a point in range is occluded; its readout reports
  `CellsSearched` (ports and rows of cells the route went through), `RaysCast` and
  `Truncated`. There is no per-update query limit.
- In a 96 × 24 × 96 m cave (Core i7-12700K in use, release): a query to one
  occluded point costs about 25 µs on the update and one to eight about
  0.2 ms (these are more than 16 m off); a refresh costs about 2 µs per
  occluded sound with voxel rock and 8 µs with static-mesh rock, and the
  listener's routes about 0.3 ms on their worker. The graph round the listener
  (428 chunks, 119 holding air and solid, about 60 KB each, 7 MB in all)
  builds in about 0.6 s on its worker: 2–3 ms for a chunk holding air and
  solid, at most about 9 ms, and 0.8 ms for an open one. A door rebuilds 2
  chunks and shows in 3–7 ms; a 2 m voxel edit rebuilds 8–12 chunks and shows
  in about 15 ms.
- Among houses, with every point behind a wall (quiet Ryzen AI Max+ 395,
  release), a query costs:

  | Points | Typical | Nine of ten below | 99 of 100 below | Most |
  | --- | --- | --- | --- | --- |
  | 1, within 16 m | 0.13 ms | 0.24 ms | 0.42 ms | 0.51 ms |
  | 4, within 16 m | 0.38 ms | 0.55 ms | 0.78 ms | 1.1 ms |
  | 1, at 12 to 40 m | 0.08 ms | 0.15 ms | 0.26 ms | 0.29 ms |
  | 4, at 12 to 40 m | 0.34 ms | 0.54 ms | 0.83 ms | 1.0 ms |
  | 64, up to 40 m | 4.8 ms | 5.4 ms | | 5.7 ms |

  The long winding ways are the dear ones. Each point's way is the same whoever
  else is asked about, so a product that must stay below a cost asks about
  fewer points in a call, or in an update, and gets the same answers.

### Doors

A shut door that is in the session's collision muffles sound and closes the way round by
it. One that is not, because the product closes it to walkers as
[a solid area](csharp-lifecycle.md#doors) and keeps it out of collision, is made solid for
sound alone:

```csharp
engine.Spatial.SetSoundSolid(session, new(Door, low, high, turn));   // shut
engine.Spatial.RemoveSoundSolids(session, new[] { Door });           // open
```

The box is turned about the vertical through its middle, as the area is.
`SetSoundSolids` sets and removes many at once. Playback, `QueryArrival`, what is heard
of [a blast](blast.md#what-is-heard) and the listener's reverb all take such a box as solid,
by the thickness it has: a leaf of 5 cm costs a sound 6.5 dB straight through it. Bodies,
rays, light and navigation do not meet it. Boxes stay until they are removed or the
session goes, and move along with the world's origin.

Setting or removing one takes under 0.1 ms on the update, and one set again where it is
costs nothing. The straight line knows of it at once. The air graph builds the chunks the
box stood in or stands in again on its worker, one or two for a door and up to four at once,
and until then a sound goes round as before. That takes 3 to 7 ms in the cave above, and
0.12 to 0.17 s in a street of two-storey houses on the same machine: a chunk with much open
ground beside its walls takes longer.
The same goes for a door in the collision.

Kira realizes the filtering, sends and reverb for both outputs: the device,
and the stream the viewing page plays, so both hear the same mix.

See [fixture provenance](../fixtures/audio-containers/README.md). Product code
chooses tracks, loops, crossfades and music policy.
