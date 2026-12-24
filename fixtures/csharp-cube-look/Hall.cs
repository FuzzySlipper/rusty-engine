using System.Numerics;

namespace CsharpCubeLook;

/// <summary>How much of a wall's detail stands out of it.</summary>
internal enum Relief
{
    /// <summary>Pictures on flat walls.</summary>
    Plain,
    /// <summary>Grooves, belts, rivets, kerbs, cornices and door frames.</summary>
    Light,
    /// <summary>All that, and pipes, vents, screens, ribs, beams, lamps sunk into the ceiling, and a floor with depth.</summary>
    Rich,
}

/// <summary>
/// The middle hall of a foundry, 9 by 9 metres and 3.5 high, with four pillars and a way out on every side:
/// one of Tales Doom's rooms, dressed by rules that only need the room's plan. A wall is cut into bays, and
/// each bay takes a module for its lower and its upper half by its place.
/// </summary>
internal sealed class Hall(Cubes cubes, Relief relief)
{
    private const int M = CubeWorld.PerMetre;
    /// <summary>Metres from the world's origin to the plan's first corner; Tales Doom's own places.</summary>
    private const int FromX = 7, FromZ = 10;
    private const int High = 56, DoorHigh = 40, Under = 16, Over = 12;
    private const int KerbTop = 4, BeltFrom = 22, BeltTop = 27, CorniceFrom = 48, RibWide = 6;

    // '.' open, 'd' a low way through, 'o' a pillar, 'l' a pillar with lamps in it.
    private static readonly string[] Plan =
    [
        "######################",
        "#####...........######",
        "#####...........######",
        "#####...........######",
        "#####...........######",
        "#########ddd##########",
        "#########ddd##########",
        "#######.......########",
        "#...##.........#######",
        "#...##..o...o..##....#",
        "#...dd.........dd....#",
        "#...dd.........dd....#",
        "#...dd.........dd....#",
        "#...##..l...l..##....#",
        "#...##.........#######",
        "#######.......########",
        "#########ddd##########",
        "#########ddd##########",
        "#######.......########",
        "#######.......########",
        "#######.......########",
        "#######.......########",
        "######################",
    ];

    /// <summary>What a room's walls are made of.</summary>
    private readonly record struct Scheme(Stuff Main, Stuff Second, Stuff Trim, Stuff Frame);

    private static readonly Scheme
        Atrium = new(Stuff.Panel, Stuff.Olive, Stuff.Dark, Stuff.Steel),
        Passage = new(Stuff.Olive, Stuff.Olive, Stuff.Dark, Stuff.Steel),
        Beyond = new(Stuff.Steel, Stuff.Dark, Stuff.Dark, Stuff.Steel),
        Pillar = new(Stuff.Panel, Stuff.Ochre, Stuff.Dark, Stuff.Steel);

    private bool Light => relief >= Relief.Light;
    private bool Rich => relief == Relief.Rich;

    /// <summary>The middle of the hall's floor, in metres.</summary>
    public static Vector3 Middle => new(17.5f, 0, 21.5f);

    public void Build()
    {
        Shell();
        Floor();
        Ceiling();
        foreach ((int X, int Z) away in ((int, int)[])[(0, -1), (0, 1), (-1, 0), (1, 0)]) Walls(away);
        Doorways();
        if (Rich) Props();
        if (Light) cubes.Wear(0.5f);
    }

    private static char At(int x, int z) => x >= 0 && z >= 0 && z < Plan.Length && x < Plan[0].Length ? Plan[z][x] : '#';

    private static bool Open(int x, int z) => At(x, z) is '.' or 'd';

    private static int Ceil(int x, int z) => At(x, z) == 'd' ? DoorHigh : High;

    private static bool InAtrium(int x, int z) => x is >= 6 and <= 14 && z is >= 7 and <= 15;

    private static (int X, int Z) Cube(int x, int z) => ((x + FromX) * M, (z + FromZ) * M);

    /// <summary>The room cut out of concrete.</summary>
    private void Shell()
    {
        for (int z = 0; z < Plan.Length; z++)
        for (int x = 0; x < Plan[0].Length; x++)
        {
            (int cx, int cz) = Cube(x, z);
            bool near = Enumerable.Range(-1, 3).Any(dz => Enumerable.Range(-1, 3).Any(dx => Open(x + dx, z + dz)));
            if (!near) continue;
            cubes.Box(cx, -Under, cz, cx + M, 0, cz + M, (ushort)Stuff.Concrete);
            cubes.Box(cx, Open(x, z) ? Ceil(x, z) : 0, cz, cx + M, High + Over, cz + M, (ushort)Stuff.Concrete);
        }
    }

    // ---- walls ----

    /// <summary>Every straight stretch of wall that lies one way from its room.</summary>
    private void Walls((int X, int Z) away)
    {
        bool alongX = away.X == 0;
        int lines = alongX ? Plan.Length : Plan[0].Length, places = alongX ? Plan[0].Length : Plan.Length;
        for (int line = 0; line < lines; line++)
        {
            int from = -1;
            for (int place = 0; place <= places; place++)
            {
                (int x, int z) = alongX ? (place, line) : (line, place);
                bool wall = place < places && Open(x, z) && !Open(x + away.X, z + away.Z);
                bool same = from >= 0 && wall && Ceil(x, z) == Ceil(alongX ? place - 1 : line, alongX ? line : place - 1);
                if (from >= 0 && !same)
                {
                    Stretch(away, line, from, place);
                    from = -1;
                }
                if (wall && from < 0) from = place;
            }
        }
    }

