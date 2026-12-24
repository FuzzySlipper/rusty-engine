namespace CsharpCubeLook;

/// <summary>
/// Ground seen from afar, in cubes that grow with the distance, so that a cube never gets much smaller than
/// a pixel or two. Only what shows of it is there.
/// </summary>
internal abstract class Land(float size)
{
    /// <summary>A cube's edge in metres.</summary>
    public float Size { get; } = size;
    public Cubes Cubes { get; } = new();

    /// <summary>Lays the ground of a rectangle, in metres; <paramref name="skip"/> leaves places out.</summary>
    protected void Lay(float x0, float z0, float x1, float z1, int block, Func<float, float, bool>? skip = null)
    {
        (int fromX, int fromZ, int wide, int deep) = ((int)MathF.Floor(x0 / Size), (int)MathF.Floor(z0 / Size), (int)MathF.Ceiling((x1 - x0) / Size), (int)MathF.Ceiling((z1 - z0) / Size));
        int[] height = new int[wide * deep];
        Parallel.For(0, deep, z =>
        {
            for (int x = 0; x < wide; x++)
            {
                (int bx, int bz, _) = Chance.Block(fromX + x, fromZ + z, block, 7);
                height[x + wide * z] = skip is not null && skip((fromX + x + 0.5f) * Size, (fromZ + z + 0.5f) * Size) ? int.MinValue
                    : (int)MathF.Round(Height(bx * Size, bz * Size) / Size);
            }
        });
        int At(int x, int z, int or) => x < 0 || z < 0 || x >= wide || z >= deep || height[x + wide * z] == int.MinValue ? or : height[x + wide * z];
        for (int z = 0; z < deep; z++)
        for (int x = 0; x < wide; x++)
        {
            int y = height[x + wide * z];
            if (y == int.MinValue) continue;
            int low = Math.Min(Math.Min(At(x - 1, z, y), At(x + 1, z, y)), Math.Min(At(x, z - 1, y), At(x, z + 1, y)));
            // Down to the floor of the lowest chunk that shows, where its underside is one face.
            low = Math.Min(low, y);
            Fill(fromX + x, fromZ + z, (low - 1) & -Cubes.Edge, y, y - low);
        }
    }

    /// <summary>The ground's height at a place, in metres.</summary>
    protected abstract float Height(float x, float z);

    /// <summary>Fills one line of cubes with what the ground is made of there; it falls off by <paramref name="drop"/> cubes beside it.</summary>
    protected abstract void Fill(int x, int z, int low, int high, int drop);

    internal static float Smooth(float from, float to, float value)
    {
        float t = Math.Clamp((value - from) / (to - from), 0, 1);
        return t * t * (3 - 2 * t);
    }
}

/// <summary>The snowy valley before the cave: terraces, a frozen lake, pines, and red mesas behind.</summary>
internal sealed class Valley : Land
{
    private const float Step = 0.75f, Ledge = 6.5f, Lake = -3.4f;

    private Valley(float size) : base(size) { }

    /// <summary>From the cave's mouth to 90 metres off.</summary>
    public static Valley Near()
    {
        Valley valley = new(1f / 8);
        valley.Lay(-56, -92, 96, 1.5f, 5);
        valley.Pines(70, -52, -88, 92, -7, 26, 62);
        for (int index = 0; index < 5; index++)
            valley.Post(Chance.Between(-30, 78, index, 0, 0, 251), Chance.Between(-86, -22, index, 1, 0, 251), 12 + 2 * index, 170 + 26 * index, (uint)index);
        return valley;
    }

    public static Valley Far()
    {
        Valley valley = new(1f / 2);
        valley.Lay(-300, -420, 340, -90, 4);
        valley.Lay(-300, -90, -56, 20, 4);
        valley.Lay(96, -90, 340, 20, 4);
        valley.Pines(320, -220, -300, 260, -94, 9, 22);
        return valley;
    }

