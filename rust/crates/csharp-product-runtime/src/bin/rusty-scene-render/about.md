Draws a scene snapshot (`engine.renderer.snapshot`) on a fresh renderer,
without the product: the same rebaseline and capture the runtime's own
renderer performs, on a headless device.

`--frames N` then draws N more frames into one target with readback and
reports their mean and median cost. These flags change something right before
each of them, the same in every run:

- `--walk M` and `--turn D` move the camera M metres forward and turn it D
  degrees right, from the snapshot's first camera, for the cost of a moving
  view (culling, shadow cascades).
- `--advance S` moves presentation time on S seconds from the snapshot's,
  which it otherwise holds: clouds drift, wind sways, and particles and debris
  fly on. What a game moves stands where it stood. Debris meets only the solid
  ground the game had told the renderer of, about 0.25 s of its flight: past
  that it falls through what it comes to.
- `--still N` keeps all three back until N of the frames are drawn, so light
  that gathers over frames has settled before the view moves.

`--ambient-occlusion` overrides the snapshot's path (at its strength, or 1
when it was off), so the two paths compare on one scene.

`--choose ID=VALUE` sets any video option of the renderer settings catalogue
as a player's choice (`--choose antialiasing=off`), over the snapshot and the
product's own settings.

`--ray-scene` builds the scene's acceleration structures, as the ray-traced
settings do, and reports their sizes and build cost; `--ray-reach M` takes
scatter copies within M metres into them, and `--ray-terrain-triangles` has
rays meet heightfield tiles as triangles made on the CPU instead of in their
pages. `--gi-without-denoiser` draws `--choose globalIllumination=rayTraced`
under any temporal stage, on a GPU without Ray Reconstruction.

`--gallery DIR` draws the feature gallery instead: the scene as it is and
once per feature it leaves off (docs/performance.md, "Feature gallery").

`--settings` alone prints the renderer settings a snapshot must hold for
this renderer to open it, each at its default: what `rusty-gpu-lane` fits
older snapshots to.

The view's light can be judged before exposure and tone mapping hide it
(docs/lighting.md, "A reference to judge by"):

```text
--reference OUT.exr [--reference-spp N] [--reference-batches N] [--reference-seed N] [--reference-direct]
--linear OUT.exr    [--variance-frames N] [--compare-reference REF.exr] [--lights-alone] [--region NAME=X,Y,W,H]...
```

`--reference` traces independent paths of the view and writes their light;
`--linear` writes the mean light of the last `--variance-frames` frames
drawn, and `--compare-reference` reports how far they lie from a
reference. Presentation time stands still for all of them but for
`--advance`. A `{frame}` in a reference's path is the frame's number: one
reference for each measured frame of a view that moves.

Select the adapter as for any wgpu program (for example
`WGPU_BACKEND=vulkan`).