    private void Stretch((int X, int Z) away, int line, int from, int to)
    {
        bool alongX = away.X == 0;
        (int x0, int z0) = alongX ? (from, line) : (line, from);
        (int x1, int z1) = alongX ? (to, line + 1) : (line + 1, to);
        (int cx0, int cz0) = Cube(x0, z0);
        (int cx1, int cz1) = Cube(x1, z1);
        Side side = Side.Facing(cubes, cx0, cz0, cx1, cz1, 0, away);
        int length = (to - from) * M;
        // An end turns away where the wall stops and the room goes on beside it.
        bool Turns(int place) => alongX ? Open(place, line) && Open(place, line + away.Z) : Open(line, place) && Open(line + away.X, place);
        bool low = Turns(from - 1), high = Turns(to);
        // Along +x and +z a stretch counts up; seen from the room it may run the other way.
        bool forward = side.Right.X + side.Right.Z > 0;
        (bool, bool) turns = forward ? (low, high) : (high, low);
        uint seed = (uint)(line * 131 + from * 17 + away.X * 7 + away.Z * 3 + 64);
        char beyond = At(x0 + away.X, z0 + away.Z);
        if (beyond is 'o' or 'l') PillarFace(side, length, beyond == 'l', seed);
        else if (At(x0, z0) == 'd') PassageWall(side, length, seed);
        else Bays(side, length, turns, InAtrium(x0, z0) ? Atrium : Beyond, seed);
    }

    private void Bays(Side side, int length, (bool Left, bool Right) turns, Scheme scheme, uint seed)
    {
        side.Put(0, 0, -2, length, High, 2, scheme.Main);
        if (!Light)
        {
            Painted(side, length, scheme);
            return;
        }
        // Kerb, belt and cornice hold the wall together.
        side.Band(0, KerbTop, 1, length, turns, scheme.Trim);
        side.Band(BeltFrom, BeltTop - BeltFrom, 1, length, turns, scheme.Trim);
        side.Band(BeltFrom + 1, BeltTop - BeltFrom - 2, 1, length, turns, scheme.Second);
        side.Band(CorniceFrom, 3, 1, length, turns, scheme.Trim);
        side.Band(CorniceFrom + 3, High - CorniceFrom - 3, 2, length, turns, scheme.Trim);
        if (Rich)
        {
            side.Band(0, KerbTop - 1, 2, length, turns, scheme.Trim);
            side.Band(CorniceFrom + 5, High - CorniceFrom - 5, 4, length, turns, scheme.Frame);
        }
        int bays = Math.Max(1, (int)MathF.Round(length / 36f)), rib = Rich ? RibWide : 0;
        for (int u = 6; u < length; u += 12) side[u, BeltFrom + 2, 1] = (ushort)scheme.Trim;
        for (int bay = 0; bay < bays; bay++)
        {
            int left = length * bay / bays, right = length * (bay + 1) / bays;
            int u = left + (bay > 0 ? rib / 2 : 0), wide = right - (bay < bays - 1 ? rib / 2 : 0) - u;
            uint of = seed * 31 + (uint)bay;
            if (Rich)
            {
                Lower(side.At(u, KerbTop), wide, scheme, of);
                Upper(side.At(u, BeltTop), wide, scheme, of);
                if (bay > 0) Rib(side, left, scheme);
            }
            else
            {
                Plates(side.At(u, KerbTop), wide, BeltFrom - KerbTop, scheme, of);
                Plates(side.At(u, BeltTop), wide, CorniceFrom - BeltTop, scheme, of + 7);
            }
        }
        if (!Rich) return;
        // A round post fills an inner corner, half of it from either wall.
        if (!turns.Left) side.Put(0, KerbTop, 0, 2, CorniceFrom - KerbTop + 5, 2, scheme.Frame);
        if (!turns.Right) side.Put(length - 2, KerbTop, 0, 2, CorniceFrom - KerbTop + 5, 2, scheme.Frame);
    }

    /// <summary>The same parts as flat colours.</summary>
    private static void Painted(Side side, int length, Scheme scheme)
    {
        side.Put(0, 0, -1, length, KerbTop, 1, scheme.Trim);
        side.Put(0, BeltFrom, -1, length, BeltTop - BeltFrom, 1, scheme.Trim);
        side.Put(0, BeltFrom + 1, -1, length, BeltTop - BeltFrom - 2, 1, scheme.Second);
        side.Put(0, CorniceFrom, -1, length, High - CorniceFrom, 1, scheme.Trim);
        for (int u = 0; u < length; u += 16) side.Put(u, KerbTop, -1, 1, CorniceFrom - KerbTop, 1, scheme.Trim);
    }

    /// <summary>A buttress between two bays.</summary>
    private static void Rib(Side side, int middle, Scheme scheme)
    {
        Side rib = side.At(middle - RibWide / 2, 0);
        rib.Put(0, 0, 0, RibWide, High, 3, scheme.Frame);
        rib.Put(1, 6, 3, RibWide - 2, CorniceFrom - 8, 1, scheme.Trim);
        rib.Put(-1, 0, 0, RibWide + 2, 6, 4, scheme.Trim);
        rib.Put(-1, CorniceFrom - 2, 0, RibWide + 2, 4, 4, scheme.Trim);
        for (int v = 9; v < CorniceFrom - 4; v += 9)
        {
            rib[2, v, 4] = (ushort)scheme.Frame;
            rib[RibWide - 3, v, 4] = (ushort)scheme.Frame;
        }
        rib.Put(0, 8, 0, RibWide, 5, 4, Stuff.Hazard);
        rib.Put(1, 8, 4, RibWide - 2, 5, 1, Stuff.Air);
    }

