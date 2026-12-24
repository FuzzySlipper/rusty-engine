using System.Numerics;

namespace CsharpCubeLook;

/// <summary>A clearing of 48 by 48 metres with a house in it, a path to its door, a garden, a well, and oaks about it.</summary>
internal sealed class Cottage(Cubes cubes)
{
    public const int Wide = 768, Deep = 768;
    public const int Foundation = 8;
    private const int M = CubeWorld.PerMetre, HouseX = 296, HouseZ = 372, Level = 26;

    private static readonly (float X, float Z, float High, float Spread)[] Oaks =
    [
        (35.0f, 34.5f, 150, 74), (12.6f, 36.4f, 136, 66), (8.4f, 25.0f, 158, 76), (39.6f, 23.6f, 146, 72), (42.6f, 12.4f, 164, 80), (5.6f, 11.8f, 150, 72),
        (14.6f, 5.6f, 168, 78), (27.0f, 4.0f, 154, 74), (37.4f, 4.6f, 140, 66), (3.6f, 41.0f, 146, 70), (44.4f, 42.6f, 152, 72), (44.6f, 31.6f, 128, 60),
    ];

    private readonly int[] ground = new int[Wide * Deep];

    public House House { get; private set; } = null!;

    /// <summary>The land's height in metres, the same for the clearing and for the woods about it.</summary>
    public static float Rise(float x, float z)
    {
        float roll = (Chance.Rough(x / 24, z / 24, 0, 301, 3) - 0.5f) * 2.6f;
        float fromHouse = Math.Max(MathF.Abs(x - 22.8f) - 5, MathF.Abs(z - 20.4f) - 4.4f), away = Vector2.Distance(new(x, z), new(24, 24));
        roll *= Land.Smooth(0.5f, 7, fromHouse);
        float hills = Land.Smooth(34, 130, away) * (Chance.Rough(x / 74, z / 74, 0, 303, 3) - 0.30f) * 46;
        return Level / (float)M + roll + hills;
    }

    /// <summary>Whether a place, in metres, lies in the clearing.</summary>
    public static bool Clearing(float x, float z) => x >= 0 && z >= 0 && x < Wide / M && z < Deep / M;

    /// <summary>How far a place is from the middle of the path, in cubes.</summary>
    private static float FromPath(float x, float z) => z < HouseZ + 4 ? 1e3f : MathF.Abs(x - Path(z));

    private static float Path(float z) => 368 + 44 * MathF.Sin((z - HouseZ) / 62f) * Land.Smooth(HouseZ, HouseZ + 60, z) + 0.14f * (z - HouseZ);

    public void Build()
    {
        Meadow();
        House = new(cubes, HouseX, Level, HouseZ);
        House.Build();
        Garden();
        Well((int)(31.4f * M), (int)(27.6f * M));
        Walls();
        Woodpile(HouseX + 156, HouseZ - 36);
        for (int index = 0; index < Oaks.Length; index++)
        {
            (float x, float z, float high, float spread) = Oaks[index];
            Growth.Tree(cubes, (int)(x * M), Ground((int)(x * M), (int)(z * M)), (int)(z * M), high, spread, Growth.Wood.Oak, (uint)(600 + index * 13));
        }
        // One limb reaches over the way in.
        Growth.Limb(cubes, new(35.0f * M, Ground(560, 552) + 74, 34.5f * M), 2.55f, 118, 0.12f, 5, 26, Growth.Wood.Oak, 733);
        Grow();
        cubes.Wear(0.52f);
    }

    public int Ground(int x, int z) => ground[Math.Clamp(x, 0, Wide - 1) + Wide * Math.Clamp(z, 0, Deep - 1)];

