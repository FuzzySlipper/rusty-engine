using System.Numerics;

namespace CsharpCubeLook;

/// <summary>
/// A small house: coursed stone below, a timber frame filled with plaster above that stands out over it, a
/// shingled gable that has sagged a little, a round stair tower at one corner and a chimney at the other end.
/// Local cubes: x along the front from its left end, y up from the floor, z out toward whoever comes to the
/// door, 0 the front wall's own face.
/// </summary>
internal sealed class House(Cubes cubes, int originX, int floor, int originZ)
{
    private const int Wide = 138, Deep = 100, Wall = 6, Ground = 46, Upper = 86, Jetty = 5, Eaves = 9, DoorAt = 60, DoorWide = 18, DoorHigh = 34;
    private const int TowerX = 2, TowerZ = -12, TowerRadius = 27, TowerHigh = 122;

    private ushort this[int x, int y, int z]
    {
        get => cubes[originX + x, floor + y, originZ + z];
        set => cubes[originX + x, floor + y, originZ + z] = value;
    }

    private void Box(int x, int y, int z, int wide, int high, int deep, Stuff stuff) =>
        cubes.Box(originX + x, floor + y, originZ + z, originX + x + wide, floor + y + high, originZ + z + deep, (ushort)stuff);

    public void Build()
    {
        Box(0, -14, -Deep, Wide, 13, Deep, Stuff.Mortar);
        Box(Wall, 0, -Deep + Wall, Wide - 2 * Wall, Ground + 3, Deep - 2 * Wall, Stuff.Air);
        Box(Wall, -1, -Deep + Wall, Wide - 2 * Wall, 1, Deep - 2 * Wall, Stuff.Planks);
        Stonework();
        UpperFloor();
        Roof();
        Dormer(88);
        Tower();
        Chimney();
        Openings();
        Inside();
    }

    /// <summary>Where smoke leaves the chimney, in cubes.</summary>
    public Vector3 Smoke => new(originX + Wide + 6, floor + 196, originZ - Deep / 2);

    /// <summary>Where the lantern by the door hangs, in cubes.</summary>
    public Vector3 Lantern => new(originX + DoorAt + DoorWide + 9.5f, floor + 31, originZ + 7);

    /// <summary>The candle on the table, in cubes.</summary>
    public Vector3 Table => new(originX + 79.5f, floor + 22, originZ - Deep / 2 - 1.5f);

    /// <summary>The hearth's fire, in cubes.</summary>
    public Vector3 Hearth => new(originX + Wide - 16, floor + 10, originZ - Deep / 2);

    // ---- stone ----

    /// <summary>One face of coursed stone: blocks of uneven length with their joints set back.</summary>
    /// <param name="along">A cube's place along the wall, and how far out it lies: 0 the face, 1 a block that stands proud.</param>
    private static Stuff Stone(int along, int y, int depth, uint seed)
    {
        const int courseHigh = 6;
        int course = (int)MathF.Floor(y / (float)courseHigh), row = y - course * courseHigh;
        int wide = 9 + (int)(Chance.Mix(course, 0, 0, seed) % 5), at = along + 60 * wide + (int)(Chance.Mix(course, 1, 0, seed) % 11);
        int block = at / wide, place = at % wide;
        bool joint = row == 0 || place == 0;
        int proud = joint ? -1 : Chance.Of(course, block, 2, seed) < 0.24f ? 1 : 0;
        return depth > proud ? Stuff.Air : joint ? Stuff.Mortar : Stuff.Brick;
    }