    /// <summary>Plates side by side with grooves about them and a rivet let into each corner.</summary>
    private void Plates(Side side, int wide, int high, Scheme scheme, uint seed)
    {
        int count = Math.Max(1, (int)MathF.Round(wide / 15f));
        for (int plate = 0; plate < count; plate++)
        {
            int left = wide * plate / count, right = wide * (plate + 1) / count;
            bool other = Chance.Of((int)seed, plate, high, 5) < 0.28f;
            if (other) side.Put(left, 0, -1, right - left, high, 1, scheme.Second);
            // The groove, then what shows at its bottom.
            side.Rim(left, 0, -1, right - left, high, 1, 1, Stuff.Air);
            side.Rim(left, 0, -2, right - left, high, 1, 1, scheme.Trim);
            if (right - left < 7) continue;
            foreach ((int u, int v) in ((int, int)[])[(left + 2, 2), (right - 3, 2), (left + 2, high - 3), (right - 3, high - 3)])
                side[u, v, -1] = (ushort)scheme.Trim;
            // Now and then a plate is two.
            if (high > 14 && Chance.Of((int)seed, plate, 9, 6) < 0.5f)
            {
                int across = high / 2 + Chance.Between(-3, 3, (int)seed, plate, 3, 8);
                side.Put(left + 1, across, -1, right - left - 2, 1, 1, Stuff.Air);
                side.Put(left + 1, across, -2, right - left - 2, 1, 1, scheme.Trim);
            }
        }
    }

    // ---- what a bay holds below the belt, 18 cubes high ----

    private void Lower(Side side, int wide, Scheme scheme, uint seed)
    {
        const int high = BeltFrom - KerbTop;
        switch (Chance.Mix((int)seed, 3, 1, 21) % 5)
        {
            case 0:
                Louvres(side.At(wide / 2 - 11, 2), 22, high - 4, scheme);
                break;
            case 1:
                Conduits(side, wide, high, scheme, seed);
                break;
            case 2:
                Lockers(side.At((wide - 26) / 2, 1), high - 2, scheme);
                break;
            default:
                Plates(side, wide, high, scheme, seed);
                break;
        }
    }

    /// <summary>A vent: slats set back in a frame that stands out, dark behind.</summary>
    private static void Louvres(Side side, int wide, int high, Scheme scheme)
    {
        side.Sink(0, 0, wide, high, 5, Stuff.Black);
        side.Rim(-1, -1, 0, wide + 2, high + 2, 1, 2, scheme.Frame);
        for (int v = 2; v < high - 1; v += 3)
        {
            side.Put(1, v, -2, wide - 2, 1, 2, scheme.Trim);
            side.Put(1, v + 1, -3, wide - 2, 1, 1, scheme.Trim);
        }
        side.Put(wide / 2 - 1, 0, -2, 2, high, 1, scheme.Frame);
        foreach ((int u, int v) in ((int, int)[])[(-1, -1), (wide, -1), (-1, high), (wide, high)]) side[u, v, 1] = (ushort)scheme.Trim;
    }

    /// <summary>A plate is gone, and what ran behind it shows.</summary>
    private static void Conduits(Side side, int wide, int high, Scheme scheme, uint seed)
    {
        side.Sink(2, 1, wide - 4, high - 2, 4, Stuff.Black);
        side.Pipe(2, 3, -4, wide - 4, false, 3, Stuff.Pipe);
        side.Pipe(2, 8, -4, wide - 4, false, 3, Stuff.Copper);
        Stuff[] wires = [Stuff.Red, Stuff.Yellow, Stuff.Blue, Stuff.Black];
        for (int wire = 0; wire < wires.Length; wire++)
        {
            for (int u = 2; u < wide - 2; u++)
            {
                int sag = (int)MathF.Round(1.4f * MathF.Sin(u * 0.21f + wire * 1.9f + seed));
                side[u, 14 + wire / 2 + sag, -3 + wire % 2] = (ushort)wires[wire];
            }
        }
        for (int u = 6; u < wide - 4; u += 11)
        {
            side.Put(u, 2, -2, 2, high - 4, 1, scheme.Trim);
            side.Put(u, 2, -1, 2, 2, 1, scheme.Trim);
        }
        // The torn edge of the plate that was there.
        for (int u = 2; u < wide - 2; u++)
        {
            int torn = Chance.Between(0, 2, u / 2, (int)seed, 0, 31);
            side.Put(u, high - 1 - torn, -1, 1, torn, 1, scheme.Main);
            torn = Chance.Between(0, 2, u / 2, (int)seed, 1, 31);
            side.Put(u, 1, -1, 1, torn, 1, scheme.Main);
        }
        side.Rim(0, 0, 0, wide, high, 1, 1, scheme.Trim);
    }

    /// <summary>Two narrow doors that stand out of the wall.</summary>
    private static void Lockers(Side side, int high, Scheme scheme)
    {
        for (int door = 0; door < 2; door++)
        {
            Side box = side.At(door * 13, 0);
            box.Put(0, 0, 0, 12, high, 2, scheme.Second);
            box.Rim(0, 0, 2, 12, high, 1, 1, scheme.Trim);
            box.Put(2, 2, 2, 8, high - 4, 1, scheme.Second);
            for (int slot = 0; slot < 3; slot++) box.Put(4, high - 5 - slot * 2, 2, 4, 1, 1, Stuff.Black);
            box.Put(9, high / 2 - 2, 3, 1, 4, 1, scheme.Frame);
            box[3, 4, 3] = (ushort)(door == 0 ? Stuff.GreenGlow : Stuff.RedGlow);
            box.Put(4, 3, 3, 3, 2, 1, Stuff.Hazard);
        }
    }

