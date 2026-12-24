using System.Numerics;
using Rusty.Engine;

namespace CsharpVoyage;

/// <summary>
/// What a coaster looks like: planking and hold drawn from the form the hull floats by, so the water meets
/// the ship where the physics says it does and the hold is dry to its planks. What is solid of it is her
/// <see cref="Body"/>, so whatever runs into her meets what is drawn there.
/// </summary>
internal sealed class CoasterLook
{
    public const float Beam = 8, Depth = 4.4f, Length = 30, Draft = 1.8f, Planking = 0.2f;
    /// <summary>The hull's shape, from its keel to its rail, about the middle of both.</summary>
    public static readonly HullForm Hull = new(Vector3.Zero, new(Beam / 2, Depth / 2, Length / 2), Bow: 0.1f, Stern: 0.75f, Floor: 0.6f);
    public const float DeckHeight = 1.25f, RoofHeight = 3.75f;
    private const float WaterlineHeight = Draft - Depth / 2;
    /// <summary>Where the lantern in the hold hangs from, and how far down.</summary>
    public static readonly Vector3 LanternHook = new(0.4f, DeckHeight - 0.2f, 3.2f);
    public const float LanternDrop = 0.75f;
    public static readonly Vector3 SternLight = new(0, RoofHeight + 0.35f, -12.4f), MastLight = new(0, 9.6f, 8.2f);

    private const int Stations = 60, Levels = 8;
    // The hatch over the hold.
    private const float HatchHalfWidth = 1.7f, HatchAft = -5, HatchFore = 5.5f, Coaming = 0.45f;
    private const float HoldAft = -8, HoldFore = 9.5f, FrameSpacing = 1.5f, FrameDepth = 0.14f, FrameWidth = 0.09f, DeckThickness = 0.12f, Bulkhead = 0.1f;
    // The wheelhouse, open where its windows and its door are.
    private const float HouseHalfWidth = 1.9f, HouseAft = -12.6f, HouseFore = -8.6f, SillHeight = DeckHeight + 0.98f, WindowHeight = 1.2f, Wall = 0.07f, Lining = 0.02f;
    private const float DoorAft = -11.7f, DoorFore = -10.8f;
    // The ladder in the hold, and the rope ladder down her side.
    private const float LadderAt = HatchFore - 0.35f, LadderHead = DeckHeight + 0.6f, Arm = 0.45f;
    private const float SideLadderAt = 1.2f, SideLadderFoot = -1.5f, SideLadderOut = Beam / 2 + 0.05f;

    /// <summary>The ways to climb about her, as the feet go: from the hold up the ladder and over the coaming, and out of the water up her port side and over the rail.</summary>
    public static readonly Vector3[]
        HoldWay = [new(0, Level(0, true) + 0.03f, LadderAt - Arm), new(0, LadderHead + 0.05f, LadderAt - Arm), new(0, LadderHead + 0.05f, HatchFore + 0.75f)],
        SideWay = [new(SideLadderOut + 0.35f, SideLadderFoot, SideLadderAt), new(SideLadderOut + 0.35f, Depth / 2 + 0.15f, SideLadderAt), new(Beam / 2 - 0.75f, Depth / 2 + 0.15f, SideLadderAt)];

    private const float WheelHeight = DeckHeight + 1.0f, WheelRadius = 0.4f, WheelAt = HouseFore - 0.95f;
    private const int WheelParts = 20, WheelSpokes = 4;
    private const uint Paint = 0, Antifouling = 1, Planks = 2, Deck = 3, White = 4, Iron = 5, Lamp = 6, Crates = 7, Red = 8, Green = 9;

    /// <summary>Her sides, deck, hold, wheelhouse and gear, and the cargo that is lashed down.</summary>
    public BodyShape Body { get; } = new BodyShape().Planks(Hull, Planking);
    public Appearance Ship { get; }
    public Appearance Lantern { get; }
    public Appearance Barrel { get; }
    public const float BarrelRadius = 0.36f, BarrelEnd = 0.3f, BarrelLength = 1;

    /// <summary>Where a coaster's barrels are put aboard: one on its side in the open hold, the rest upright against the ribs.</summary>
    public static readonly (Vector3 At, bool Lying)[] Barrels =
    [
        (new(0, Level(0, true) + BarrelRadius, 1), true),
        (Stowed(1, 5.8f), false), (Stowed(1, 4.9f), false), (Stowed(-1, 5.2f), false),
    ];