    private void Stonework()
    {
        for (int y = -8; y < Ground; y++)
        {
            for (int x = -1; x <= Wide; x++)
            for (int depth = -Wall; depth <= 1; depth++)
            {
                // Quoins hold the corners.
                bool quoin = (x < 9 + (y + 80) / 7 % 2 * 5 || x >= Wide - 9 - (y + 80) / 7 % 2 * 5) && (y + 80) % 7 != 0;
                Stuff front = quoin && depth <= 1 && x >= 0 && x < Wide ? Stuff.BrickWorn : Stone(x, y, depth, 401), back = Stone(x, y, depth, 402);
                if (front != Stuff.Air && x >= 0 && x < Wide) this[x, y, depth - 1] = (ushort)front;
                if (back != Stuff.Air && x >= 0 && x < Wide) this[x, y, -Deep - depth] = (ushort)back;
            }
            for (int z = -Deep; z < 0; z++)
            for (int depth = -Wall; depth <= 1; depth++)
            {
                Stuff left = Stone(-z, y, depth, 403), right = Stone(-z, y, depth, 404);
                if (left != Stuff.Air) this[-depth, y, z] = (ushort)left;
                if (right != Stuff.Air) this[Wide - 1 + depth, y, z] = (ushort)right;
            }
        }
        // A plinth of bigger stones that the wall stands on.
        for (int x = -2; x < Wide + 2; x++)
        for (int y = -8; y < 4 + (int)(Chance.Mix((x + 40) / 12, 0, 0, 409) % 3); y++)
            if ((x + 40) % 12 != 0) this[x, y, 1] = this[x, y, -Deep - 2] = (ushort)Stuff.Brick;
    }

    // ---- timber ----

    private void UpperFloor()
    {
        int x0 = -3, x1 = Wide + 3, z0 = -Deep - Jetty, z1 = Jetty;
        // The joists the floor stands on, their ends showing under it.
        for (int x = 2; x < Wide; x += 13) Box(x, Ground - 2, z0 - 1, 5, 5, z1 - z0 + 2, Stuff.Timber);
        Box(x0, Ground + 3, z0, x1 - x0, 2, z1 - z0, Stuff.Planks);
        Frame(x1 - x0, 401, (u, y, n, stuff) => this[x0 + u, y, z1 - 1 + n] = (ushort)stuff, [38, 100]);
        Frame(x1 - x0, 411, (u, y, n, stuff) => this[x0 + u, y, z0 - n] = (ushort)stuff, [30, 84]);
        Frame(z1 - z0, 421, (u, y, n, stuff) => this[x0 - n, y, z0 + u] = (ushort)stuff, [54]);
        Frame(z1 - z0, 431, (u, y, n, stuff) => this[x1 - 1 + n, y, z0 + u] = (ushort)stuff, [20, 90]);
    }

    /// <summary>Posts, rails and braces that stand a cube out of the plaster between them.</summary>
    private static void Frame(int length, uint seed, Action<int, int, int, Stuff> put, int[] windows)
    {
        for (int y = Ground + 3; y < Upper; y++)
        for (int u = 0; u < length; u++)
        {
            for (int n = -5; n <= 0; n++) put(u, y, n, n > -4 ? Stuff.Plaster : Stuff.Planks);
            int bay = length / Math.Max(1, (int)MathF.Round(length / 26f)), within = u % bay;
            bool post = u < 6 || u >= length - 6 || within < 4 && u < length - 8, rail = y < Ground + 8 || y >= Upper - 5 || y is >= Ground + 23 and < Ground + 26;
            // A brace leans in every bay at an end.
            int rise = y - Ground - 8;
            bool brace = (u < bay && Math.Abs(u - 5 - rise * 0.62f) < 2.4f || u >= length - bay && Math.Abs(length - 1 - u - 5 - rise * 0.62f) < 2.4f) && rise >= 0;
            if (post || rail || brace) put(u, y, 1, Stuff.Timber);
        }
        foreach (int window in windows) Window(window, Ground + 10, 15, 17, put, true, window > 90);
    }