    private void Meadow()
    {
        for (int z = 0; z < Deep; z++)
        for (int x = 0; x < Wide; x++)
            ground[x + Wide * z] = (int)MathF.Round(Rise((x + 0.5f) / M, (z + 0.5f) / M) * M);
        for (int z = 0; z < Deep; z++)
        for (int x = 0; x < Wide; x++)
        {
            int y = Ground(x, z);
            (int bx, int bz, int id) = Chance.Block(x, z, 3, 311);
            float off = FromPath(bx, bz) - 17 - 9 * (Chance.Noise(bx / 13f, bz / 13f, 0, 313) - 0.5f);
            bool paved = off < 0 && Chance.Of(id, 0, 0, 315) > 0.07f + 0.3f * Land.Smooth(-7, 0, off);
            if (paved)
            {
                y += Chance.Between(-1, 1, id, 1, 0, 317);
                ground[x + Wide * z] = y;
                cubes.Column(x, z, 0, y - 2, Stuff.Earth);
                cubes.Column(x, z, y - 2, y, Chance.Of(id, 2, 0, 319) < 0.42f ? Stuff.CobbleLight : Stuff.Cobble);
                continue;
            }
            if (Chance.Noise(x / 7f, z / 7f, 0, 321) > 0.72f) y++;
            ground[x + Wide * z] = y;
            cubes.Column(x, z, 0, y - 3, Stuff.Earth);
            cubes.Column(x, z, y - 3, y, off < 5 && Chance.Of(x, z, 0, 323) < 0.4f ? Stuff.Earth : Stuff.Turf);
        }
    }

    /// <summary>Beds behind a fence, to the left of the way in.</summary>
    private void Garden()
    {
        const int x0 = 196, z0 = 404, wide = 108, deep = 92;
        for (int bed = 0; bed < 4; bed++)
        for (int z = z0 + 8 + bed * 21; z < z0 + 20 + bed * 21; z++)
        for (int x = x0 + 8; x < x0 + wide - 8; x++)
        {
            int y = Ground(x, z);
            cubes.Column(x, z, y - 1, y + 2 + (int)(Chance.Mix(x / 3, z / 3, 0, 331) % 2), Stuff.Earth);
        }
        for (int bed = 0; bed < 4; bed++)
        for (int x = x0 + 13; x < x0 + wide - 12; x += 11)
        {
            int z = z0 + 14 + bed * 21, y = Ground(x, z) + 2;
            switch (bed)
            {
                case 0: Growth.Bush(cubes, x, y, z, 4.4f, Stuff.Bush, (uint)x); break;
                case 1: Pumpkin(x, y, z, Chance.Between(2, 4, x, 0, 0, 333)); break;
                case 2: for (int leaf = 0; leaf < 7; leaf++) Growth.Blade(cubes, x + Chance.Between(-3, 3, x, leaf, 0, 335), y, z + Chance.Between(-3, 3, x, leaf, 1, 335), Chance.Between(5, 13, x, leaf, 2, 335), Stuff.Bush, Stuff.LeafLight); break;
                default: Growth.Bush(cubes, x, y, z, 3.6f, Stuff.LeafLight, (uint)x); Growth.Mushroom(cubes, x, y + 3, z, 1, 1); break;
            }
        }
        Fence(x0, z0, x0 + wide, z0); Fence(x0, z0 + deep, x0 + wide, z0 + deep); Fence(x0, z0, x0, z0 + deep); Fence(x0 + wide, z0 + 30, x0 + wide, z0 + deep);
    }

    private void Pumpkin(int x, int y, int z, int radius)
    {
        for (int dz = -radius; dz <= radius; dz++)
        for (int dy = 0; dy <= radius + 1; dy++)
        for (int dx = -radius; dx <= radius; dx++)
            if (dx * dx + dz * dz + (dy - radius * 0.7f) * (dy - radius * 0.7f) * 1.4f <= radius * radius + 0.5f) cubes[x + dx, y + dy, z + dz] = (ushort)Stuff.Pumpkin;
        cubes.Column(x, z, y + radius + 1, y + radius + 3, Stuff.TurfBlade);
    }

    private void Fence(int x0, int z0, int x1, int z1)
    {
        int length = Math.Max(x1 - x0, z1 - z0);
        (int dx, int dz) = x1 > x0 ? (1, 0) : (0, 1);
        for (int step = 0; step <= length; step++)
        {
            (int x, int z) = (x0 + dx * step, z0 + dz * step);
            int y = Ground(x, z), panel = step / 18;
            if (step % 18 < 3) cubes.Box(x, y - 3, z, x + 1 + dz * 2, y + 17 + (int)(Chance.Mix(panel, x0, z0, 341) % 4), z + 1 + dx * 2, (ushort)Stuff.Timber);
            // Rails sag, and one is missing here and there.
            foreach (int rail in (int[])[6, 12])
            {
                if (Chance.Of(panel, rail, x0 + z0, 343) < 0.14f) continue;
                int drop = Chance.Between(-1, 1, panel, rail, x0, 345) * (step % 18) / 14;
                cubes.Box(x + dz, y + rail + drop, z + dx, x + 1 + dz, y + rail + 3 + drop, z + 1 + dx, (ushort)Stuff.Planks);
            }
        }
    }