    /// <summary>Upright on the floor against the ribs, whose feet stand closer together toward the bow.</summary>
    private static Vector3 Stowed(int side, float z) =>
        new(side * (HalfBeam(Level(0, true), z + BarrelRadius, true) - FrameDepth - BarrelRadius), Level(0, true) + BarrelLength / 2, z);

    public CoasterLook(IGraphicsService graphics, RenderResource wood)
    {
        Material Plain(float r, float g, float b, float roughness, bool twoSided = false) => graphics.CreateMaterial(new(
            Color.FromSrgb(r, g, b), default, roughness, new(1, 1, 1, 1), Vector3.Zero, 0, twoSided));
        Material Wooden(float r, float g, float b, float roughness, bool twoSided = false) => graphics.CreateMaterial(new(
            Color.FromSrgb(r, g, b), wood, roughness, new(1, 1, 1, 1), Vector3.Zero, 0, twoSided));
        Material Glowing(Vector3 light) => graphics.CreateMaterial(new(new(0, 0, 0, 1), default, 1, new(1, 1, 1, 1), light, 1, false));
        Material[] materials =
        [
            // The outer skin and the deck are two-sided, so that they shade the hold where its planks meet.
            Plain(0.09f, 0.15f, 0.22f, 0.38f, twoSided: true), Plain(0.42f, 0.10f, 0.08f, 0.6f, twoSided: true), Wooden(0.78f, 0.62f, 0.45f, 0.75f), Wooden(0.86f, 0.75f, 0.58f, 0.7f, twoSided: true),
            Plain(0.86f, 0.85f, 0.80f, 0.45f), Plain(0.12f, 0.12f, 0.13f, 0.5f), Glowing(new(9, 5, 1.8f)), Wooden(0.62f, 0.45f, 0.28f, 0.85f),
            Glowing(new(5, 0.2f, 0.1f)), Glowing(new(0.1f, 4, 0.8f)),
        ];
        Shapes ship = new(Body);
        Skins(ship);
        Decks(ship);
        Hold(ship);
        House(ship);
        Gear(ship);
        Ship = graphics.CreateMeshAppearance(graphics.CreateMeshResource(ship.Mesh(materials)));

        Shapes lantern = new();
        lantern.Post(Iron, new(0, -LanternDrop, 0), LanternDrop, 0.012f, 0.012f, 6);
        lantern.Post(Iron, new(0, -LanternDrop - 0.02f, 0), 0.07f, 0.11f, 0.03f);
        lantern.Post(Lamp, new(0, -LanternDrop - 0.2f, 0), 0.18f, 0.07f, 0.07f);
        lantern.Post(Iron, new(0, -LanternDrop - 0.24f, 0), 0.04f, 0.09f, 0.09f);
        Lantern = graphics.CreateMeshAppearance(graphics.CreateMeshResource(lantern.Mesh(materials)));

        Shapes barrel = new();
        barrel.Post(Planks, new(0, -BarrelLength / 2, 0), BarrelLength / 2, BarrelEnd, BarrelRadius, 14);
        barrel.Post(Planks, Vector3.Zero, BarrelLength / 2, BarrelRadius, BarrelEnd, 14);
        barrel.Post(Iron, new(0, -0.2f, 0), 0.05f, 0.345f, 0.35f, 14);
        barrel.Post(Iron, new(0, 0.15f, 0), 0.05f, 0.35f, 0.345f, 14);
        Barrel = graphics.CreateMeshAppearance(graphics.CreateMeshResource(barrel.Mesh(materials)));
    }

    /// <summary>Half the beam of the planking's outside, or of its inside, at a height and a place along the hull.</summary>
    private static float HalfBeam(float y, float z, bool inside)
    {
        OceanDryVolume dry = Hull.Inside(Planking);
        (Vector3 center, Vector3 half, float stern, float bow, float floor) = inside
            ? (dry.Center, dry.HalfExtents, dry.Ends.X, dry.Ends.Y, dry.Floor)
            : (Hull.Center, Hull.HalfExtents, Hull.Stern, Hull.Bow, Hull.Floor);
        float along = float.Clamp((z - center.Z) / half.Z, -1, 1), up = float.Clamp((y - center.Y) / half.Y, -1, 1);
        float end = along > 0 ? bow : stern;
        return half.X * (1 - (1 - end) * along * along) * float.Lerp(floor, 1, 0.5f + 0.5f * up);
    }