    /// <summary>A window with a frame, a cross of bars, lit from behind, and shutters where they fit.</summary>
    private static void Window(int u, int y, int wide, int high, Action<int, int, int, Stuff> put, bool shutters, bool lit = true)
    {
        for (int b = -2; b < high + 2; b++)
        for (int a = -2; a < wide + 2; a++)
        {
            bool frame = a < 0 || b < 0 || a >= wide || b >= high, bar = a == wide / 2 || b == high / 2 || b == high - 4 && high > 16;
            for (int n = -4; n <= 1; n++) put(u + a, y + b, n, Stuff.Air);
            if (frame)
            {
                for (int n = -4; n <= 2; n++) put(u + a, y + b, n, Stuff.Timber);
            }
            else
            {
                put(u + a, y + b, -3, lit ? Stuff.WindowGlow : Stuff.Glass);
                if (bar) put(u + a, y + b, -2, Stuff.TimberWorn);
            }
        }
        // The sill sticks out.
        for (int a = -3; a < wide + 3; a++) for (int n = 1; n <= 3; n++) put(u + a, y - 3, n, Stuff.Timber);
        if (!shutters) return;
        foreach (int side in (int[])[-11, wide + 3])
        for (int b = 0; b < high; b++)
        for (int a = 0; a < 8; a++)
        {
            bool edge = a is 0 or 7 || b < 2 || b >= high - 2 || b is 8 or 9;
            put(u + side + a, y + b, 2, Stuff.Planks);
            if (edge) put(u + side + a, y + b, 3, Stuff.Planks);
        }
    }

    // ---- roof ----

    private const int RowDeep = 5, RowRise = 6, ShingleWide = 6;

    /// <summary>
    /// The roof's height above the floor at a place. Its rows of shingles lie all but flat, each a good step over
    /// the last, and it dips a little toward its middle.
    /// </summary>
    private static int RoofAt(int x, int z)
    {
        int inward = Inward(z), row = inward / RowDeep;
        float sag = 3.4f * MathF.Sin(MathF.PI * Math.Clamp((x + 8) / (Wide + 16f), 0, 1)) * inward / 64f;
        return Upper - 11 + row * RowRise + inward % RowDeep * 2 / RowDeep - (int)sag;
    }

    /// <summary>How far in from the nearer eaves a place lies.</summary>
    private static int Inward(int z) => Math.Min(z + Deep + Jetty + Eaves, Jetty + Eaves - 1 - z);

    /// <summary>One upright line of cubes of a roof laid in rows: an open joint under each row's lip, and no two shingles alike.</summary>
    /// <param name="along">Its place along the row, and <paramref name="place"/> how far it is in from the row's lip.</param>
    private static void Shingles(int along, int row, int place, uint seed, int top, Action<int, int, Stuff> column)
    {
        int at = along + 400 + row % 2 * (ShingleWide / 2), shingle = at / ShingleWide;
        bool split = at % ShingleWide == 0 && place < 3;
        float kind = Chance.Of(shingle, row, 1, seed);
        int lift = Chance.Of(shingle, row, 0, seed) < 0.24f ? 1 : 0;
        Stuff stuff = kind < 0.28f ? Stuff.ShingleDark : kind > 0.82f ? Stuff.ShingleWorn : Stuff.Shingle;
        int crown = top + lift - (split ? 1 : 0);
        if (place == 0)
        {
            // The lip hangs over the row below it.
            column(crown - 2, crown, stuff);
            column(top - RowRise - 3, top - RowRise + 1, Stuff.ShingleDark);
        }
        else column(top - RowRise - 1, crown, stuff);
    }

    private void Roof()
    {
        for (int x = -10; x < Wide + 10; x++)
        for (int z = -Deep - Jetty - Eaves; z < Jetty + Eaves; z++)
        {
            int top = RoofAt(x, z) + 1, inward = Inward(z);
            Shingles(x, inward / RowDeep, inward % RowDeep, z > -Deep / 2 ? 441u : 442u, top, (from, to, stuff) => Box(x, from, z, 1, to - from, 1, stuff));
            if (x is < -7 or >= Wide + 7) Box(x, top - 11, z, 1, 5, 1, Stuff.Timber);
        }
        // The ridge.
        for (int x = -11; x < Wide + 11; x++)
        {
            int z = -Deep / 2, top = RoofAt(x, z);
            Box(x, top - 2, z - 3, 1, 6 + ((x + 60) % 9 < 4 ? 1 : 0), 6, Stuff.ShingleWorn);
        }
        // What closes both ends: plaster with a post and rails.
        foreach (int end in (int[])[-3, Wide - 3])
        for (int z = -Deep - Jetty; z < Jetty; z++)
        for (int y = Upper; y < RoofAt(0, z) - 3; y++)
        {
            int out_ = end < 0 ? end - 1 : end + 6;
            Box(end, y, z, 6, 1, 1, Stuff.Plaster);
            int off = Math.Abs(z + Deep / 2);
            if (off < 3 || (y - Upper) % 24 < 4 || Math.Abs(off - (y - Upper) * 0.7f) < 2) this[out_, y, z] = (ushort)Stuff.Timber;
        }
    }