    // ---- what a bay holds above it, 21 cubes high ----

    private void Upper(Side side, int wide, Scheme scheme, uint seed)
    {
        const int high = CorniceFrom - BeltTop;
        switch (Chance.Mix((int)seed, 5, 2, 29) % 7)
        {
            case 0:
                Console(side.At(wide / 2 - 11, 0), scheme);
                break;
            case 1:
                Pierced(side.At(wide / 2 - 11, 1), 22, high - 2, scheme);
                break;
            case 2:
                Pipes(side.At((wide - 20) / 2, 0), high, scheme);
                break;
            case 3:
                Fan(side.At(wide / 2 - 10, 0), scheme);
                break;
            case 4:
                Plates(side.At(0, 0), wide, high, scheme, seed);
                Junction(side.At(wide / 2 - 5, 4), high, scheme);
                break;
            case 5:
                Plates(side.At(0, 0), wide, high, scheme, seed);
                Niche(side.At(wide / 2 - 7, 2), scheme);
                break;
            default:
                Plates(side, wide, high, scheme, seed);
                break;
        }
    }

    /// <summary>A terminal sunk in the wall over a sloping desk.</summary>
    private static void Console(Side side, Scheme scheme)
    {
        side.Sink(0, 2, 22, 17, 4, scheme.Trim);
        side.Rim(-1, 1, 0, 24, 19, 2, 2, scheme.Frame);
        side.Put(2, 6, -4, 13, 11, 1, Stuff.Screen);
        side.Rim(1, 5, -3, 15, 13, 1, 1, Stuff.Black);
        for (int row = 0; row < 5; row++)
        for (int column = 0; column < 2; column++)
        {
            Stuff lamp = (Chance.Mix(row, column, side.Origin.X + side.Origin.Z, 3) % 5) switch { 0 => Stuff.RedGlow, 1 => Stuff.AmberGlow, 2 => Stuff.GreenGlow, _ => Stuff.Steel };
            side[18 + column * 2, 6 + row * 2, -4] = (ushort)lamp;
        }
        for (int step = 0; step < 4; step++) side.Put(0, 1 - step, 0, 22, 1, 6 - step, scheme.Frame);
        for (int key = 0; key < 9; key++)
        {
            Stuff cap = (Chance.Mix(key, side.Origin.X, side.Origin.Z, 9) % 6) switch { 0 => Stuff.Red, 1 => Stuff.Yellow, 2 => Stuff.White, _ => Stuff.Black };
            side.Put(2 + key * 2, 2, 2, 1, 1, 1, cap);
            side.Put(2 + key * 2, 2, 4, 1, 1, 1, key % 3 == 0 ? Stuff.White : Stuff.Black);
        }
    }

    /// <summary>A screen of crosses cut through a plate, with the dark behind it.</summary>
    private static void Pierced(Side side, int wide, int high, Scheme scheme)
    {
        side.Sink(0, 0, wide, high, 5, Stuff.Black);
        for (int v = 0; v < high; v++)
        for (int u = 0; u < wide; u++)
        {
            // A cross in every five by five, each second column half a step lower.
            int column = u / 5, a = u % 5, b = (v + column % 2 * 2) % 5;
            bool cut = a is >= 1 and <= 3 && b == 2 || a == 2 && b is >= 1 and <= 3;
            if (!cut) side[u, v, -1] = (ushort)scheme.Frame;
        }
        side.Rim(-1, -1, 0, wide + 2, high + 2, 1, 2, scheme.Trim);
        foreach ((int u, int v) in ((int, int)[])[(0, 0), (wide - 1, 0), (0, high - 1), (wide - 1, high - 1)]) side[u, v, 1] = (ushort)scheme.Frame;
    }

    /// <summary>Three pipes that stand off the wall, clamped to it, with a valve on one.</summary>
    private static void Pipes(Side side, int high, Scheme scheme)
    {
        side.Sink(-1, 0, 22, high, 2, scheme.Trim);
        (int U, int Thick, Stuff Stuff)[] runs = [(0, 5, Stuff.Pipe), (7, 4, Stuff.Copper), (13, 5, Stuff.Pipe)];
        foreach ((int u, int thick, Stuff stuff) in runs)
        {
            side.Pipe(u, -1, -1, high + 2, true, thick, stuff);
            foreach (int v in (int[])[4, 14]) side.Put(u - 1, v, -1, thick + 2, 2, thick + 1, stuff == Stuff.Copper ? Stuff.Copper : scheme.Frame);
        }
        side.Put(-1, 9, -2, 21, 2, 2, scheme.Trim);
        // The valve's wheel.
        for (int v = -3; v <= 3; v++)
        for (int u = -3; u <= 3; u++)
        {
            float off = MathF.Sqrt(u * u + v * v);
            if (off is > 2.3f and < 3.6f || off < 3 && (u == 0 || v == 0)) side[8 + u, 10 + v, 5] = (ushort)Stuff.Red;
        }
        side.Put(8, 10, 3, 1, 1, 3, scheme.Frame);
    }

