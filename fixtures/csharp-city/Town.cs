using System.Numerics;
using Rusty.Engine;

namespace CsharpCity;

/// <summary>
/// A market town from one seed, the same every time: rows of houses back to back along twenty streets,
/// a lamp at most doors, and barrels, crates and fences about them. It stands in for a Daggerfall city
/// at noon in Rusty Dagger, which drew some 38,000 parts under 1,229 ranged lamps.
/// </summary>
/// <remarks>
/// What it takes from Dagger is the shape of the work, not its buildings: every building a part of its
/// own mesh in few shared materials (DaggerfallSiteAppearance.Models.cs, e63101d4e), and ranged lamps
/// that stay in the scene at intensity 0 by day (DaggerfallSiteLighting.cs,
/// 497c3b9c408331766f6739941e0ce3d1c0169be8).
/// </remarks>
internal sealed class Town : IDisposable
{
    private const int Seed = 12258;
    private const int Streets = 20, Blocks = 5, LotsPerBlock = 7;
    private const float StreetPitch = 32, StreetHalf = 4.5f, LotLength = 12, LaneWidth = 8, LotDepth = 10;
    private const float BlockPitch = LotsPerBlock * LotLength + LaneWidth;
    private const int HouseMeshes = 400, PropMeshes = 48, PropsPerLot = 14;
    // Every seventh door has no lamp, and every third a sign.
    private const int DarkEvery = 7, SignEvery = 3;
    private const float LampIntensity = 22, LampRange = 12;
    private static readonly Vector3 LampColor = new(1, 0.7f, 0.4f);
    private const float SignHeight = 3.4f, SignSwing = 0.14f, SignRate = 0.45f;

    // Facts of what never moves, then the lights, then the signs.
    private const ulong FirstStill = 1_000, FirstLamp = 100_000, FirstSign = 200_000;

    private readonly IGraphicsService graphics;
    private readonly Palette palette;
    private readonly Random random = new(Seed);
    private readonly List<IDisposable> owned = [];
    private readonly List<AppearanceFact> still = [];
    private readonly List<(Light Light, LightRequest Request)> lamps = [];
    private readonly List<(Vector3 At, Quaternion Turn)> signs = [];
    private readonly Look sign;
    private readonly bool deferred;
    private bool lit;

    /// <summary>A mesh ready to be placed, and how many parts each placement draws.</summary>
    private readonly record struct Look(Appearance Appearance, int Parts);

    /// <param name="deferred">Its meshes are uploaded off the update, in the calling update's preparation batch.</param>
    public Town(IGraphicsService graphics, bool deferred = false)
    {
        this.graphics = graphics;
        this.deferred = deferred;
        palette = new(graphics);
        Look[] houses = [.. Enumerable.Range(0, HouseMeshes).Select(_ => Make(Buildings.House(random)))];
        Look[] props = [.. Enumerable.Range(0, PropMeshes).Select(kind => Make(Buildings.Prop(kind, random)))];
        Look post = Make(Buildings.LampPost());
        sign = Make(Buildings.Sign());
        Pave();
        for (int street = 0; street < Streets; street++)
        for (int side = -1; side <= 1; side += 2)
        for (int lot = 0; lot < Blocks * LotsPerBlock; lot++)
            if (!IsSquare(street, side, lot / LotsPerBlock)) Build(street, side, lot, houses, props, post);
        Market(props, post);
        Meshes = houses.Length + props.Length + 6;
    }

    public int Parts { get; private set; }
    public int Placements => still.Count + signs.Count;
    public int Meshes { get; }
    public int Materials => palette.Count;
    public int Lamps => lamps.Count;
    public int SignCount => signs.Count;

    /// <summary>Everything that stands still.</summary>
    public AppearanceFact[] Still => [.. still];

    /// <summary>The middle of a street's roadway.</summary>
    public static float StreetX(int street) => (street - (Streets - 1) / 2f) * StreetPitch;

    /// <summary>The middle of a lane between two blocks, counted from the lowest z.</summary>
    public static float LaneZ(int lane) => (lane - (Blocks - 2) / 2f) * BlockPitch;

    /// <summary>The shop signs, swinging. They cast no shadow, so their swing redraws none.</summary>
    public IEnumerable<AppearanceFact> Signs(double seconds)
    {
        for (int index = 0; index < signs.Count; index++)
        {
            (Vector3 at, Quaternion turn) = signs[index];
            float swing = SignSwing * MathF.Sin((float)(seconds * SignRate % 1) * MathF.Tau + index);
            yield return new(FirstSign + (ulong)index, false, 0, new Transform(at, turn * Quaternion.CreateFromAxisAngle(Vector3.UnitX, swing), Vector3.One),
                sign.Appearance, true, RenderLayer.Scene, ShadowCasting.None);
        }
    }