    /// <summary>A window with a little gable of its own that looks out of the roof.</summary>
    private void Dormer(int middle)
    {
        const int half = 13, front = -8;
        int foot = RoofAt(middle, front) - 2, eave = foot + 24;
        for (int z = front; z > -Deep / 2; z--)
        for (int off = -half - 4; off <= half + 4; off++)
        {
            int top = eave + (int)((half + 4 - Math.Abs(off)) * 1.1f), roof = RoofAt(middle + off, z), back = front - z;
            if (Math.Abs(off) <= half)
                for (int y = roof - 6; y < top - 2; y++) this[middle + off, y, z] = (ushort)(z == front ? Stuff.Plaster : Math.Abs(off) > half - 3 ? Stuff.Planks : Stuff.Air);
            // Its rows run up from its own eaves.
            int inward = half + 4 - Math.Abs(off), row = inward / 4;
            Stuff stuff = Chance.Of(back / 5, row, off > 0 ? 1 : 0, 445) < 0.3f ? Stuff.ShingleDark : Stuff.Shingle;
            if (top > roof) Box(middle + off, Math.Max(top - 4, roof - 2), z, 1, Math.Min(5, top - roof + 3) + (inward % 4 == 0 ? 1 : 0), 1, stuff);
        }
        for (int off = -half - 4; off <= half + 4; off++) Box(middle + off, eave + (int)((half + 4 - Math.Abs(off)) * 1.1f) - 4, front + 1, 1, 6, 4, off % 6 == 0 ? Stuff.ShingleWorn : Stuff.Shingle);
        foreach (int off in (int[])[-half, half - 2]) Box(middle + off, foot, front + 1, 3, 26, 1, Stuff.Timber);
        Window(middle - 6, foot + 6, 13, 15, (u, y, n, stuff) => this[u, y, front + n] = (ushort)stuff, false, false);
    }

    // ---- tower and chimney ----