    protected override float Height(float x, float z)
    {
        float away = -z, aside = MathF.Abs(x - 20);
        float roll = Chance.Rough(x / 36, z / 36, 0, 201) - 0.44f;
        float high = -2.9f + Math.Max(0, roll) * 26 * Smooth(4, 40, away) + Smooth(30, 90, aside) * 5 + Smooth(60, 160, away) * 4;
        // The lake lies a little to the right of the way out.
        float lake = MathF.Sqrt((x - 34) * (x - 34) / 700 + (z + 40) * (z + 40) / 330) + (Chance.Rough(x / 14, z / 14, 0, 203) - 0.5f) * 0.7f;
        high = float.Lerp(Lake, high, Smooth(0.86f, 1.05f, lake));
        float mesa = Chance.Rough(x / 80 + 3, z / 80, 0, 205, 3) + 0.10f * Smooth(120, 260, away) + 0.12f * Smooth(110, 220, aside);
        high = MathF.Round(high / Step) * Step;
        // A mesa's walls stand in a few tall ledges, each broken in its own way.
        float wall = Smooth(0.54f, 0.64f, mesa) * (15 + 34 * Chance.Noise(x / 64, z / 64, 0, 207)) * Smooth(64, 120, away + aside * 0.5f);
        float ledges = MathF.Floor(wall / Ledge + 0.7f * Chance.Noise(x / 9, z / 9, 0, 209));
        return high + ledges * Ledge + (ledges > 0 ? 1.5f * MathF.Round(2 * Chance.Noise(x / 17, z / 17, 0, 219)) : 0);
    }

    protected override void Fill(int x, int z, int low, int high, int drop)
    {
        float top = high * Size;
        bool ice = top <= Lake + 0.4f;
        // Snow slides off an edge that falls away.
        int snow = ice ? 0 : drop * Size > 3 ? 0 : 1 + (int)(0.35f / Size) + (Chance.Of(x, z, 0, 211) < 0.4f ? 1 : 0);
        bool bare = !ice && Chance.Rough(x * Size / 22, z * Size / 22, 0, 213) > 0.68f;
        // Grey rock below, red above it, and where one gives way to the other rises and falls.
        int red = Math.Clamp((int)((Chance.Rough(x * Size / 26, z * Size / 26, 0, 215, 3) - 0.42f) * 44 / Size), low, Math.Max(low, high - snow));
        cubes(low, red, Stuff.FarRock);
        cubes(red, high - snow, Stuff.Strata);
        if (ice) cubes(high - 1, high, Chance.Rough(x * Size / 7, z * Size / 7, 0, 217) > 0.6f ? Stuff.Snow : Stuff.Ice);
        else cubes(high - snow, high, bare ? Stuff.StrataWorn : Stuff.Snow);
        void cubes(int from, int to, Stuff stuff) => Cubes.Column(x, z, from, to, stuff);
    }

    private void Pines(int count, int x0, int z0, int x1, int z1, int least, int most)
    {
        for (int index = 0, grown = 0; index < count * 6 && grown < count; index++)
        {
            float x = x0 + (x1 - x0) * Chance.Of(index, 0, 0, 221), z = z0 + (z1 - z0) * Chance.Of(index, 1, 0, 221), y = Height(x, z);
            if (y < Lake + 0.5f || Chance.Noise(x / 18, z / 18, 0, 223) < 0.5f) continue;
            grown++;
            Growth.Pine(Cubes, (int)(x / Size), (int)(y / Size), (int)(z / Size), Chance.Between(least, most, index, 2, 0, 221), Stuff.PineLeaf, Stuff.Bark, Stuff.Snow, (uint)index);
        }
    }

    /// <summary>A pillar that stands alone, its roof long gone.</summary>
    private void Post(float x, float z, int radius, int high, uint seed)
    {
        (int px, int pz, int foot) = ((int)(x / Size), (int)(z / Size), (int)(Height(x, z) / Size) - 6);
        new Masonry(radius, 0.5f, 0.4f, 0.55f, 0.2f, Stuff.FarRock, Stuff.FarRock).Raise(Cubes, px, pz, foot, foot + high, seed + 240);
        new Masonry(radius * 1.25f, 0, 0, 0, 0, Stuff.Snow, Stuff.Snow).Raise(Cubes, px, pz, foot + high, foot + high + 5, seed + 260);
    }
}