    private void Well(int x, int z)
    {
        int y = Ground(x, z);
        for (int dz = -15; dz <= 15; dz++)
        for (int dx = -15; dx <= 15; dx++)
        {
            float off = MathF.Sqrt(dx * dx + dz * dz), turn = MathF.Atan2(dz, dx) * 4;
            if (off > 14.5f) continue;
            for (int up = -3; up < 14; up++)
            {
                bool joint = up % 5 == 0 || MathF.Abs(turn + up / 5 * 0.5f - MathF.Round(turn + up / 5 * 0.5f)) < 0.07f;
                if (off > 9.5f && off < (joint ? 12.6f : 13.6f)) cubes[x + dx, y + up, z + dz] = (ushort)(joint ? Stuff.Mortar : Stuff.Brick);
                else if (off <= 9.5f) cubes[x + dx, y + up, z + dz] = (ushort)(up < 2 ? Stuff.Ice : Stuff.Air);
            }
            if (off > 9 && off < 14.4f) cubes.Column(x + dx, z + dz, y + 13, y + 15, Stuff.BrickWorn);
        }
        foreach (int side in (int[])[-12, 10]) cubes.Box(x + side, y + 15, z - 1, x + side + 3, y + 42, z + 2, (ushort)Stuff.Timber);
        cubes.Box(x - 11, y + 32, z, x + 12, y + 34, z + 2, (ushort)Stuff.Bark);
        cubes.Column(x + 1, z, y + 12, y + 32, Stuff.Thatch);
        cubes.Box(x - 2, y + 8, z - 3, x + 4, y + 14, z + 3, (ushort)Stuff.Planks);
        for (int dz = -17; dz <= 17; dz++)
        for (int dx = -18; dx <= 18; dx++)
        {
            int row = (17 - Math.Abs(dz)) / 4, top = y + 40 + row * 4 + (17 - Math.Abs(dz)) % 4 / 2;
            float kind = Chance.Of((dx + 60 + row % 2 * 2) / 5, row, dz > 0 ? 1 : 0, 349);
            cubes.Column(x + dx, z + dz, (17 - Math.Abs(dz)) % 4 == 0 ? top - 2 : top - 5, top, kind < 0.28f ? Stuff.ShingleDark : kind > 0.82f ? Stuff.ShingleWorn : Stuff.Shingle);
        }
    }

    /// <summary>A dry wall that has lost a few of its stones.</summary>
    private void Walls()
    {
        for (int run = 0; run < 2; run++)
        for (int step = 0; step < (run == 0 ? 330 : 250); step++)
        {
            (int x, int z) = run == 0 ? (420 + step, (int)(300 + 26 * MathF.Sin(step / 60f))) : (60 + step / 2, 330 + step);
            int y = Ground(x, z), left = 13 + (int)(9 * (Chance.Noise(step / 22f, run, 0, 351) - 0.5f));
            for (int deep = 0; deep < 10; deep++)
            for (int up = -3; up < left; up++)
            {
                int course = (up + 3) / 4, stone = (step + course * 5 + deep / 5 * 3) / (7 + course % 3);
                bool joint = (up + 3) % 4 == 0 || (step + course * 5 + deep / 5 * 3) % (7 + course % 3) == 0;
                if (joint && (deep is 0 or 9 || up == left - 1)) continue;
                cubes[x, y + up, z + deep] = (ushort)(joint ? Stuff.Mortar : Chance.Of(stone, course, run, 353) < 0.3f ? Stuff.RockMossy : Stuff.Brick);
            }
        }
    }

    /// <summary>Split logs under the eaves.</summary>
    private void Woodpile(int x, int z)
    {
        int y = Ground(x, z);
        for (int row = 0; row < 5; row++)
        for (int log = 0; log < 8 - row / 2; log++)
        {
            int at = z + log * 7 + row % 2 * 3, up = y + row * 6, length = Chance.Between(16, 21, row, log, 0, 361);
            for (int b = 0; b < 7; b++)
            for (int a = 0; a < 7; a++)
            {
                float off = MathF.Sqrt((a - 3) * (a - 3) + (b - 3) * (b - 3));
                if (off > 3.3f) continue;
                for (int step = 0; step < length; step++) cubes[x + step, up + b, at + a] = (ushort)(off > 2.4f ? Stuff.Bark : Stuff.PlanksWorn);
            }
        }
    }

