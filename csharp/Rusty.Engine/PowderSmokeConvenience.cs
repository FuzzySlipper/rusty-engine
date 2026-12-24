using System;
using System.Numerics;

namespace Rusty.Engine;

public static class PowderSmokeConvenience
{
    /// <summary>One shot's smoke: from <paramref name="muzzle"/> the way <paramref name="direction"/> goes, of <paramref name="grams"/> of powder (a priming pan 0.5, a pistol 5, a musket 9, a twelve-pounder 1,900), <paramref name="height"/> metres over the ground.</summary>
    public static void Fire(this IPowderSmokeService smoke, Vector3 muzzle, Vector3 direction, float grams, float height) =>
        smoke.Fire(new PowderShotsRequest(new[] { new PowderShot(muzzle, direction, grams, height) }));

    /// <summary>The share of light that gets through the smoke from one point to another, 1 where there is none. A man is made out down to about 0.05.</summary>
    public static float ReadAlong(this IPowderSmokeService smoke, Vector3 from, Vector3 to) =>
        smoke.ReadAlong(new PowderSmokeLinesRequest(new[] { new PowderSmokeLine(from, to) })).Span[0];

    /// <summary>Takes all of it away.</summary>
    public static void Clear(this IPowderSmokeService smoke) =>
        smoke.Restore(new PowderSmokeCloudsRequest(ReadOnlyMemory<PowderSmokeCloud>.Empty));
}