    private static float Station(int at, bool inside) => (Length / 2 - (inside ? Planking : 0)) * (2f * at / Stations - 1);

    private static float Level(int at, bool inside)
    {
        const float top = Depth / 2;
        float bottom = -top + (inside ? Planking : 0);
        // One seam lies on the waterline, where the paint changes.
        const int below = 3;
        return at <= below ? float.Lerp(bottom, WaterlineHeight, at / (float)below) : float.Lerp(WaterlineHeight, top, (at - below) / (float)(Levels - below));
    }

    private static void Skins(Shapes ship)
    {
        foreach (bool inside in (bool[])[false, true])
        for (int side = -1; side <= 1; side += 2)
        for (int station = 0; station < Stations; station++)
        {
            (float aft, float fore) = (Station(station, inside), Station(station + 1, inside));
            Vector3 At(float y, float z) => new(side * HalfBeam(y, z, inside), y, z);
            // The outside is seen from outboard and the inside from inboard.
            bool swap = side > 0 == inside;
            for (int level = 0; level < Levels; level++)
            {
                (float low, float high) = (Level(level, inside), Level(level + 1, inside));
                uint material = inside ? Planks : level < 3 ? Antifouling : Paint;
                (float from, float to) = swap ? (aft, fore) : (fore, aft);
                ship.Face(material, At(low, from), At(low, to), At(high, to), At(high, from));
            }
            // The floor, and the rail over the planking's edge.
            if (side < 0) continue;
            float keel = Level(0, inside);
            float a = HalfBeam(keel, aft, inside), f = HalfBeam(keel, fore, inside);
            if (inside) ship.Face(Planks, new(-a, keel, aft), new(-f, keel, fore), new(f, keel, fore), new(a, keel, aft));
            else ship.Face(Antifouling, new(-a, keel, aft), new(a, keel, aft), new(f, keel, fore), new(-f, keel, fore));
        }
        foreach (int side in (int[])[-1, 1])
        for (int station = 0; station < Stations; station++)
        {
            (float aft, float fore) = (Station(station, false), Station(station + 1, false));
            const float top = Depth / 2;
            Vector3 Out(float z) => new(side * HalfBeam(top, z, false), top, z);
            Vector3 In(float z) => new(side * HalfBeam(top, z * (1 - 2 * Planking / Length), true), top, z * (1 - 2 * Planking / Length));
            if (side > 0) ship.Face(White, In(aft), In(fore), Out(fore), Out(aft));
            else ship.Face(White, Out(aft), Out(fore), In(fore), In(aft));
        }
        // The transom and the stem.
        foreach (bool inside in (bool[])[false, true])
        foreach (int end in (int[])[0, Stations])
        for (int level = 0; level < Levels; level++)
        {
            float z = Station(end, inside);
            (float low, float high) = (Level(level, inside), Level(level + 1, inside));
            (float l, float h) = (HalfBeam(low, z, inside), HalfBeam(high, z, inside));
            if (end == 0 == inside) (l, h) = (-l, -h);
            ship.Face(inside ? Planks : level < 3 ? Antifouling : Paint, new(l, low, z), new(-l, low, z), new(-h, high, z), new(h, high, z));
        }
    }

