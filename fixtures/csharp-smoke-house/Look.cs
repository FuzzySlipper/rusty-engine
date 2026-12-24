using System.Numerics;
using Rusty.Engine;

namespace CsharpSmokeHouse;

/// <summary>
/// What is drawn beside the voxels and the smoke: the door, the shutter, the flames with their light, a lamp down the
/// passage, and paint on the partition's far side that turns from blue to red with the wall's warmth.
/// </summary>
internal sealed class Look : IDisposable
{
    /// <summary>Kelvin over the outside at which the paint is all red.</summary>
    public const float Hottest = 30;

    private const ulong DoorId = 1, ShutterId = 2, FillId = 3, FireLightId = 4, LampLightId = 5, LampId = 6, FirstFlame = 10, FirstPaint = 100;
    private const int Flames = 5, Shades = 16, PaintSide = 4;
    private const float PaintThick = 0.02f, LampSize = 0.16f;
    private const float FireIntensity = 9, FireRange = 9, LampIntensity = 5, LampRange = 8;
    private static readonly Vector3 FireColour = new(1, 0.5f, 0.18f), LampColour = new(1, 0.9f, 0.72f);
    private static readonly Color Cold = new(0.05f, 0.16f, 0.5f, 1), Warm = new(0.95f, 0.75f, 0.1f, 1), Hot = new(0.9f, 0.06f, 0.02f, 1);
    /// <summary>At the end of the bend, under the ceiling: what one looks for through the smoke.</summary>
    public static readonly Vector3 Lamp = new(10.2f, 2.5f, 5);

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Appearance wood, flame, lamp;
    private readonly Appearance[] shades;
    private readonly Light fireLight;
    private readonly Vector3[] paint, wall;

    public Look(IEngineContext engine)
    {
        this.engine = engine;
        wood = Block(new(0.3f, 0.14f, 0.05f, 1));
        flame = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Sphere, false, new Color(1, 0.42f, 0.08f, 1))));
        lamp = Block(new(1, 0.93f, 0.8f, 1));
        shades = [.. Enumerable.Range(0, Shades).Select(shade => Block(Shade(shade / (Shades - 1f))))];
        Walls =
        [
            new(Plan.Stone, Surface(new(0.34f, 0.33f, 0.31f, 1), 0)),
            new(Plan.Metal, Surface(new(0.45f, 0.47f, 0.5f, 1), 0.7f)),
            new(Plan.Board, Surface(new(0.62f, 0.55f, 0.36f, 1), 0)),
        ];
        Keep(engine.Graphics.CreateLight(new(FillId, false, 0, LightDescriptor.Hemisphere(new(0.5f, 0.58f, 0.72f), new(0.3f, 0.28f, 0.25f), 0.5f))));
        fireLight = Keep(engine.Graphics.CreateLight(new(FireLightId, false, 0, FireLight(0))));
        Keep(engine.Graphics.CreateLight(new(LampLightId, false, 0, Point(LampColour, LampIntensity, true, Lamp - new Vector3(0, 0.2f, 0), LampRange))));
        paint = [.. Patches()];
        wall = [.. paint.Select(at => at with { X = Plan.Partition.Middle.X })];
    }

    public VoxelSceneMaterialBinding[] Walls { get; }

    public void Publish(House house, double time)
    {
        List<AppearanceFact> facts = [Fact(LampId, lamp, Lamp, new(LampSize)) with { ShadowCasting = ShadowCasting.None }];
        VoxelPlaceSolid door = house.Door;
        facts.Add(new(DoorId, false, 0, new Transform(door.Center, door.Rotation, door.HalfExtents * 2), wood, true, RenderLayer.Scene));
        if (!house.VentOpen) facts.Add(Fact(ShutterId, wood, Plan.Vent.Middle, Plan.Vent.Half * 2));
        if (house.Burning)
        {
            for (int at = 0; at < Flames; at++)
            {
                float lick = Flicker(time * 2 + at * 1.7), round = at * MathF.Tau / Flames;
                Vector3 foot = Plan.Fire.Middle with { Y = Plan.Fire.Low.Y } + new Vector3(MathF.Cos(round), 0, MathF.Sin(round)) * 0.16f;
                float height = 0.42f + 0.14f * lick;
                facts.Add(Fact(FirstFlame + (ulong)at, flame, foot + new Vector3(0, height / 2, 0), new(0.24f, height, 0.24f))
                    with { ShadowCasting = ShadowCasting.None });
            }
        }
        // The far side of the partition, painted by what its wall is.
        ReadOnlySpan<SmokeSample> warmth = engine.Smoke.Sample(new(house.Place, wall)).Span;
        for (int at = 0; at < paint.Length; at++)
        {
            if (!warmth[at].Solid) continue;
            int shade = (int)(Math.Clamp(warmth[at].Warmth / Hottest, 0, 1) * (Shades - 1));
            float side = PaintSide * Plan.Voxel * 0.92f;
            facts.Add(Fact(FirstPaint + (ulong)at, shades[shade], paint[at], new(PaintThick, side, side)));
        }
        engine.Graphics.PublishSnapshot(facts.ToArray());
        engine.Graphics.UpdateLight(new(fireLight, new(FireLightId, false, 0, FireLight(house.Burning ? 1 + 0.2f * Flicker(time) : 0))));
    }

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    private static IEnumerable<Vector3> Patches()
    {
        Box wall = Plan.Partition, door = Plan.Doorway;
        const int half = PaintSide / 2;
        for (int z = wall.Z0 + half; z + half <= wall.Z1; z += PaintSide)
            for (int y = wall.Y0 + half; y + half <= wall.Y1; y += PaintSide)
                if (z + half <= door.Z0 || z - half >= door.Z1 || y - half >= door.Y1)
                    yield return new(wall.High.X + PaintThick / 2, y * Plan.Voxel, z * Plan.Voxel);
    }

    private static Color Shade(float share)
    {
        (Color from, Color to, float between) = share < 0.5f ? (Cold, Warm, share * 2) : (Warm, Hot, share * 2 - 1);
        float Mix(float a, float b) => a + (b - a) * between;
        return new(Mix(from.R, to.R), Mix(from.G, to.G), Mix(from.B, to.B), 1);
    }

    /// <summary>Between -1 and 1, never twice the same.</summary>
    private static float Flicker(double time) => (float)(Math.Sin(time * 9) + 0.6 * Math.Sin(time * 23 + 1)) / 1.6f;

    private static LightDescriptor FireLight(float share) =>
        Point(FireColour, FireIntensity * share, share > 0, Plan.Fire.Middle + new Vector3(0, 0.35f, 0), FireRange);

    private static LightDescriptor Point(Vector3 colour, float intensity, bool lit, Vector3 at, float range) =>
        new(LightKind.Point, colour, intensity, lit, at, -Vector3.UnitY, true, range, 2, 0, 0, LightShadowIntent.Requested);

    private Material Surface(Color colour, float metalness)
    {
        Color white = new(1, 1, 1, 1);
        return Keep(engine.Graphics.CreateMaterial(new MaterialRequest(colour, default, 0.8f, white, default, 0, false) with { Metalness = metalness }));
    }

    private Appearance Block(Color colour) => Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, colour)));

    private static AppearanceFact Fact(ulong id, Appearance look, Vector3 at, Vector3 size) =>
        new(id, false, 0, new Transform(at, Quaternion.Identity, size), look, true, RenderLayer.Scene);

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