    private static bool Indoors(int x, int z) => x > HouseX - 4 && x < HouseX + 142 && z > HouseZ - 106 && z < HouseZ + 2;

    private void Grow()
    {
        ushort turf = (ushort)Stuff.Turf;
        for (int z = 6; z < Deep - 6; z++)
        for (int x = 6; x < Wide - 6; x++)
        {
            int y = Ground(x, z);
            if (cubes[x, y - 1, z] != turf || cubes.Solid(x, y, z) || Indoors(x, z)) continue;
            float lush = Chance.Rough(x / 44f, z / 44f, 0, 371, 3), near = Land.Smooth(17, 46, FromPath(x, z));
            float tuft = Land.Smooth(0.54f, 0.80f, Chance.Noise(x / 6.5f, z / 6.5f, 0, 373)) * Land.Smooth(0.34f, 0.56f, lush);
            // Between the tufts lie cushions of a cube or two.
            float cover = Chance.Noise(x / 3.4f, z / 3.4f, 0, 387) + 0.3f * (lush - 0.5f);
            if (cover > 0.62f && tuft < 0.3f)
            {
                cubes.Column(x, z, y, y + (cover > 0.80f ? 2 : 1), lush > 0.58f ? Stuff.TurfTip : lush > 0.46f ? Stuff.TurfBlade : Stuff.Bush);
                continue;
            }
            float share = (0.03f + 0.5f * tuft) * (0.25f + 0.75f * near);
            if (Chance.Of(x, z, 0, 375) > share) continue;
            int high = 1 + (int)(12 * tuft * (0.45f + 0.7f * lush) * (0.4f + 0.6f * near)) + Chance.Between(0, 2, x, z, 1, 375);
            Growth.Blade(cubes, x, y, z, high, Stuff.TurfBlade, Stuff.TurfTip);
            // Flowers keep to the sun and to each other.
            if (Chance.Of(x, z, 2, 375) < 0.06f && Chance.Noise(x / 30f, z / 30f, 0, 377) > 0.6f) cubes[x, y + high, z] = (ushort)(Chance.Noise(x / 60f, z / 60f, 0, 379) > 0.5f ? Stuff.Flower : Stuff.FlowerBlue);
        }
        for (int index = 0, grown = 0; index < 700 && grown < 95; index++)
        {
            int x = Chance.Between(16, Wide - 16, index, 0, 0, 381), z = Chance.Between(16, Deep - 16, index, 1, 0, 381), y = Ground(x, z);
            bool byWall = x > HouseX - 36 && x < HouseX + 166 && z > HouseZ - 124 && z < HouseZ + 12;
            if (byWall || FromPath(x, z) < 34 || cubes[x, y - 1, z] != turf || cubes.Solid(x, y + 9, z) || Chance.Noise(x / 70f, z / 70f, 0, 383) < 0.45f) continue;
            grown++;
            Growth.Bush(cubes, x, y, z, 5 + 9 * Chance.Of(index, 2, 0, 381) * Chance.Of(index, 3, 0, 381), index % 3 == 0 ? Stuff.LeafLight : Stuff.Bush, (uint)index);
        }
        // Something climbs the house's right corner.
        for (int index = 0; index < 15; index++)
            Growth.Clump(cubes, new(HouseX + 128 + 7 * MathF.Sin(index * 1.7f), Level + 2 + index * 4.6f, HouseZ + 1 + (index > 9 ? 5 : 0)), 5.4f - index * 0.16f, new(Stuff.Bark, Stuff.Bush, Stuff.LeafLight, Stuff.LeafDark), (uint)(900 + index));
    }
}

/// <summary>The woods about the clearing: rings of cubes twice as large each, so that a cube stays about two pixels wide at a ring's far side.</summary>
internal sealed class Woods : Land
{
    private const float Clearing = 48, Lap = 0.5f;

    private static readonly Ring[] Rings =
    [
        new(1 / 8f, -20, -20, 68, 68, 2, 8.6f),
        new(1 / 4f, -64, -72, 112, 104, 2, 8.6f),
        new(1 / 2f, -150, -190, 200, 170, 4, 10),
        new(1, -330, -400, 380, 260, 4, 12),
    ];