    /// <summary>The deck, whole but for the hatch, seen from above and from the hold.</summary>
    private void Decks(Shapes ship)
    {
        const float under = DeckHeight - DeckThickness;
        void Strip(float left, float right, float leftFore, float rightFore, float aft, float fore)
        {
            ship.Face(Deck, new(left, DeckHeight, aft), new(leftFore, DeckHeight, fore), new(rightFore, DeckHeight, fore), new(right, DeckHeight, aft));
            ship.Face(Planks, new(left, under, aft), new(right, under, aft), new(rightFore, under, fore), new(leftFore, under, fore));
        }
        for (int station = 0; station < Stations; station++)
        {
            (float aft, float fore) = (Station(station, true), Station(station + 1, true));
            float a = HalfBeam(DeckHeight, aft, true), f = HalfBeam(DeckHeight, fore, true);
            float middle = (aft + fore) / 2;
            if (middle is > HatchAft and < HatchFore)
            {
                Strip(-a, -HatchHalfWidth, -f, -HatchHalfWidth, aft, fore);
                Strip(HatchHalfWidth, a, HatchHalfWidth, f, aft, fore);
            }
            else Strip(-a, a, -f, f, aft, fore);
        }
        Body.Deck(Hull, Planking, DeckHeight, DeckThickness, -Length / 2, HatchAft)
            .Deck(Hull, Planking, DeckHeight, DeckThickness, HatchAft, HatchFore, HatchHalfWidth)
            .Deck(Hull, Planking, DeckHeight, DeckThickness, HatchFore, Length / 2);
        float centre = (HatchAft + HatchFore) / 2, reach = (HatchFore - HatchAft) / 2, tall = (Coaming + 0.12f) / 2, at = DeckHeight + Coaming - tall;
        foreach (int side in (int[])[-1, 1])
        {
            ship.Solid(Planks, new(side * HatchHalfWidth, at, centre), new(0.06f, tall, reach + 0.3f));
            ship.Solid(Planks, new(0, at, centre + side * (reach + 0.25f)), new(HatchHalfWidth, tall, 0.06f));
        }
        // Boards laid over part of the hatch.
        for (int board = 0; board < 4; board++)
            ship.Solid(Crates, new(0.1f * (board % 2), DeckHeight + Coaming + 0.05f, HatchAft + 0.5f + 0.62f * board), new(HatchHalfWidth + 0.1f, 0.04f, 0.29f));
    }