    /// <summary>A fan behind bars in a round housing.</summary>
    private static void Fan(Side side, Scheme scheme)
    {
        const float middle = 9.5f;
        for (int v = 0; v < 20; v++)
        for (int u = 0; u < 20; u++)
        {
            float x = u - middle, y = v - middle, off = MathF.Sqrt(x * x + y * y);
            if (off < 8.3f)
            {
                for (int n = -7; n < 0; n++) side[u, v, n] = 0;
                side[u, v, -7] = (ushort)Stuff.Black;
                // Four blades, each turned a little against the last.
                float turn = MathF.Atan2(y, x) + off * 0.10f;
                float share = turn / (MathF.PI / 2) - MathF.Floor(turn / (MathF.PI / 2));
                if (off < 2.2f) side.Put(u, v, -6, 1, 1, 3, scheme.Frame);
                else if (share < 0.5f && off < 7.4f) side[u, v, share < 0.25f ? -5 : -6] = (ushort)scheme.Trim;
            }
            else if (off < 10.3f) side.Put(u, v, 0, 1, 1, 2, scheme.Frame);
            if (off < 8.3f && (u is 4 or 10 or 15 || v is 9)) side[u, v, -1] = (ushort)scheme.Frame;
        }
    }

    /// <summary>A lamp set back in the wall behind bars.</summary>
    private static void Niche(Side side, Scheme scheme)
    {
        side.Sink(0, 0, 14, 17, 4, Stuff.White);
        side.Rim(-1, -1, 0, 16, 19, 1, 2, scheme.Frame);
        foreach (int u in (int[])[3, 8]) side.Put(u, 2, -4, 3, 13, 2, Stuff.Lamp);
        for (int v = 4; v < 16; v += 4) side.Put(0, v, -1, 14, 1, 1, scheme.Trim);
    }

    /// <summary>A box the wires go into, and the tray they come along.</summary>
    private static void Junction(Side side, int high, Scheme scheme)
    {
        side.Put(0, 0, 0, 10, 10, 3, scheme.Frame);
        side.Rim(0, 0, 3, 10, 10, 1, 1, scheme.Trim);
        side.Put(3, 3, 3, 4, 4, 1, Stuff.Hazard);
        side[8, 8, 3] = (ushort)Stuff.AmberGlow;
        Stuff[] wires = [Stuff.Black, Stuff.Red, Stuff.Black, Stuff.Yellow];
        for (int wire = 0; wire < wires.Length; wire++) side.Put(1 + wire * 2, 10, 1, 1, high - 12, 1, wires[wire]);
        side.Put(0, 13, 0, 9, 1, 3, scheme.Trim);
    }

    // ---- pillars ----

    private void PillarFace(Side side, int length, bool lamps, uint seed)
    {
        (bool, bool) round = (true, true);
        Scheme scheme = Pillar;
        side.Put(0, 0, -2, length, High, 2, scheme.Main);
        if (!Light)
        {
            Painted(side, length, scheme);
            side.Put(length - 1, KerbTop, -1, 1, CorniceFrom - KerbTop, 1, scheme.Trim);
            if (lamps) side.Put(5, BeltTop + 2, -1, 6, 17, 1, Stuff.Lamp);
            return;
        }
        side.Band(0, KerbTop + 2, 1, length, round, scheme.Trim);
        side.Band(BeltFrom, 5, 1, length, round, scheme.Trim);
        side.Band(BeltFrom + 1, 3, 1, length, round, scheme.Second);
        side.Band(CorniceFrom, High - CorniceFrom, 1, length, round, scheme.Trim);
        foreach (int u in (int[])[4, length - 5]) side[u, BeltFrom + 2, 1] = (ushort)scheme.Trim;
        if (Rich)
        {
            // It flares at the foot and under the ceiling, and its corners are shod.
            side.Band(0, 3, 2, length, round, scheme.Frame);
            for (int step = 0; step < 4; step++) side.Band(High - 1 - step * 2, step == 0 ? 1 : 2, 4 - step, length, round, step % 2 == 0 ? scheme.Frame : scheme.Trim);
            foreach (int u in (int[])[-1, length - 2]) side.Put(u, KerbTop + 2, 0, 3, CorniceFrom - KerbTop - 2, 1, scheme.Frame);
            foreach (int u in (int[])[0, length - 1]) foreach (int v in (int[])[9, 18, 31, 44]) side[u, v, 1] = (ushort)scheme.Frame;
        }
        Side low = side.At(2, KerbTop + 2), high = side.At(2, BeltTop);
        int inner = length - 4;
        if (lamps)
        {
            if (Rich)
            {
                high.Sink(2, 2, inner - 4, 17, 3, Stuff.White);
                high.Put(3, 3, -3, inner - 6, 15, 1, Stuff.Lamp);
                high.Rim(1, 1, 0, inner - 2, 19, 1, 1, scheme.Trim);
                for (int v = 5; v < 18; v += 5) high.Put(2, v, -1, inner - 4, 1, 1, scheme.Trim);
            }
            else
            {
                high.Sink(2, 2, inner - 4, 17, 1, Stuff.Lamp);
                high.Rim(1, 1, 0, inner - 2, 19, 1, 1, scheme.Trim);
            }
            if (Rich) Louvres(low.At(1, 1), inner - 2, BeltFrom - KerbTop - 4, scheme);
            else Plates(low, inner, BeltFrom - KerbTop - 2, scheme, seed);
            return;
        }
        Plates(low, inner, BeltFrom - KerbTop - 2, scheme, seed);
        Plates(high, inner, CorniceFrom - BeltTop, scheme, seed + 3);
        if (!Rich) return;
        // One face carries a pipe up; the others a sign or nothing.
        switch (seed % 4)
        {
            case 0:
                side.Pipe(4, 0, 1, High, true, 4, Stuff.Pipe);
                side.Pipe(9, 0, 1, High, true, 3, Stuff.Copper);
                foreach (int v in (int[])[8, 18, 34, 44]) side.Put(3, v, 0, 10, 2, 6, scheme.Frame);
                break;
            case 1:
                high.Put(1, 6, 0, inner - 2, 9, 1, Stuff.Hazard);
                high.Rim(1, 6, 0, inner - 2, 9, 2, 1, scheme.Trim);
                break;
        }
    }

