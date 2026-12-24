using System.Numerics;

namespace CsharpCubeLook;

/// <summary>
/// A shelter under a roof of rock, 40 by 40 metres and 15 high, that stands on pillars laid like rough
/// masonry and opens on a snowy valley. A channel of sand runs through it between ledges of moss.
/// </summary>
internal sealed class Cave(Cubes cubes)
{
    public const int Wide = 640, Deep = 640;
    /// <summary>Nothing below this breaks, and it holds up everything that reaches it.</summary>
    public const int Foundation = 6;
    private const int M = CubeWorld.PerMetre, Roof = 226;

    private static readonly int[] Levels = [14, 27, 41, 53, 66];

    /// <summary>A pillar: its middle, its thickness, where its waist is and how narrow, and whether roof grows about its head.</summary>
    private readonly record struct Pillar(float X, float Z, float Radius, float WaistAt, float Waist, float Holds);

    private static readonly Pillar[] Pillars =
    [
        new(33.6f, 26.5f, 27, 0.55f, 0.10f, 60),
        new(28.2f, 17.5f, 19, 0.46f, 0.42f, 40),
        new(20.6f, 12.5f, 21, 0.62f, 0.22f, 0),
        new(17.0f, 7.6f, 11, 0.50f, 0.25f, 0),
        new(14.8f, 14.2f, 12, 0.36f, 0.30f, 0),
        new(11.6f, 5.6f, 9, 0.60f, 0.15f, 0),
        new(7.4f, 21.5f, 30, 0.45f, 0.12f, 0),
        new(3.2f, 10.5f, 22, 0.55f, 0.20f, 0),
        new(31.2f, 6.2f, 13, 0.40f, 0.35f, 34),
        new(24.2f, 4.4f, 10, 0.66f, 0.30f, 26),
        new(37.2f, 14.0f, 17, 0.52f, 0.30f, 40),
        new(9.6f, 32.0f, 23, 0.60f, 0.15f, 0),
        new(22.4f, 36.6f, 18, 0.50f, 0.25f, 0),
    ];

    /// <summary>A spire: its middle, its reach and height in cubes.</summary>
    private static readonly (float X, float Z, float Reach, int High)[] Spires =
    [
        (18.4f, 16.6f, 20, 74), (23.6f, 15.0f, 17, 88), (27.0f, 21.8f, 24, 92), (31.4f, 12.8f, 15, 60), (30.6f, 22.2f, 18, 56),
        (12.4f, 17.6f, 15, 52), (21.4f, 9.0f, 13, 64), (26.4f, 9.4f, 14, 58), (35.6f, 20.0f, 21, 70), (14.6f, 24.6f, 17, 46),
        (6.0f, 15.0f, 16, 66), (33.0f, 32.4f, 22, 64), (17.0f, 29.6f, 12, 30), (36.6f, 7.2f, 16, 48),
    ];

    private readonly int[] ground = new int[Wide * Deep];

    public void Build()
    {
        Floor();
        Ceiling();
        for (int index = 0; index < Pillars.Length; index++)
        {
            Pillar pillar = Pillars[index];
            (int x, int z) = ((int)(pillar.X * M), (int)(pillar.Z * M));
            new Masonry(pillar.Radius, 0.55f, 0.6f, pillar.WaistAt, pillar.Waist, Stuff.Rock, Stuff.RockDark)
                .Raise(cubes, x, z, Math.Max(0, Ground(x, z) - 24), Roof + 20, (uint)(300 + index * 17));
        }
        foreach ((float x, float z, float reach, int high) in Spires) Spire((int)(x * M), (int)(z * M), reach, high, (uint)(x * 31 + z * 7));
        Rubble();
        Weather();
        Vines();
        Grow();
    }

    /// <summary>The ground's height in cubes, where someone could stand.</summary>
    public int Ground(int x, int z) => ground[Math.Clamp(x, 0, Wide - 1) + Wide * Math.Clamp(z, 0, Deep - 1)];

    /// <summary>The middle of the sand's bed, in cubes.</summary>
    private static float Bed(float z) => 392 + 74 * MathF.Sin(z / 96f + 0.4f) - 0.12f * (Deep - z);

