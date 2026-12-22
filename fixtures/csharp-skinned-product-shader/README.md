# C# skinned product shader

Package-consumer fixture for [product shaders](../../docs/materials-and-shaders.md#product-shaders)
on skinned meshes. Two chains of 32 joints (`content/chain.glb`, a strip of
quads each skinned to its own joint, swaying on the `sway` clip) share one
material shaded by `content/chain.wgsl`. The shader reads
`material.parameters[4..7]` (root and tip colours, stripe count, band colour
and width), its second texture `product_map_b` (`content/stripes.png`) and
`Surface.instance_parameter`: each chain's band of light moves along it at its
own pace, set every update with `Animation.SetInstanceParameter`.

The material sets `MaterialShader.Skinned`, so its skinned variants are made
in its own preparation batch; the product shows the chains in the first
update after that batch is done, and they draw in that update's frame.

```bash
export RustyEngineFixtureSdkVersion=<pair-version>
dotnet restore CsharpSkinnedProductShader.csproj --source /path/to/pair/sdk-feed
/path/to/pair/runtime-pack/bin/rusty dev \
  --project CsharpSkinnedProductShader.csproj --runtime /path/to/pair/runtime-pack
```

Live-debug commands:

- `chain.status` reports the step the chains were shown at and the
  material's preparation (`batch`, `completed`, `pending`).
- `chain.show <true|false>` removes the chains or shows them again.
- `chain.rebuild <true|false>` makes the material anew over the shader
  opened under a keyword not used before, so its variants compile cold, with
  `Skinned` or without, and shows the chains once its batch is done. With
  `true`, nothing is pending when they are shown; with `false`, showing them
  asks for the skinned variants and they wait for them.