    // ---- ways through ----

    private void PassageWall(Side side, int length, uint seed)
    {
        side.Put(0, 0, -2, length, DoorHigh, 2, Passage.Main);
        if (!Light) return;
        side.Put(0, 0, 0, length, 3, 1, Passage.Trim);
        if (!Rich)
        {
            Plates(side.At(0, 3), length, DoorHigh - 5, Passage, seed);
            return;
        }
        // The slot a blast door would run in, and ribs like a throat's.
        for (int u = 3; u < length; u += 7)
        {
            side.Put(u, 0, 0, 3, DoorHigh, 2, u is > 11 and < 18 ? Stuff.Hazard : Passage.Frame);
            side.Put(u + 3, 6, -1, 4, DoorHigh - 12, 1, Stuff.Air);
        }
        side.Pipe(0, DoorHigh - 7, 1, length, false, 3, Stuff.Copper);
        side.Pipe(0, DoorHigh - 11, 1, length, false, 3, Stuff.Pipe);
    }

    private void Doorways()
    {
        for (int z = 0; z < Plan.Length; z++)
        for (int x = 0; x < Plan[0].Length; x++)
        {
            if (At(x, z) != 'd') continue;
            foreach ((int X, int Z) back in ((int, int)[])[(0, -1), (0, 1), (-1, 0), (1, 0)])
            {
                // Seen from the room: the way goes on in the direction away from it.
                (int rx, int rz) = (x - back.X, z - back.Z);
                if (At(rx, rz) != '.') continue;
                (int sx, int sz) = back.X == 0 ? (1, 0) : (0, 1);
                if (At(x - sx, z - sz) == 'd') continue;
                (int cx0, int cz0) = Cube(rx, rz);
                (int cx1, int cz1) = Cube(rx + (sx == 1 ? 3 : 1), rz + (sz == 1 ? 3 : 1));
                Doorway(Side.Facing(cubes, cx0, cz0, cx1, cz1, 0, back), 3 * M, InAtrium(rx, rz));
            }
        }
    }

    /// <summary>The frame about a way out, seen from the room.</summary>
    private void Doorway(Side side, int wide, bool main)
    {
        const int over = High - DoorHigh;
        side.Put(0, DoorHigh, -2, wide, over, 2, main ? Stuff.Olive : Stuff.Steel);
        if (!Light)
        {
            side.Put(0, DoorHigh, -1, wide, 3, 1, Stuff.Hazard);
            return;
        }
        side.Put(-4, DoorHigh, 0, wide + 8, 5, 2, Stuff.Steel);
        side.Put(-4, 0, 0, 4, DoorHigh, 2, Stuff.Steel);
        side.Put(wide, 0, 0, 4, DoorHigh, 2, Stuff.Steel);
        side.Put(0, High - 5, 0, wide, 5, 2, Stuff.Dark);
        side.Put(-3, 6, 2, 2, 14, 1, Stuff.Hazard);
        side.Put(wide + 1, 6, 2, 2, 14, 1, Stuff.Hazard);
        for (int u = 2; u < wide; u += 6) side[u, DoorHigh + 2, 2] = (ushort)Stuff.Dark;
        if (!Rich) return;
        // The corners of the way are cut, the frame has a second step, and it carries a lamp and a sign.
        for (int step = 0; step < 5; step++)
        {
            side.Put(0, DoorHigh - 5 + step, -4, step + 1, 1, 6, Stuff.Steel);
            side.Put(wide - step - 1, DoorHigh - 5 + step, -4, step + 1, 1, 6, Stuff.Steel);
        }
        side.Put(-5, 0, 0, 1, DoorHigh + 6, 4, Stuff.Dark);
        side.Put(wide + 4, 0, 0, 1, DoorHigh + 6, 4, Stuff.Dark);
        side.Put(-5, DoorHigh + 5, 0, wide + 10, 1, 4, Stuff.Dark);
        side.Put(-5, 0, 0, 6, 5, 4, Stuff.Dark);
        side.Put(wide - 1, 0, 0, 6, 5, 4, Stuff.Dark);
        side.Put(4, DoorHigh, 2, wide - 8, 4, 1, Stuff.Hazard);
        side.Put(wide / 2 - 3, DoorHigh + 6, 0, 6, 4, 3, Stuff.Dark);
        side.Put(wide / 2 - 2, DoorHigh + 7, 3, 4, 2, 1, main ? Stuff.AmberGlow : Stuff.RedGlow);
        side.Pipe(-12, High - 9, 1, wide / 2 + 9, false, 3, Stuff.Pipe);
        side.Pipe(wide / 2 + 3, High - 9, 1, wide / 2 + 9, false, 3, Stuff.Pipe);
        // A threshold of chequer plate in the floor.
        side.Put(0, -1, -2 * M, wide, 1, 2 * M + 3, Stuff.Tread);
        side.Put(0, -1, 3, wide, 1, 2, Stuff.Hazard);
    }

