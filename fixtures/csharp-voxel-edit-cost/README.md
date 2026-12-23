# Voxel edit cost

Ordinary packaged C# product. The dual-contoured landscape of
[`csharp-voxel-lod`](../csharp-voxel-lod/README.md), 16 × 3 × 16 chunks of 16³
one-metre voxels drawn with level of detail at 64 m, is edited through
`Voxel.ApplyEdits` and redrawn through `VoxelScenePresentation.RefreshScene`.
Rooms of dual-contoured walls are shot at through `Voxel.ApplyDensityEdits`.

Stage with the exact SDK version and matching feed and runtime:

```sh
RustyEngineFixtureSdkVersion=<version> RestoreAdditionalProjectSources=<feed> \
  rusty dev --project fixtures/csharp-voxel-edit-cost/CsharpVoxelEditCost.csproj --live-debug
```

Live debug commands:

- `edits.inspect`: chunk count, chunks drawn coarse, and the admission and
  first projection times.
- `edits.run [repeats]`: runs each case `repeats` times (9 by default), each
  run setting the cells to the other material, and reports the median and
  worst `ApplyEdits` and `RefreshScene` milliseconds. The last run's
  breakdown follows: rebuilt chunks, mesh, collider and settle microseconds
  from the edit receipt, and from the presentation readout whether the
  refresh compared every chunk, the chunks it compared, the meshes it sent,
  the chunks whose level of detail it chose and its projection microseconds.
- `stream.start [updates]`: streams for that many updates (600 by default).
  Each update admits the next 8 chunks of a column ahead of the landscape and
  evicts 8 a column behind in one deferred `ApplyResidency`, then calls
  `RefreshScene`, so about 768 chunks stay resident; the camera moves a column
  with each column admitted.
- `stream.report`: the stream's `ApplyResidency`, `RefreshScene` and combined
  milliseconds (median, 95th percentile, worst) and the median of each phase
  the receipt and readout report: settle, write and rebuild, projection and
  scatter, chunks compared and meshes sent.

- `density.run [batches]`: runs each density case `batches` times (60 by
  default) and reports the median and 95th percentile milliseconds of
  `ApplyDensityEdits`, `RefreshScene` and the two together, with the receipt's
  meshing time (summed over chunks, which build in parallel), changed voxels
  and rebuilt chunks, and the meshes the refresh sent.
- `density.shoot [shots] [radius]`: fires shots over the wall in view, one
  batch each, to look at.

The `edits.run` cases, near the camera:

- 1 cell, inside one chunk;
- 50 cells inside one chunk;
- 256 cells, a 16 × 16 patch filling one chunk's columns;
- 256 cells, 16 in each of a 4 × 4 block of chunks;
- two one-cell edits in different chunks, then one refresh.

The density cases shoot at rooms of their own: 12.5 cm voxels in chunks of
32³, dual contoured with Sharp vertices and creases, triplanar textures and
vertex occlusion at 0.42. A shot subtracts a sphere and paints one voxel
farther out in one transaction, followed by one refresh. The cases are hits of
1, 2 and 3 voxels, repeated hits in one place, hits on a corner of four chunks
and on a chunk seam in the floor, ten shots in one transaction, a crater
filled again, paint alone, and a blast of 14 voxels. Each starts from freshly
admitted rooms. The same cases run in Rust, with the collider's part of the
time and the bytes sent to the renderer:

```sh
cargo run --release -p render-projection --example density_edit_cost
```

Times are the product's stopwatch around each call. Compare runs on the same
machine and pair, and note the machine's load.