    private void Hold(Shapes ship)
    {
        float floor = Level(0, true);
        for (float z = HoldAft + FrameSpacing / 2; z < HoldFore; z += FrameSpacing)
        {
            foreach (int side in (int[])[-1, 1])
            {
                // A rib stands on the planking, from the floor to the deck.
                const int parts = 4;
                for (int part = 0; part < parts; part++)
                {
                    float low = float.Lerp(floor, DeckHeight - 0.1f, part / (float)parts), high = float.Lerp(floor, DeckHeight - 0.1f, (part + 1f) / parts);
                    Vector3 foot = new(side * (HalfBeam(low, z, true) - FrameDepth / 2), low, z), head = new(side * (HalfBeam(high, z, true) - FrameDepth / 2), high, z);
                    Vector3 along = head - foot;
                    float lean = MathF.Atan2(-along.X, along.Y);
                    ship.Box(Planks, (foot + head) / 2, new(FrameDepth / 2, along.Length() / 2 + 0.02f, FrameWidth), Quaternion.CreateFromAxisAngle(Vector3.UnitZ, lean));
                }
                Vector3 In(float y, float depth) => new(side * (HalfBeam(y, z, true) - depth), y, z);
                Vector3 thick = new(0, 0, FrameWidth);
                (Vector3 a, Vector3 b, Vector3 c, Vector3 d) = (In(floor, 0), In(floor, FrameDepth), In(DeckHeight - DeckThickness, 0), In(DeckHeight - DeckThickness, FrameDepth));
                Body.Convex(a - thick, a + thick, b - thick, b + thick, c - thick, c + thick, d - thick, d + thick);
            }
            float beam = HalfBeam(DeckHeight - 0.2f, z, true);
            if (z is < HatchAft or > HatchFore) ship.Box(Planks, new(0, DeckHeight - 0.2f, z), new(beam, 0.09f, FrameWidth));
        }
        foreach ((float z, int facing) in ((float, int)[])[(HoldAft, 1), (HoldFore, -1)])
        {
            float low = HalfBeam(floor, z, true) * facing, high = HalfBeam(DeckHeight, z, true) * facing;
            ship.Face(Planks, new(-low, floor, z), new(low, floor, z), new(high, DeckHeight, z), new(-high, DeckHeight, z));
            Vector3 thick = new(0, 0, -facing * Bulkhead);
            (Vector3 foot, Vector3 head) = (new(low, floor, z), new(high, DeckHeight, z));
            (Vector3 otherFoot, Vector3 otherHead) = (foot with { X = -low }, head with { X = -high });
            Body.Convex(foot, otherFoot, head, otherHead, foot + thick, otherFoot + thick, head + thick, otherHead + thick);
        }
        // The cargo, stowed low and to both sides.
        (float X, float Z, float Size, float Turn)[] cargo =
            [(-1.3f, -6.6f, 0.55f, 0.05f), (1.2f, -6.5f, 0.6f, -0.08f), (0, -5.4f, 0.5f, 0.3f), (-0.75f, 7.2f, 0.5f, 0.1f), (0.5f, 7.7f, 0.45f, -0.2f), (-1.55f, -4.7f, 0.45f, 0)];
        foreach ((float x, float z, float size, float turn) in cargo)
            ship.Solid(Crates, new(x, floor + size, z), new(size, size, size), Quaternion.CreateFromAxisAngle(Vector3.UnitY, turn));
        ship.Solid(Crates, new(-1.25f, floor + 1.1f + 0.4f, -6.6f), new(0.4f, 0.4f, 0.4f), Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.4f));
        // The ladder up to the hatch.
        foreach (int side in (int[])[-1, 1])
            ship.Solid(Planks, new(side * 0.25f, (floor + LadderHead) / 2, LadderAt), new(0.035f, (LadderHead - floor) / 2, 0.035f));
        for (float y = floor + 0.3f; y < LadderHead - 0.2f; y += 0.3f) ship.Box(Planks, new(0, y, LadderAt), new(0.25f, 0.02f, 0.03f));
    }

    private static void House(Shapes ship)
    {
        float centre = (HouseAft + HouseFore) / 2, reach = (HouseFore - HouseAft) / 2;
        float sill = (SillHeight - DeckHeight) / 2, lintel = (RoofHeight - (SillHeight + WindowHeight)) / 2;
        foreach (int side in (int[])[-1, 1])
        {
            ship.Solid(White, new(side * HouseHalfWidth, RoofHeight - lintel, centre), new(Wall, lintel, reach));
            // Boarded inside, up to the windows and over them.
            float lined = side * (HouseHalfWidth - Wall - Lining);
            // The port side stops at the doorway and goes on after it.
            foreach ((float from, float to) in side > 0 ? [(HouseAft, DoorAft), (DoorFore, HouseFore)] : new[] { (HouseAft, HouseFore) })
            {
                ship.Solid(White, new(side * HouseHalfWidth, DeckHeight + sill, (from + to) / 2), new(Wall, sill, (to - from) / 2));
                ship.Box(Crates, new(lined, DeckHeight + sill, (from + to) / 2), new(Lining, sill, (to - from) / 2));
            }
            ship.Box(Crates, new(lined, RoofHeight - lintel, centre), new(Lining, lintel, reach));
            foreach (float z in (float[])[HouseAft, centre, HouseFore])
                ship.Solid(White, new(side * HouseHalfWidth, (DeckHeight + RoofHeight) / 2, z), new(Wall + 0.03f, (RoofHeight - DeckHeight) / 2, 0.08f));
            ship.Solid(White, new(side * HouseHalfWidth / 3, (DeckHeight + RoofHeight) / 2, HouseFore), new(0.04f, (RoofHeight - DeckHeight) / 2, Wall));
        }
        foreach (float z in (float[])[HouseAft, HouseFore])
        {
            ship.Solid(White, new(0, DeckHeight + sill, z), new(HouseHalfWidth, sill, Wall));
            ship.Solid(White, new(0, RoofHeight - lintel, z), new(HouseHalfWidth, lintel, Wall));
            float lined = z + MathF.Sign(centre - z) * (Wall + Lining);
            ship.Box(Crates, new(0, DeckHeight + sill, lined), new(HouseHalfWidth, sill, Lining));
            ship.Box(Crates, new(0, RoofHeight - lintel, lined), new(HouseHalfWidth, lintel, Lining));
        }
        foreach (float post in (float[])[DoorAft, DoorFore])
            ship.Solid(White, new(HouseHalfWidth, (DeckHeight + RoofHeight) / 2, post), new(Wall + 0.02f, (RoofHeight - DeckHeight) / 2, 0.05f));
        ship.Solid(Paint, new(0, RoofHeight + 0.05f, centre), new(HouseHalfWidth + 0.25f, 0.06f, reach + 0.3f));
        // The wheel and its stand.
        ship.Solid(Planks, new(0, DeckHeight + 0.5f, WheelAt + 0.14f), new(0.09f, 0.5f, 0.08f));
        for (int part = 0; part < WheelParts; part++)
        {
            float angle = part * MathF.Tau / WheelParts;
            ship.Box(Planks, new(MathF.Cos(angle) * WheelRadius, WheelHeight + MathF.Sin(angle) * WheelRadius, WheelAt),
                new(0.022f, WheelRadius * MathF.PI / WheelParts + 0.004f, 0.02f), Quaternion.CreateFromAxisAngle(Vector3.UnitZ, angle));
        }
        for (int spoke = 0; spoke < WheelSpokes; spoke++)
            ship.Box(Planks, new(0, WheelHeight, WheelAt), new(WheelRadius + 0.11f, 0.011f, 0.011f), Quaternion.CreateFromAxisAngle(Vector3.UnitZ, spoke * MathF.PI / WheelSpokes));
        ship.Box(Iron, new(0, WheelHeight, WheelAt), new(0.05f, 0.05f, 0.03f), Quaternion.CreateFromAxisAngle(Vector3.UnitZ, MathF.PI / 4));
        // Port is to the left of the bow: +x.
        ship.Box(Red, new(HouseHalfWidth + 0.18f, RoofHeight - 0.25f, HouseFore), new(0.06f, 0.09f, 0.09f));
        ship.Box(Green, new(-HouseHalfWidth - 0.18f, RoofHeight - 0.25f, HouseFore), new(0.06f, 0.09f, 0.09f));
        ship.SolidPost(Iron, new(0, RoofHeight, -11.4f), 1.7f, 0.42f, 0.36f, 18);
        ship.Post(Paint, new(0, RoofHeight + 1.0f, -11.4f), 0.35f, 0.41f, 0.40f, 18);
        ship.Box(Lamp, SternLight, new(0.07f, 0.09f, 0.07f));
    }

    private static void Gear(Shapes ship)
    {
        ship.SolidPost(Planks, new(0, DeckHeight, 7.9f), 8.9f, 0.16f, 0.09f);
        // The boom, clear of who comes up the ladder under it.
        ship.Solid(Planks, new(0, DeckHeight + 3.1f, 4.6f), new(0.07f, 0.07f, 3.3f), Quaternion.CreateFromAxisAngle(Vector3.UnitX, -0.16f));
        ship.Box(Lamp, MastLight, new(0.06f, 0.09f, 0.06f));
        // Stays, thin enough to show how steady an edge the sea leaves behind them.
        foreach (Vector3 foot in (Vector3[])[new(3.4f, Depth / 2, 5.5f), new(-3.4f, Depth / 2, 5.5f), new(0, Depth / 2, 14.6f), new(0, RoofHeight, -8.7f)])
        {
            Vector3 head = new(0, DeckHeight + 8.6f, 7.9f), along = head - foot;
            Quaternion turn = Turned(Vector3.UnitY, Vector3.Normalize(along));
            ship.Box(Iron, (foot + head) / 2, new(0.018f, along.Length() / 2, 0.018f), turn);
        }
        ship.Solid(Iron, new(0, DeckHeight + 0.25f, 11.6f), new(0.5f, 0.25f, 0.3f));
        foreach (int side in (int[])[-1, 1]) ship.SolidPost(Iron, new(side * 0.6f, DeckHeight, 12.7f), 0.4f, 0.1f, 0.12f);
        // The rope ladder over the rail, to come aboard by.
        const float rail = Depth / 2, hangs = (rail - SideLadderFoot) / 2;
        for (float y = SideLadderFoot; y < rail - 0.1f; y += 0.32f) ship.Box(Planks, new(SideLadderOut, y, SideLadderAt), new(0.05f, 0.015f, 0.22f));
        foreach (int side in (int[])[-1, 1])
        {
            float z = SideLadderAt + side * 0.2f;
            ship.Box(Iron, new(SideLadderOut, rail - hangs, z), new(0.012f, hangs, 0.012f));
            ship.Box(Iron, new(SideLadderOut - 0.12f, rail + 0.012f, z), new(0.13f, 0.012f, 0.012f));
        }
    }

    private static Quaternion Turned(Vector3 from, Vector3 to)
    {
        Vector3 axis = Vector3.Cross(from, to);
        return Quaternion.Normalize(new Quaternion(axis, 1 + Vector3.Dot(from, to)));
    }
}