    // ---- floor and ceiling ----

    private void Floor()
    {
        for (int z = 0; z < Plan.Length; z++)
        for (int x = 0; x < Plan[0].Length; x++)
        {
            if (!Open(x, z)) continue;
            (int cx, int cz) = Cube(x, z);
            bool tread = Chance.Of(x, z, 0, 71) < 0.3f, dark = Chance.Of(x / 2, z / 2, 0, 73) < 0.25f;
            cubes.Box(cx, -2, cz, cx + M, 0, cz + M, (ushort)(tread ? Stuff.Tread : dark ? Stuff.Rust : Stuff.Floor));
            if (!Light) continue;
            // Joints a cube wide; the finer the relief, the more of them.
            bool rowOdd = z % 2 == 1;
            if (Rich || (x + (rowOdd ? 1 : 0)) % 2 == 0) Joint(cx, cz, cx + 1, cz + M);
            if (Rich || z % 2 == 0) Joint(cx, cz, cx + M, cz + 1);
            if (!Rich) continue;
            foreach ((int dx, int dz) in ((int, int)[])[(3, 3), (13, 3), (3, 13), (13, 13)]) cubes[cx + dx, -1, cz + dz] = (ushort)Stuff.Dark;
        }
        Drain();
    }

    private void Joint(int x0, int z0, int x1, int z1)
    {
        cubes.Box(x0, -1, z0, x1, 0, z1, 0);
        cubes.Box(x0, -2, z0, x1, -1, z1, (ushort)Stuff.Dark);
    }

    /// <summary>
    /// A round pit in the middle of the floor, barred over, with what the foundry leaves glowing in it; a
    /// cube deep when the relief is light, and only painted when it is plain.
    /// </summary>
    private void Drain()
    {
        const int reach = 25, inner = 19;
        int depth = relief switch { Relief.Plain => 0, Relief.Light => 1, _ => 9 };
        (int mx, int mz) = ((int)(Middle.X * M), (int)(Middle.Z * M));
        for (int dz = -reach; dz < reach; dz++)
        for (int dx = -reach; dx < reach; dx++)
        {
            float off = MathF.Sqrt((dx + 0.5f) * (dx + 0.5f) + (dz + 0.5f) * (dz + 0.5f));
            (int x, int z) = (mx + dx, mz + dz);
            if (off > reach) continue;
            if (off > inner + 4) cubes.Box(x, -1, z, x + 1, 0, z + 1, (ushort)Stuff.Dark);
            else if (off > inner + 1) cubes.Box(x, -2, z, x + 1, 0, z + 1, (ushort)Stuff.Hazard);
            else if (off > inner) cubes.Box(x, -depth - 1, z, x + 1, 0, z + 1, (ushort)Stuff.Steel);
            else
            {
                bool bar = (dx + 40) % 5 == 0 || (dz + 40) % 13 < 2;
                int surface = depth > 3 && Chance.Noise(x * 0.16f, z * 0.16f, 0, 5) > 0.62f ? 3 - depth + 1 : Math.Min(0, 3 - depth);
                if (depth == 1) surface = -1;
                cubes.Column(x, z, surface, 0, Stuff.Air);
                cubes.Column(x, z, -depth - 2, surface, Stuff.Slime);
                if (bar) cubes.Column(x, z, depth > 1 ? -2 : -1, 0, Stuff.Dark);
            }
        }
    }

    private void Ceiling()
    {
        for (int z = 0; z < Plan.Length; z++)
        for (int x = 0; x < Plan[0].Length; x++)
        {
            if (!Open(x, z)) continue;
            (int cx, int cz) = Cube(x, z);
            int y = Ceil(x, z);
            bool passage = At(x, z) == 'd';
            cubes.Box(cx, y, cz, cx + M, y + 2, cz + M, (ushort)Stuff.Dark);
            if (passage)
            {
                if (Light) cubes.Box(cx + 3, y - 1, cz + 3, cx + M - 3, y, cz + M - 3, (ushort)Stuff.Steel);
                continue;
            }
            // Lamps fill the bays between the beams: a tube either side of a rib, behind bars.
            bool lit = InAtrium(x, z) ? z % 3 != 0 : (x + z) % 2 == 0;
            if (!lit) continue;
            if (!Rich)
            {
                cubes.Box(cx + 2, y, cz + 2, cx + M - 2, y + 1, cz + M - 2, (ushort)Stuff.Lamp);
                if (Light) Tray(cx + 1, y - 1, cz + 1, M - 2);
                continue;
            }
            cubes.Box(cx + 1, y, cz + 1, cx + M - 1, y + 4, cz + M - 1, 0);
            cubes.Box(cx + 1, y + 4, cz + 1, cx + M - 1, y + 5, cz + M - 1, (ushort)Stuff.White);
            foreach (int dz in (int[])[3, 10]) cubes.Box(cx + 1, y + 2, cz + dz, cx + M - 1, y + 4, cz + dz + 3, (ushort)Stuff.Lamp);
            for (int dx = 4; dx < M; dx += 4) cubes.Box(cx + dx, y, cz + 1, cx + dx + 1, y + 1, cz + M - 1, (ushort)Stuff.Dark);
            Tray(cx, y - 1, cz, M);
        }
        if (Rich) Overhead();
    }

    /// <summary>The rim of a lamp, a cube below the ceiling.</summary>
    private void Tray(int x, int y, int z, int wide)
    {
        for (int step = 0; step < wide; step++)
        foreach ((int px, int pz) in ((int, int)[])[(x + step, z), (x + step, z + wide - 1), (x, z + step), (x + wide - 1, z + step)])
            cubes[px, y, pz] = (ushort)Stuff.Steel;
    }