    private void Tower()
    {
        for (int y = -10; y < TowerHigh; y++)
        {
            bool band = y is Ground + 2 or Ground + 3 or Upper + 2 or Upper + 3;
            int flare = y >= TowerHigh - 12 ? (y - TowerHigh + 14) / 3 : 0, reach = TowerRadius + 6;
            for (int dz = -reach; dz <= reach; dz++)
            for (int dx = -reach; dx <= reach; dx++)
            {
                float off = MathF.Sqrt(dx * dx + dz * dz);
                if (off > reach) continue;
                float around = MathF.Atan2(dz, dx) * TowerRadius;
                int depth = (int)MathF.Ceiling(off - TowerRadius - flare);
                Stuff stuff = depth < -Wall ? Stuff.Air : band && depth <= 1 ? Stuff.BrickWorn : Stone((int)around + 200, y, depth, 451);
                if (stuff != Stuff.Air || depth < -Wall) this[TowerX + dx, y, TowerZ + dz] = (ushort)stuff;
            }
        }
        // A cone that curves out over the wall, in rows that each hang over the one below.
        const int tall = 95;
        for (int y = 0; y < tall; y++)
        {
            int row = y / 5, place = y % 5;
            float radius = (TowerRadius + 10) * MathF.Pow(1 - row * 5 / (float)tall, 1.28f) + 1.4f - (place == 0 && row > 0 ? 1.6f : 0) - place * 0.22f;
            for (int dz = -40; dz <= 40; dz++)
            for (int dx = -40; dx <= 40; dx++)
            {
                float off = MathF.Sqrt(dx * dx + dz * dz), around = MathF.Atan2(dz, dx) * MathF.Max(2, radius / 5.4f) + row % 2 * 0.5f;
                int shingle = (int)MathF.Floor(around);
                float kind = Chance.Of(shingle, row, 1, 457), out_ = radius + (Chance.Of(shingle, row, 0, 455) < 0.25f ? 0.8f : 0);
                Stuff stuff = place == 0 || kind < 0.28f ? Stuff.ShingleDark : kind > 0.82f ? Stuff.ShingleWorn : Stuff.Shingle;
                if (off <= out_ && (off > out_ - 7 || y < 3)) this[TowerX + dx, TowerHigh + y, TowerZ + dz] = (ushort)stuff;
            }
        }
        Box(TowerX - 1, TowerHigh + tall - 2, TowerZ - 1, 2, 12, 2, Stuff.TimberWorn);
        // Slits of windows, one over the other.
        foreach (int y in (int[])[14, Ground + 14, Upper + 9])
        {
            Window(TowerX - 5, y, 9, 17, (u, v, n, stuff) => this[u, v, TowerZ + TowerRadius - 1 + n] = (ushort)stuff, false, y == Ground + 14);
            Window(TowerZ - 5, y, 9, 17, (u, v, n, stuff) => this[TowerX - TowerRadius + 1 - n, v, u] = (ushort)stuff, false, false);
        }
    }

    private void Chimney()
    {
        const int top = 192, roof = 150;
        int z0 = -Deep / 2 - 14;
        for (int y = -8; y < top; y++)
        {
            // It draws in above the hearth, and once more over the roof.
            int inset = y < 40 ? 0 : y < 52 ? (y - 40) / 3 : y < roof ? 4 : Math.Min(7, 4 + (y - roof) / 2);
            int near = Wide - 2 + Math.Max(0, inset - 4);
            for (int z = z0 + inset; z < z0 + 28 - inset; z++)
            for (int x = near; x < Wide + 15 - inset / 2; x++)
            {
                bool face = z == z0 + inset || z == z0 + 27 - inset || x == near || x == Wide + 14 - inset / 2;
                bool joint = y % 6 == 0 || (x + z + y / 6 * 5) % 11 == 0;
                if (face && joint) this[x, y, z] = 0;
                else this[x, y, z] = (ushort)(joint ? Stuff.Mortar : Stuff.Brick);
            }
        }
        for (int step = 0; step < 3; step++) Box(Wide - 1 - step, top - 6 + step * 2, z0 + 5 - step, 15 + step * 2, 2, 18 + step * 2, Stuff.BrickWorn);
        // The flue, black with soot, and two pots on it.
        Box(Wide + 3, 56, z0 + 9, 7, top - 58, 10, Stuff.Dark);
        Box(Wide + 4, 57, z0 + 10, 5, top - 59, 8, Stuff.Air);
        foreach (int z in (int[])[z0 + 6, z0 + 16])
        {
            Box(Wide + 4, top, z, 6, 9, 6, Stuff.Shingle);
            Box(Wide + 5, top - 2, z + 1, 4, 12, 4, Stuff.Air);
        }
    }

    // ---- ways in ----

