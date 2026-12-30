using System.Numerics;
using Rusty.Engine;

/// <summary>
/// A cove that a swimmer and a camera ask about its water. There is no Dynamics world here: a coast
/// needs none.
/// </summary>
internal static class Shore
{
    private const ulong Seed = 12;
    private const float OpenDepth = 45;
    /// <summary>The mean surface's height in the scene.</summary>
    private const float SeaLevel = 20;
    private const uint Samples = 41;
    private const float Spacing = 10;
    /// <summary>The first row of samples of the bank that keeps the sea out of the marsh behind it.</summary>
    private const uint Bank = 34;
    private const float BankHeight = 2;
    private const float MarshBed = -1;

    public static void Swim(IEngineContext engine)
    {
        using Ocean ocean = Cove(engine.Ocean, engine.Ocean.PresetConditions(OceanPreset.OpenSwell));
        // Drawn, it is this same sea; the samples below need no renderer.
        engine.Ocean.Show(ocean, engine.Ocean.PresetLook(OceanWater.Tropical) with { Foam = 1.2f });

        // Off the cove, under the swell: a swimmer is given the water from the bed to the wave overhead.
        Vector3 swimmer = new(200, SeaLevel - 3, 50);
        OceanSample water = engine.Ocean.Sample(ocean, swimmer);
        Check.That(water is { Submerged: true, Wet: true, BedKnown: true }, "the swimmer is in the water");
        Check.Near(water.Depth, water.Surface - water.Bed, 1e-3f, "the depth is from the bed to the wave");
        CharacterMovementRequest swim = water.Swimming(swimmer, verticalIntent: 0, speed: 2, acceleration: 6, drag: 1,
            gravityScale: 1, buoyancy: 1);
        Check.That(swim.Mode == CharacterMovementMode.Swimming && swim.Maximum.Y == water.Surface
            && swim.Minimum.Y == water.Bed, "it swims under this wave");

        // The marsh lies under the sea's level, and the bank keeps the sea out of it.
        OceanSample marsh = engine.Ocean.Sample(ocean, new Vector3(200, SeaLevel - 0.5f, 380));
        Check.That(marsh is { Wet: false, Submerged: false, Depth: 0 }, "the marsh is dry");
        Check.That(marsh.Swimming(swimmer, 0, 2, 6, 1, 1, 1) == default, "nobody swims in a dry marsh");

        // A camera over the open sea is under water exactly when a wave stands over it.
        int covered = 0;
        for (int step = 0; step < 200; step++)
        {
            Vector3 eye = new(-400 - 7 * step, SeaLevel + 0.4f, -300);
            bool under = engine.Ocean.IsUnderwater(ocean, eye);
            Check.That(under == (engine.Ocean.Sample(ocean, eye).Surface > eye.Y), "the wave decides");
            covered += under ? 1 : 0;
        }
        Check.That(covered is > 5 and < 150, $"crests cover a low camera now and then, not {covered} times in 200");

        // A gull's line of sight meets the wave the samples report, and no water over the beach.
        OceanRayHit hit = engine.Ocean.CastRay(ocean, new Vector3(-400, SeaLevel + 60, -300), new Vector3(1, -1, 0.5f), 500);
        Check.That(hit is { Hit: true, FromBelow: false }, "the gull sees the sea");
        Check.Near(engine.Ocean.Sample(ocean, hit.Point).Surface, hit.Point.Y, 0.01f, "it sees the wave that is there");
        Check.That(!engine.Ocean.CastRay(ocean, new Vector3(200, SeaLevel + 60, 380), -Vector3.UnitY, 500).Hit,
            "it sees ground in the marsh");
    }

    /// <summary>A storm comes up over ten minutes, and its surge carries the sea over the bank.</summary>
    public static void Storm(IEngineContext engine)
    {
        const float Rises = 600;
        const float Surge = BankHeight + 0.5f;
        using Ocean ocean = Cove(engine.Ocean, engine.Ocean.PresetConditions(OceanPreset.ShelteredBay));
        engine.Ocean.SetConditions(ocean, engine.Ocean.PresetConditions(OceanPreset.RoughSea) with { Level = Surge }, Rises);

        Vector3 place = new(-300, SeaLevel, -300);
        Check.Near(engine.Ocean.Sample(ocean, place).Surface,
            Cove(engine.Ocean, engine.Ocean.PresetConditions(OceanPreset.ShelteredBay)).UsingSample(engine.Ocean, place).Surface,
            1e-3f, "the sea does not jump as the change starts");
        Vector3 marsh = new(200, SeaLevel, 380);
        Check.That(!engine.Ocean.Sample(ocean, marsh).Wet && engine.Ocean.Sample(ocean, marsh, ahead: Rises).Wet,
            "the surge floods the marsh");
        OceanSample beach = engine.Ocean.Sample(ocean, marsh, ahead: Rises);
        Check.Near(beach.Surface, SeaLevel + Surge, 1, "the flood stands near the surge's level");
        OceanReadout now = engine.Ocean.Read(ocean);
        Check.That(now is { Change: 0, SignificantHeight: > 0.05f and < 0.5f },
            $"the bay is still calm as the storm sets in: {now.SignificantHeight} m");
    }