    private readonly int ring;
    private readonly bool planted;
    private readonly List<Vector3> spots = [];

    private Woods(int ring, bool planted) : base(Rings[ring].Cube) => (this.ring, this.planted) = (ring, planted);

    /// <summary>Where trees are to be planted, in metres; none when they are cubes of the ground's own.</summary>
    public IReadOnlyList<Vector3> Spots => spots;

    /// <param name="planted">Whether trees are planted later, and only their places are wanted.</param>
    public static IReadOnlyList<Woods> All(bool planted)
    {
        Woods[] woods = [.. Rings.Select((_, ring) => new Woods(ring, planted))];
        Parallel.ForEach(woods, ring => ring.Grow());
        return woods;
    }

    /// <summary>Whether a place, in metres, belongs to what lies within this ring; <paramref name="margin"/> widens that.</summary>
    private bool Within(float x, float z, float margin)
    {
        (float x0, float z0, float x1, float z1) = ring == 0 ? (0, 0, Clearing, Clearing) : (Rings[ring - 1].X0, Rings[ring - 1].Z0, Rings[ring - 1].X1, Rings[ring - 1].Z1);
        return x > x0 - margin && x < x1 + margin && z > z0 - margin && z < z1 + margin;
    }

    private void Grow()
    {
        Ring own = Rings[ring];
        float lap = Math.Max(Lap * Size, 0.2f);
        Lay(own.X0, own.Z0, own.X1, own.Z1, own.Block, (x, z) => Within(x, z, -lap));
        // No trunk stands in the clearing or leans over its edge; farther out the rings share the gap between two trees.
        float clear = ring == 0 ? 3.5f : own.Apart / 2;
        Plant(own.X0 + 2, own.Z0 + 2, own.X1 - 2, own.Z1 - 2, own.Apart, (x, z) => Within(x, z, clear));
    }

    protected override float Height(float x, float z) => Cottage.Rise(x, z) - 0.02f;

    protected override void Fill(int x, int z, int low, int high, int drop)
    {
        Cubes.Column(x, z, low, high - 1, Stuff.Earth);
        Cubes.Column(x, z, high - 1, high, Stuff.Turf);
        if (Size < 0.3f && Chance.Of(x, z, 0, 391) < 0.05f) Growth.Blade(Cubes, x, high, z, Chance.Between(1, Size < 0.2f ? 4 : 2, x, z, 1, 391), Stuff.TurfBlade, Stuff.TurfTip);
    }

    private void Plant(float x0, float z0, float x1, float z1, float apart, Func<float, float, bool> skip)
    {
        for (int row = 0; row * apart < z1 - z0; row++)
        for (int column = 0; column * apart < x1 - x0; column++)
        {
            float x = x0 + (column + Chance.Of(column, row, 0, 395)) * apart, z = z0 + (row + Chance.Of(column, row, 1, 395)) * apart;
            // Glades let the hills behind show.
            if (skip(x, z) || Chance.Rough(x / 40, z / 40, 0, 397, 2) > 0.60f) continue;
            if (planted)
            {
                spots.Add(new(x, Height(x, z), z));
                continue;
            }
            float high = (7.4f + 4.2f * Chance.Of(column, row, 2, 395)) / Size, spread = high * 0.47f;
            uint seed = (uint)(column * 71 + row * 1009);
            (int cx, int cy, int cz) = ((int)MathF.Floor(x / Size), (int)MathF.Floor(Height(x, z) / Size), (int)MathF.Floor(z / Size));
            if (Size < 0.3f) Growth.Tree(Cubes, cx, cy, cz, high, spread, Growth.Wood.Oak, seed);
            else
            {
                Cubes.Column(cx, cz, cy - 1, cy + (int)(high * 0.5f), Stuff.Bark);
                Growth.Clump(Cubes, new(cx, cy + high * 0.55f, cz), spread * 0.95f, Growth.Wood.Oak, seed);
                Growth.Clump(Cubes, new(cx + 2, cy + high * 0.82f, cz - 1), spread * 0.6f, Growth.Wood.Oak, seed + 1);
            }
        }
    }

    /// <summary>A ring's cubes and outer edges in metres, how many cubes a step of the ground is long, and how far trees stand apart.</summary>
    private readonly record struct Ring(float Cube, float X0, float Z0, float X1, float Z1, int Block, float Apart);
}