    private void Openings()
    {
        // The door: an arch in the wall, a frame, and a leaf that stands open.
        for (int y = 0; y < DoorHigh + 6; y++)
        for (int u = -4; u < DoorWide + 4; u++)
        {
            float middle = (DoorWide - 1) / 2f, arch = DoorHigh - 7 + 7 * MathF.Sqrt(Math.Max(0, 1 - MathF.Pow((u - middle) / (DoorWide / 2f), 2)));
            float ring = DoorHigh - 5 + 10 * MathF.Sqrt(Math.Max(0, 1 - MathF.Pow((u - middle) / (DoorWide / 2f + 4), 2)));
            bool open = u >= 0 && u < DoorWide && y < arch;
            if (open) Box(DoorAt + u, y, -Wall - 2, 1, 1, Wall + 5, Stuff.Air);
            else if (y < ring) Box(DoorAt + u, y, -Wall - 1, 1, 1, Wall + 3, (y + u) % 6 == 0 ? Stuff.Mortar : Stuff.BrickWorn);
        }
        Box(DoorAt + DoorWide - 1, 0, -Wall - 17, 2, DoorHigh - 6, 16, Stuff.Planks);
        foreach (int y in (int[])[4, 21]) Box(DoorAt + DoorWide - 2, y, -Wall - 17, 1, 2, 14, Stuff.Dark);
        Box(DoorAt - 6, -4, 0, DoorWide + 12, 4, 9, Stuff.CobbleLight);
        Box(DoorAt - 10, -7, 0, DoorWide + 20, 4, 17, Stuff.Cobble);
        // A lantern on an iron arm.
        int lx = DoorAt + DoorWide + 7;
        Box(lx + 2, 37, 0, 2, 2, 9, Stuff.Dark);
        Box(lx + 2, 35, 6, 1, 2, 1, Stuff.Dark);
        Box(lx, 27, 4, 5, 8, 5, Stuff.Dark);
        Box(lx, 28, 5, 5, 5, 3, Stuff.WindowGlow);
        Box(lx + 1, 28, 4, 3, 5, 5, Stuff.WindowGlow);
        Window(98, 14, 17, 19, (u, y, n, stuff) => this[u, y, n - 1] = (ushort)stuff, true);
        Window(34, 14, 13, 17, (u, y, n, stuff) => this[u, y, n - 1] = (ushort)stuff, false);
        Window(28, 14, 15, 17, (u, y, n, stuff) => this[u, y, -Deep + 1 - n] = (ushort)stuff, false);
        Window(92, 14, 15, 17, (u, y, n, stuff) => this[u, y, -Deep + 1 - n] = (ushort)stuff, false);
    }

    private void Inside()
    {
        // The hearth, a table with two stools, and a rag rug.
        int z = -Deep / 2;
        Box(Wide - Wall - 14, 0, z - 17, 14, 30, 34, Stuff.Brick);
        Box(Wide - Wall - 14, 0, z - 10, 11, 18, 20, Stuff.Air);
        Box(Wide - Wall - 9, 0, z - 6, 6, 2, 12, Stuff.Bark);
        for (int u = -5; u < 5; u++) Box(Wide - Wall - 7, 2, z + u, 3, Chance.Between(1, 6, u, 0, 0, 461), 1, u % 3 == 0 ? Stuff.RedGlow : Stuff.AmberGlow);
        Box(Wide - Wall - 16, 30, z - 19, 16, 3, 38, Stuff.Timber);
        Box(66, 12, z - 12, 30, 2, 22, Stuff.Planks);
        foreach ((int x, int at) in ((int, int)[])[(67, z - 11), (93, z - 11), (67, z + 7), (93, z + 7)]) Box(x, 0, at, 2, 12, 2, Stuff.Timber);
        foreach (int x in (int[])[74, 86]) Box(x, 0, z + 14, 7, 8, 7, Stuff.Timber);
        Box(77, 14, z - 4, 5, 1, 5, Stuff.Dark);
        Box(79, 15, z - 2, 1, 4, 1, Stuff.White);
        Box(79, 19, z - 2, 1, 2, 1, Stuff.AmberGlow);
        for (int x = 56; x < 104; x++) for (int at = z - 22; at < z + 24; at++) if ((x + at) % 2 == 0 || (x / 6 + at / 6) % 2 == 0) this[x, -1, at] = (ushort)((at + 200) / 5 % 3 == 0 ? Stuff.Red : (at + 200) / 5 % 3 == 1 ? Stuff.Ochre : Stuff.Plaster);
        for (int x = 8; x < Wide - 8; x += 26) Box(x, Ground - 6, -Deep + Wall, 5, 6, Deep - 2 * Wall, Stuff.Timber);
    }
}