    private void Floor()
    {
        for (int z = 0; z < Deep; z++)
        for (int x = 0; x < Wide; x++)
        {
            (int bx, int bz, int id) = Chance.Block(x, z, 6, 11);
            float half = 46 + 18 * Chance.Noise(bz / 70f, 3, 0, 5);
            float rise = (MathF.Abs(bx - Bed(bz)) - half) / 34f + (Chance.Rough(bx / 80f, bz / 80f, 0, 21) - 0.5f) * 3.4f;
            // Toward the west and the south the ground climbs to the cave's own walls.
            rise += 9 * MathF.Pow(Math.Max(0, 1 - bx / 90f), 2) + 9 * MathF.Pow(Math.Max(0, (bz - 590) / 50f), 2);
            int level = Math.Clamp((int)MathF.Floor(rise) + 1, 0, 14);
            int y = level < Levels.Length ? Levels[level] : Levels[^1] + (level - Levels.Length + 1) * 16;
            y += level == 0 ? (int)(5 * Chance.Noise(bx / 26f, bz / 26f, 0, 9)) : Chance.Between(0, level > 4 ? 6 : 1, id, level, 0, 13);
            // The way out ends in a broken edge.
            if (bz < 10 + 16 * Chance.Noise(bx / 40f, 0, 0, 15)) y = Math.Min(y, 10 + Chance.Between(0, 5, id, 0, 0, 17));
            ground[x + Wide * z] = y;
        }
        for (int z = 0; z < Deep; z++)
        for (int x = 0; x < Wide; x++)
        {
            int y = ground[x + Wide * z], id = Chance.Block(x, z, 6, 11).Id;
            bool sand = y < Levels[1] - 2;
            int soil = sand ? 7 : 3 + Chance.Between(0, 5, id, 1, 0, 19);
            cubes.Column(x, z, 0, y - soil, Stuff.Rock);
            cubes.Column(x, z, Math.Max(0, y - soil), y, sand ? Stuff.Sand : Stuff.Earth);
            if (!sand) cubes[x, y - 1, z] = (ushort)(Chance.Rough(x / 50f, z / 50f, 0, 23) > 0.34f ? Stuff.Moss : Stuff.Rock);
        }
    }

    /// <summary>Above 0 where there is roof, and how far within it.</summary>
    private static float Covered(float x, float z)
    {
        float cover = Math.Min((416 - x) / 60, (z - 104) / 60) + (Chance.Rough(x / 90f, z / 90f, 0, 31) - 0.5f) * 3.2f;
        foreach (Pillar pillar in Pillars)
            if (pillar.Holds > 0) cover = Math.Max(cover, 1.1f - Vector2.Distance(new(x, z), new(pillar.X * M, pillar.Z * M)) / pillar.Holds);
        return Math.Max(cover, (40 - x) / 20);
    }

    private void Ceiling()
    {
        for (int z = 0; z < Deep; z++)
        for (int x = 0; x < Wide; x++)
        {
            (int bx, int bz, int id) = Chance.Block(x, z, 13, 41);
            (int sx, int sz, int small) = Chance.Block(x, z, 5, 43);
            float cover = Covered(sx, sz);
            if (cover <= 0) continue;
            float within = Math.Min(1, cover);
            int low = Roof + (int)(26 * (Chance.Rough(bx / 60f, bz / 60f, 0, 45) - 0.5f)) + (int)((1 - within) * 14);
            low -= Chance.Between(0, 9, id, 2, 0, 47) + Chance.Between(0, 2, small, 3, 0, 49);
            // Some blocks hang lower, and end in fingers.
            if (Chance.Of(id, 4, 0, 51) < 0.16f) low -= Chance.Between(6, 34, small, 5, 0, 53);
            int high = Roof + 16 + (int)(within * 22) + Chance.Between(0, 5, id, 6, 0, 55);
            bool dark = Chance.Noise(bx / 44f, bz / 44f, 0, 57) > 0.42f;
            cubes.Column(x, z, low, high, dark ? Stuff.Umber : Stuff.RockDark);
            if (Chance.Of(x / 2, z / 2, 0, 59) < 0.5f) cubes.Column(x, z, high - 1, high, Stuff.Snow);
        }
    }

    /// <summary>Square posts that stand close, the tallest in the middle.</summary>
    private void Spire(int x, int z, float reach, int high, uint seed)
    {
        int foot = Ground(x, z);
        for (int dz = (int)-reach; dz <= reach; dz++)
        for (int dx = (int)-reach; dx <= reach; dx++)
        {
            (int bx, int bz, int id) = Chance.Block(dx + 100, dz + 100, 3, seed);
            float off = new Vector2(bx - 100, bz - 100).Length() / reach;
            if (off > 1) continue;
            float tall = high * MathF.Pow(1 - off, 1.15f) * (0.62f + 0.48f * Chance.Of(id, 0, 0, seed + 1)) + 3;
            int from = Math.Min(foot, Ground(x + dx, z + dz)) - 4;
            cubes.Column(x + dx, z + dz, from, foot + (int)tall, Chance.Of(id, 1, 0, seed) < 0.2f ? Stuff.RockDark : Stuff.Rock);
        }
    }

