namespace CsharpCubeLook;

/// <summary>
/// A wall as someone in the room sees it: u runs along it to their right, v up it, and n out of it toward
/// them, 0 the first cube in front of it and -1 the wall's own first cube.
/// </summary>
internal readonly record struct Side(Cubes Cubes, (int X, int Y, int Z) Origin, (int X, int Z) Right, (int X, int Z) Out)
{
    /// <summary>The wall of a room that lies this way from it, from its left end.</summary>
    public static Side Facing(Cubes cubes, int x0, int z0, int x1, int z1, int floor, (int X, int Z) away) => away switch
    {
        (0, -1) => new(cubes, (x0, floor, z0), (1, 0), (0, 1)),
        (0, 1) => new(cubes, (x1 - 1, floor, z1 - 1), (-1, 0), (0, -1)),
        (-1, 0) => new(cubes, (x0, floor, z1 - 1), (0, -1), (1, 0)),
        _ => new(cubes, (x1 - 1, floor, z0), (0, 1), (-1, 0)),
    };

    public ushort this[int u, int v, int n]
    {
        get => Cubes[Origin.X + Right.X * u + Out.X * n, Origin.Y + v, Origin.Z + Right.Z * u + Out.Z * n];
        set => Cubes[Origin.X + Right.X * u + Out.X * n, Origin.Y + v, Origin.Z + Right.Z * u + Out.Z * n] = value;
    }

    /// <summary>The same wall from another place on it.</summary>
    public Side At(int u, int v, int n = 0) => this with
    {
        Origin = (Origin.X + Right.X * u + Out.X * n, Origin.Y + v, Origin.Z + Right.Z * u + Out.Z * n),
    };

    /// <summary>Fills a box that starts at u, v, n and is so wide, high and deep; deep counts toward the room.</summary>
    public void Put(int u, int v, int n, int wide, int high, int deep, Stuff stuff)
    {
        for (int c = n; c < n + deep; c++)
        for (int b = v; b < v + high; b++)
        for (int a = u; a < u + wide; a++)
            this[a, b, c] = (ushort)stuff;
    }

    /// <summary>Opens a hole from the wall's face inward, its back made of something.</summary>
    public void Sink(int u, int v, int wide, int high, int deep, Stuff back)
    {
        Put(u, v, -deep, wide, high, deep, Stuff.Air);
        Put(u, v, -deep - 1, wide, high, 1, back);
    }

    /// <summary>A rim of cubes about a box on the wall.</summary>
    public void Rim(int u, int v, int n, int wide, int high, int deep, int thick, Stuff stuff)
    {
        Put(u, v, n, wide, thick, deep, stuff);
        Put(u, v + high - thick, n, wide, thick, deep, stuff);
        Put(u, v + thick, n, thick, high - 2 * thick, deep, stuff);
        Put(u + wide - thick, v + thick, n, thick, high - 2 * thick, deep, stuff);
    }

    /// <summary>
    /// A band along the whole wall. Where the wall turns away at an end, the band goes round the corner.
    /// </summary>
    public void Band(int v, int high, int deep, int length, (bool Left, bool Right) turns, Stuff stuff)
    {
        for (int n = 0; n < deep; n++)
        {
            int from = turns.Left ? -n - 1 : 0, to = length + (turns.Right ? n + 1 : 0);
            Put(from, v, n, to - from, high, 1, stuff);
        }
    }

    /// <summary>A pipe along the wall or up it, round as cubes can be.</summary>
    /// <param name="n">Of its middle.</param>
    public void Pipe(int u, int v, int n, int long_, bool up, int thick, Stuff stuff)
    {
        float middle = (thick - 1) / 2f, reach = thick / 2f + (thick > 3 ? 0.12f : -0.25f);
        for (int along = 0; along < long_; along++)
        for (int b = 0; b < thick; b++)
        for (int a = 0; a < thick; a++)
        {
            float off = MathF.Sqrt((a - middle) * (a - middle) + (b - middle) * (b - middle));
            if (off > reach) continue;
            if (up) this[u + a, v + along, n + b] = (ushort)stuff;
            else this[u + along, v + a, n + b] = (ushort)stuff;
        }
    }
}