    /// <summary>
    /// A local streaming coast window on a continent keeps inland ground dry past its edge with a coarse
    /// outer coast, or by clamping its own border samples.
    /// </summary>
    public static void Continent(IEngineContext engine)
    {
        using Ocean ocean = engine.Ocean.Create(new OceanCreateRequest(
            Seed, OpenDepth, engine.Ocean.PresetConditions(OceanPreset.ShelteredBay), new Vector3(0, SeaLevel, 0)));

        // Fine local window [0, 100] x [-50, 50]: sea on x <= 50, inland (Share = 0) on x > 50.
        const uint FineSide = 11;
        const float FineSpacing = 10;
        float[] fineBed = new float[FineSide * FineSide];
        float[] fineShare = new float[FineSide * FineSide];
        for (uint z = 0; z < FineSide; z++)
        {
            for (uint x = 0; x < FineSide; x++)
            {
                bool inland = x > 5;
                fineBed[z * FineSide + x] = inland ? 12 : -20;
                fineShare[z * FineSide + x] = inland ? 0 : 1;
            }
        }
        OceanCoastRequest fine = new(ocean, new Vector2(0, -50), FineSpacing, FineSide, FineSide,
            fineBed, ReadOnlyMemory<float>.Empty, fineShare);
        engine.Ocean.SetCoast(fine);

        // Coarse outer coast [-1000, 2000] x [-1000, 1000] at 200 m: inland on x in (0, 800], distant bay at x >= 1000.
        const uint OuterW = 16;
        const uint OuterL = 11;
        const float OuterSpacing = 200;
        float[] outerBed = new float[OuterW * OuterL];
        float[] outerShare = new float[OuterW * OuterL];
        for (uint z = 0; z < OuterL; z++)
        {
            for (uint x = 0; x < OuterW; x++)
            {
                float wx = -1000 + x * OuterSpacing;
                bool inland = wx is > 0 and <= 800;
                outerBed[z * OuterW + x] = inland ? 25 : -15;
                outerShare[z * OuterW + x] = inland ? 0 : 1;
            }
        }
        engine.Ocean.SetOuterCoast(new OceanCoastRequest(ocean, new Vector2(-1000, -1000), OuterSpacing,
            OuterW, OuterL, outerBed, ReadOnlyMemory<float>.Empty, outerShare));

        // Past the fine window's inland edge (x = 400): outer coast keeps inland dry.
        OceanSample inlandFar = engine.Ocean.Sample(ocean, new Vector3(400, SeaLevel - 1, 0));
        Check.That(inlandFar is { Wet: false, Submerged: false, Depth: 0, Share: 0, BedKnown: true },
            "outer coast keeps distant inland dry past the fine window");
        Check.That(!engine.Ocean.CastRay(ocean, new Vector3(400, SeaLevel + 50, 0), -Vector3.UnitY, 200).Hit,
            "no ray hits distant inland under the outer coast");

        // Distant bay (x = 1200) past the fine window: outer coast restores sea.
        OceanSample bayFar = engine.Ocean.Sample(ocean, new Vector3(1200, SeaLevel - 1, 0));
        Check.That(bayFar is { Wet: true, Submerged: true, Share: 1, BedKnown: true },
            "outer coast keeps a distant bay wet");
        Check.That(engine.Ocean.CastRay(ocean, new Vector3(1200, SeaLevel + 50, 0), -Vector3.UnitY, 200).Hit,
            "a ray meets the distant bay");

        // Beyond the outer coast (x = 3000): default OpenSea reverts to open sea.
        OceanSample beyond = engine.Ocean.Sample(ocean, new Vector3(3000, SeaLevel - 1, 0));
        Check.That(beyond is { Wet: true, Share: 1, BedKnown: false },
            "past an OpenSea outer coast the sea is open again");

        // Clear outer coast and clamp the fine window's own edges instead.
        engine.Ocean.SetOuterCoast(new OceanCoastRequest(ocean, Vector2.Zero, 1, 0, 0, ReadOnlyMemory<float>.Empty));
        engine.Ocean.SetCoast(fine with { Beyond = OceanCoastBeyond.ClampEdge });

        OceanSample clampedInland = engine.Ocean.Sample(ocean, new Vector3(5000, SeaLevel - 1, 0));
        Check.That(clampedInland is { Wet: false, Depth: 0, Share: 0 },
            "ClampEdge extends the inland border far past the fine window");
        Check.That(!engine.Ocean.CastRay(ocean, new Vector3(5000, SeaLevel + 50, 0), -Vector3.UnitY, 200).Hit,
            "no ray hits past a clamped inland border");

        OceanSample clampedSea = engine.Ocean.Sample(ocean, new Vector3(-5000, SeaLevel - 1, 0));
        Check.That(clampedSea is { Wet: true, Submerged: true, Share: 1 },
            "ClampEdge extends the seaward border far past the fine window");
    }

    /// <summary>One sample of an ocean that is then disposed.</summary>
    private static OceanSample UsingSample(this Ocean ocean, IOceanService oceans, Vector3 point)
    {
        using (ocean) return oceans.Sample(ocean, point);
    }

    /// <summary>A beach that rises along z to a bank, with a marsh behind it, open to the sea along z = 0.</summary>
    private static Ocean Cove(IOceanService oceans, OceanConditions conditions)
    {
        Ocean ocean = oceans.Create(new OceanCreateRequest(Seed, OpenDepth, conditions, new Vector3(0, SeaLevel, 0)));
        float[] bed = new float[Samples * Samples];
        float[] shelter = new float[Samples * Samples];
        for (uint z = 0; z < Samples; z++)
        {
            for (uint x = 0; x < Samples; x++)
            {
                bool side = x == 0 || x == Samples - 1 || z == Samples - 1;
                bed[z * Samples + x] = z switch
                {
                    < Bank => float.Lerp(-OpenDepth, BankHeight, z / (float)Bank),
                    Bank or Bank + 1 => BankHeight,
                    _ => side ? BankHeight + 3 : MarshBed,
                };
                shelter[z * Samples + x] = 0.6f * z / Samples;
            }
        }
        oceans.SetCoast(new OceanCoastRequest(ocean, Vector2.Zero, Spacing, Samples, Samples, bed, shelter));
        return ocean;
    }
}