    /// <summary>Blocks that came down once.</summary>
    private void Rubble()
    {
        for (int index = 0; index < 150; index++)
        {
            int x = Chance.Between(30, Wide - 30, index, 0, 0, 71), z = Chance.Between(40, Deep - 60, index, 1, 0, 71), y = Ground(x, z);
            if (y > Levels[3] + 4) continue;
            (int wide, int high, int deep) = (Chance.Between(3, 9, index, 2, 0, 71), Chance.Between(2, 6, index, 3, 0, 71), Chance.Between(3, 9, index, 4, 0, 71));
            cubes.Box(x, y - 2, z, x + wide, y + high, z + deep, (ushort)(index % 5 == 0 ? Stuff.RockDark : Stuff.Rock));
        }
    }

    /// <summary>Moss on what faces up, seams of ore, dark beds in the rock, and pale edges.</summary>
    private void Weather()
    {
        cubes.Surface((x, y, z, slot, open) =>
        {
            Stuff stuff = (Stuff)slot;
            if (stuff is not (Stuff.Rock or Stuff.RockDark)) return slot;
            if ((open & Open.Up) != 0 && Chance.Rough(x / 30f, y / 30f, z / 30f, 81, 3) > 0.52f) return (ushort)(Chance.Of(x, y, z, 83) < 0.6f ? Stuff.RockMossy : Stuff.Moss);
            if (Chance.Noise(x / 7f, y / 5f, z / 7f, 85) > 0.86f && Chance.Noise(x / 60f, y / 60f, z / 60f, 87) > 0.6f && Chance.Of(x, y, z, 89) < 0.6f) return (ushort)Stuff.Ore;
            return slot;
        });
        cubes.Wear(0.5f);
    }

    private void Vines()
    {
        int hung = 0;
        for (int index = 0; index < 2600 && hung < 130; index++)
        {
            int x = Chance.Between(20, Wide - 10, index, 0, 0, 101), z = Chance.Between(20, Deep - 30, index, 1, 0, 101);
            float cover = Covered(x, z);
            // They like the light: most hang along the roof's edge.
            if (cover <= 0.05f || cover > 0.9f && Chance.Of(index, 2, 0, 101) > 0.04f) continue;
            int y = Roof + 10;
            while (y > 120 && cubes.Solid(x, y, z)) y--;
            if (y >= Roof + 10) continue;
            Growth.Vine(cubes, x, y, z, Chance.Between(24, 128, index, 3, 0, 101), Chance.Of(index, 4, 0, 101) < 0.45f ? 2 : 1, (uint)index);
            hung++;
        }
    }

    private void Grow()
    {
        ushort moss = (ushort)Stuff.Moss;
        for (int z = 8; z < Deep - 8; z++)
        for (int x = 8; x < Wide - 8; x++)
        {
            int y = Ground(x, z);
            if (cubes[x, y - 1, z] != moss || cubes.Solid(x, y, z)) continue;
            float thick = Chance.Rough(x / 34f, z / 34f, 0, 111, 3) - 0.40f;
            if (Chance.Of(x, z, 0, 113) > thick * 0.9f) continue;
            Growth.Blade(cubes, x, y, z, 2 + (int)(thick * 14 * Chance.Of(x, z, 1, 113)) + Chance.Between(0, 2, x, z, 2, 113), Stuff.Blade, Stuff.BladeTip);
        }
        for (int index = 0, grown = 0; index < 900 && grown < 34; index++)
        {
            int x = Chance.Between(20, Wide - 20, index, 0, 0, 121), z = Chance.Between(30, Deep - 40, index, 1, 0, 121), y = Ground(x, z);
            if (y > Levels[3] + 3 || cubes.Solid(x, y, z) || cubes.Solid(x, y + 4, z)) continue;
            // They stand in families.
            if (Chance.Noise(x / 40f, z / 40f, 0, 123) < 0.55f) continue;
            grown++;
            if (index % 4 == 0) Growth.Coral(cubes, x, y, z, Chance.Between(12, 26, index, 2, 0, 121), (uint)index);
            else Growth.Mushroom(cubes, x, y, z, Chance.Between(3, 8, index, 2, 0, 121), Chance.Between(2, 4, index, 3, 0, 121));
        }
    }
}