    /// <summary>Beams across the hall, a duct along it, and cables that hang from one to the next.</summary>
    private void Overhead()
    {
        (int x0, int z0) = Cube(6, 7);
        (int x1, int z1) = Cube(15, 16);
        foreach (int row in (int[])[9, 12])
        {
            (_, int z) = Cube(0, row);
            for (int x = x0; x < x1; x++)
            {
                if (cubes.Solid(x, High - 2, z + 8) && !InsideHall(x, z + 8)) continue;
                cubes.Box(x, High - 2, z + 3, x + 1, High, z + 13, (ushort)Stuff.Steel);
                cubes.Box(x, High - 6, z + 6, x + 1, High - 2, z + 10, (ushort)Stuff.Dark);
                cubes.Box(x, High - 8, z + 3, x + 1, High - 6, z + 13, (ushort)Stuff.Steel);
                if (x % 12 == 0) cubes.Box(x, High - 6, z + 4, x + 1, High - 2, z + 12, (ushort)Stuff.Steel);
            }
        }
        // The duct runs under the beams' tops, along the hall's west side.
        int ductX = x0 + 5;
        for (int z = z0; z < z1; z++)
        {
            if (!InsideHall(ductX + 4, z)) continue;
            bool flange = (z - z0) % 20 < 2;
            int wide = flange ? 11 : 9, low = flange ? High - 11 : High - 10;
            cubes.Box(ductX - (flange ? 1 : 0), low, z, ductX - (flange ? 1 : 0) + wide, High - 1, z + 1, (ushort)(flange ? Stuff.Dark : Stuff.Steel));
            if ((z - z0) % 20 is > 6 and < 16 && z % 2 == 0) cubes.Box(ductX + 2, low, z, ductX + 7, low + 1, z + 1, (ushort)Stuff.Black);
        }
        foreach ((int offset, int sag, Stuff stuff) in ((int, int, Stuff)[])[(70, 7, Stuff.Black), (74, 9, Stuff.Black), (77, 6, Stuff.Red)])
        {
            (_, int from) = Cube(0, 9);
            for (int step = 0; step < 48; step++)
            {
                float share = step / 48f;
                int y = High - 7 - (int)MathF.Round(4 * sag * share * (1 - share));
                int before = High - 7 - (int)MathF.Round(4 * sag * (step + 1) / 48f * (1 - (step + 1) / 48f));
                for (int at = Math.Min(y, before); at <= Math.Max(y, before); at++) cubes[x0 + offset, at, from + 8 + step] = (ushort)stuff;
            }
        }
    }

    private static bool InsideHall(int x, int z) => Open((int)MathF.Floor(x / (float)M) - FromX, (int)MathF.Floor(z / (float)M) - FromZ);

    // ---- what stands about ----

    private void Props()
    {
        Barrel(cubes, (int)(20.9f * M), 0, (int)(18.7f * M), true);
        Barrel(cubes, (int)(21.4f * M), 0, (int)(19.5f * M), false);
        Barrel(cubes, (int)(14.1f * M), 0, (int)(24.7f * M), true);
        Crate(cubes, (int)(13.3f * M), 0, (int)(18.2f * M), 14);
        Crate(cubes, (int)(14.3f * M), 0, (int)(18.1f * M), 11);
        Crate(cubes, (int)(13.4f * M), 14, (int)(18.3f * M), 10);
    }

    /// <summary>A drum with two hoops, its lid sunk or gone.</summary>
    public static void Barrel(Cubes cubes, int x, int y, int z, bool open)
    {
        const int high = 15;
        for (int dz = -5; dz <= 5; dz++)
        for (int dx = -5; dx <= 5; dx++)
        {
            float off = MathF.Sqrt(dx * dx + dz * dz);
            for (int v = 0; v < high; v++)
            {
                bool hoop = v is 0 or 5 or 9 or high - 1;
                if (off > (hoop ? 5.2f : 4.6f)) continue;
                bool hollow = v > high - 3 && off < 3.8f;
                if (!hollow) cubes[x + dx, y + v, z + dz] = (ushort)(hoop ? Stuff.Dark : v is 6 or 7 or 8 && open ? Stuff.Hazard : Stuff.Ochre);
                else if (v == high - 2 && open) cubes[x + dx, y + v, z + dz] = (ushort)Stuff.Slime;
            }
        }
    }

    /// <summary>A case with a frame about every side.</summary>
    public static void Crate(Cubes cubes, int x, int y, int z, int edge)
    {
        for (int c = 0; c < edge; c++)
        for (int b = 0; b < edge; b++)
        for (int a = 0; a < edge; a++)
        {
            bool Rim(int at) => at < 2 || at >= edge - 2;
            bool Face(int at) => at == 0 || at == edge - 1;
            int rims = (Rim(a) ? 1 : 0) + (Rim(b) ? 1 : 0) + (Rim(c) ? 1 : 0);
            // The sides lie a cube deep in the frame, with a brace across.
            if (rims < 2 && (Face(a) || Face(b) || Face(c)))
            {
                bool brace = Math.Abs((Face(a) ? c : a) - b) < 2;
                cubes[x + a, y + b, z + c] = (ushort)(brace && !Face(b) ? Stuff.Olive : Stuff.Air);
            }
            else cubes[x + a, y + b, z + c] = (ushort)(rims >= 2 ? Stuff.Dark : Stuff.Olive);
        }
    }
}