    /// <summary>Lights or puts out every lamp. By day they stay in the scene and give nothing.</summary>
    public void Light(bool night)
    {
        if (night == lit) return;
        lit = night;
        palette.Glow(night);
        foreach ((Light light, LightRequest request) in lamps)
            graphics.UpdateLight(new(light, request with { Descriptor = request.Descriptor with { Intensity = night ? LampIntensity : 0 } }));
    }

    public Appearance Rig() => Make(Buildings.Rig()).Appearance;

    public void Dispose()
    {
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
        palette.Dispose();
    }

    private static bool IsSquare(int street, int side, int block) =>
        block == Blocks / 2 && ((street == Streets / 2 - 1 && side == 1) || (street == Streets / 2 && side == -1));

    private void Build(int street, int side, int lot, Look[] houses, Look[] props, Look post)
    {
        float z = LaneZ(lot / LotsPerBlock) - BlockPitch / 2 + (lot % LotsPerBlock - (LotsPerBlock - 1) / 2f) * LotLength;
        float curb = StreetX(street) + side * StreetHalf;
        // It faces the street.
        Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, -side * MathF.PI / 2);
        Vector3 outward = new(-side, 0, 0);
        Place(houses[random.Next(houses.Length)], new(curb + side * (LotDepth / 2 + 0.6f), 0, z), turn);
        int number = (street * 2 + (side + 1) / 2) * Blocks * LotsPerBlock + lot;
        if (number % DarkEvery != 0) Lamp(post, new Vector3(curb, 0, z + LotLength / 2 - 0.4f) + outward * 0.35f);
        if (number % SignEvery == 0) signs.Add((new Vector3(curb, SignHeight, z + 1.6f) + outward * 0.1f, Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI / 2)));
        for (int prop = 0; prop < PropsPerLot; prop++)
        {
            // Half against the front of the house, half in the yard behind it.
            bool front = prop % 2 == 0;
            float off = front ? 0.15f + 0.35f * random.NextSingle() : LotDepth + 1.4f + 1.6f * random.NextSingle();
            Vector3 at = new(curb + side * off, 0, z + (random.NextSingle() - 0.5f) * (LotLength - 1));
            Place(props[random.Next(props.Length)], at, turn * Quaternion.CreateFromAxisAngle(Vector3.UnitY, (random.NextSingle() - 0.5f) * 0.5f));
        }
    }

    private void Market(Look[] props, Look post)
    {
        Place(Make(Buildings.Well()), Vector3.Zero, Quaternion.Identity);
        Look stall = Make(Buildings.Stall());
        for (int index = 0; index < 14; index++)
        {
            int side = index % 2 * 2 - 1;
            Vector3 at = new(side * 7.5f, 0, (index / 2 - 3) * 10.5f);
            Place(stall, at, Quaternion.CreateFromAxisAngle(Vector3.UnitY, side * MathF.PI / 2));
            for (int prop = 0; prop < 6; prop++)
                Place(props[random.Next(props.Length)], at + new Vector3(-side * 1.8f + random.NextSingle(), 0, (random.NextSingle() - 0.5f) * 5), Quaternion.Identity);
            if (index % 4 < 2) Lamp(post, at + new Vector3(side * 3, 0, 5));
        }
    }

    /// <summary>Cobbles: one sheet a block of a street, so that the ground is parts among the rest.</summary>
    private void Pave()
    {
        Shapes sheet = new();
        sheet.Face(Surface.Stone, new(-StreetPitch / 2, 0, BlockPitch / 2), new(StreetPitch / 2, 0, BlockPitch / 2),
            new(StreetPitch / 2, 0, -BlockPitch / 2), new(-StreetPitch / 2, 0, -BlockPitch / 2));
        Look cobbles = Make(sheet);
        for (int street = 0; street < Streets; street++)
        for (int block = 0; block < Blocks; block++)
            Place(cobbles, new(StreetX(street), 0, LaneZ(block) - BlockPitch / 2), Quaternion.Identity);
    }

    private void Lamp(Look post, Vector3 at)
    {
        Place(post, at, Quaternion.Identity);
        LightRequest request = new(FirstLamp + (ulong)lamps.Count, false, 0, new LightDescriptor(LightKind.Point, LampColor, 0, true,
            at + Buildings.LampFlame, Vector3.Zero, true, LampRange, 2, 0, 0, LightShadowIntent.Disabled));
        lamps.Add((Keep(graphics.CreateLight(request)), request));
    }

    private void Place(Look look, Vector3 at, Quaternion turn)
    {
        still.Add(new(FirstStill + (ulong)still.Count, false, 0, new Transform(at, turn, Vector3.One), look.Appearance, true, RenderLayer.Scene));
        Parts += look.Parts;
    }

    private Look Make(Shapes shapes)
    {
        (MeshResourceCreateRequest request, int parts) = shapes.Mesh(palette.Choose(random));
        return new(Keep(graphics.CreateMeshAppearance(Keep(graphics.CreateMeshResource(request with { Deferred = deferred })))), parts);
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
