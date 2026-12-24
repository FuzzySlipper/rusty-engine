using System.Numerics;

namespace CsharpCubeLook;

/// <summary>What grows and lies about, in cubes.</summary>
internal static class Growth
{
    /// <summary>A blade of grass, one cube thick, bright at its tip.</summary>
    public static void Blade(Cubes cubes, int x, int y, int z, int high, Stuff stuff, Stuff tip)
    {
        cubes.Column(x, z, y, y + high, stuff);
        cubes.Column(x, z, y + high - (high > 4 ? 2 : 1), y + high, tip);
    }

    /// <summary>A vine that hangs from <paramref name="y"/>, wandering, with leaves to either side.</summary>
    public static void Vine(Cubes cubes, int x, int y, int z, int length, int thick, uint seed)
    {
        (int, int)[] ways = [(1, 0), (0, 1), (-1, 0), (0, -1)];
        for (int step = 0; step < length; step++)
        {
            int at = y - step;
            if (step > 4 && cubes.Solid(x, at - 2, z)) return;
            if (step % 7 == 6 && Chance.Of(x, at, z, seed) < 0.55f)
            {
                (int dx, int dz) = ways[Chance.Mix(x, at, z, seed + 1) % 4];
                (x, z) = (x + dx, z + dz);
            }
            for (int b = 0; b < thick; b++)
            for (int a = 0; a < thick; a++)
                cubes[x + a, at, z + b] = (ushort)Stuff.Vine;
            if (step % 4 != 2) continue;
            // A pair of leaves, as long as the vine is far from its end.
            (int lx, int lz) = ways[(step / 4 + seed) % 4];
            int reach = step > length * 3 / 4 ? 1 : 2;
            for (int side = -1; side <= 1; side += 2)
            for (int out_ = 1; out_ <= reach; out_++)
            {
                int px = side > 0 ? x + thick - 1 + lx * out_ : x - lx * out_, pz = side > 0 ? z + thick - 1 + lz * out_ : z - lz * out_;
                cubes[px, at, pz] = (ushort)(out_ == reach ? Stuff.VineTip : Stuff.Vine);
                if (out_ == reach) cubes[px, at - 1, pz] = (ushort)Stuff.VineTip;
            }
        }
    }

    public static void Mushroom(Cubes cubes, int x, int y, int z, int high, int reach)
    {
        int stem = Math.Max(1, reach / 2);
        for (int b = 0; b < stem; b++)
        for (int a = 0; a < stem; a++)
            cubes.Column(x + a, z + b, y, y + high, Stuff.CapStem);
        float middle = (stem - 1) / 2f;
        for (int up = 0; up <= reach / 2 + 1; up++)
        for (int dz = -reach; dz <= reach; dz++)
        for (int dx = -reach; dx <= reach; dx++)
        {
            float off = MathF.Sqrt((dx - middle) * (dx - middle) + (dz - middle) * (dz - middle));
            if (off <= reach + 0.3f - up * up * 0.45f) cubes[x + dx, y + high + up, z + dz] = (ushort)Stuff.CapRed;
        }
    }

    /// <summary>A stiff branching thing that glows at its ends.</summary>
    public static void Coral(Cubes cubes, int x, int y, int z, int high, uint seed)
    {
        for (int arm = 0; arm < 7; arm++)
        {
            Vector3 at = new(x, y, z), way = Vector3.Normalize(new(Chance.Of(arm, 0, 0, seed) - 0.5f, 0.55f + 0.5f * Chance.Of(arm, 1, 0, seed), Chance.Of(arm, 2, 0, seed) - 0.5f));
            int length = (int)(high * (0.6f + 0.5f * Chance.Of(arm, 3, 0, seed)));
            for (int step = 0; step < length; step++, at += way)
            {
                (int px, int py, int pz) = ((int)MathF.Round(at.X), (int)MathF.Round(at.Y), (int)MathF.Round(at.Z));
                Stuff stuff = step > length * 0.7f ? Stuff.CoralTip : Stuff.Coral;
                cubes[px, py, pz] = (ushort)stuff;
                if (step < length / 2) cubes[px + 1, py, pz] = (ushort)stuff;
                if (step % 4 != 3 || step < 4) continue;
                cubes[px + 1, py, pz] = cubes[px - 1, py, pz] = cubes[px, py, pz + 1] = cubes[px, py, pz - 1] = (ushort)Stuff.CoralTip;
            }
        }
    }

    /// <summary>A pine in tiers, with snow on what faces up.</summary>
    public static void Pine(Cubes cubes, int x, int y, int z, int high, Stuff leaf, Stuff bark, Stuff snow, uint seed)
    {
        int trunk = Math.Max(1, high / 22);
        for (int b = 0; b < trunk; b++)
        for (int a = 0; a < trunk; a++)
            cubes.Column(x + a, z + b, y - 2, y + high, bark);
        int from = high / 5, tier = Math.Max(4, high / 9);
        for (int up = from; up < high + 2; up++)
        {
            float share = (up - from) / (float)(high + 2 - from), within = (up - from) % tier / (float)tier;
            float reach = (1 - share) * high * 0.30f * (1.12f - 0.6f * within) + 0.6f;
            for (int dz = (int)-reach - 1; dz <= reach + 1; dz++)
            for (int dx = (int)-reach - 1; dx <= reach + 1; dx++)
            {
                float off = MathF.Sqrt(dx * dx + dz * dz);
                if (off > reach - 1.6f * Chance.Of(x + dx, up / 2, z + dz, seed)) continue;
                cubes[x + dx, y + up, z + dz] = (ushort)leaf;
            }
        }
        // Snow lies where nothing hangs over it.
        int all = (int)(high * 0.36f) + 2;
        for (int dz = -all; dz <= all; dz++)
        for (int dx = -all; dx <= all; dx++)
        for (int up = high + 2, laid = 0; up > from && laid < 2; up--)
        {
            if (cubes[x + dx, y + up, z + dz] != (ushort)leaf || cubes.Solid(x + dx, y + up + 1, z + dz)) continue;
            if (Chance.Of(x + dx, up, z + dz, seed + 5) < 0.75f) cubes[x + dx, y + up, z + dz] = (ushort)snow;
            laid++;
        }
    }

    /// <summary>What a broad tree is made of.</summary>
    public readonly record struct Wood(Stuff Bark, Stuff Leaf, Stuff Light, Stuff Dark)
    {
        public static Wood Oak { get; } = new(Stuff.Bark, Stuff.Leaf, Stuff.LeafLight, Stuff.LeafDark);
    }

    /// <summary>
    /// A broad tree: a trunk that spreads into roots, limbs that lean out of it, and a clump of leaves about
    /// the end of each.
    /// </summary>
    /// <param name="high">To its crown, in cubes; <paramref name="spread"/> is how far its limbs reach.</param>
    public static void Tree(Cubes cubes, int x, int y, int z, float high, float spread, Wood wood, uint seed)
    {
        float thick = high * 0.052f;
        Vector3 at = new(x, y - 6, z), lean = new((Chance.Of(0, 1, 0, seed) - 0.5f) * 0.3f, 1, (Chance.Of(0, 2, 0, seed) - 0.5f) * 0.3f);
        int trunk = (int)(high * 0.62f) + 6;
        for (int step = 0; step < trunk; step++, at += lean)
        {
            float share = step / (float)trunk, radius = thick * (1.02f - 0.5f * share + 1.3f * MathF.Exp(-Math.Max(0, step - 6) / (high * 0.055f)));
            // Roots: the foot is not round.
            Disc(cubes, at, radius, share < 0.16f ? 0.34f : 0.12f, wood.Bark, seed);
        }
        Clump(cubes, at + new Vector3(0, high * 0.12f, 0), spread * 0.44f, wood, seed + 50);
        int limbs = 6 + (int)(Chance.Mix(0, 3, 0, seed) % 3);
        for (int limb = 0; limb < limbs; limb++)
        {
            float turn = limb * 2.4f + Chance.Of(limb, 4, 0, seed), from = 0.34f + 0.26f * limb / limbs;
            Limb(cubes, new(x + lean.X * high * from, y + high * from, z + lean.Z * high * from), turn, spread * (0.62f + 0.42f * Chance.Of(limb, 5, 0, seed)),
                0.35f + 0.6f * Chance.Of(limb, 6, 0, seed), thick * 0.52f, spread * (0.30f + 0.12f * Chance.Of(limb, 7, 0, seed)), wood, seed + (uint)limb);
        }
    }

    /// <summary>One limb: out by <paramref name="turn"/>, bending up, thinner to its end, with leaves about it.</summary>
    public static void Limb(Cubes cubes, Vector3 at, float turn, float length, float rise, float thick, float leaves, Wood wood, uint seed)
    {
        Vector3 out_ = new(MathF.Cos(turn), 0, MathF.Sin(turn)), side = new(-out_.Z, 0, out_.X);
        int steps = Math.Max(2, (int)(length * 1.1f));
        for (int step = 0; step < steps; step++)
        {
            float share = step / (float)steps;
            at += (out_ + Vector3.UnitY * rise * (0.4f + share) + side * 0.5f * MathF.Sin(share * 5 + seed)) * (length / steps);
            Ball(cubes, at, Math.Max(0.7f, thick * (1 - 0.8f * share)), wood.Bark, seed);
        }
        Clump(cubes, at, leaves, wood, seed + 70);
        Clump(cubes, at - out_ * leaves * 0.9f + side * leaves * 0.6f + new Vector3(0, leaves * 0.42f, 0), leaves * 0.8f, wood, seed + 90);
        Clump(cubes, at + out_ * leaves * 0.6f - side * leaves * 0.7f - new Vector3(0, leaves * 0.18f, 0), leaves * 0.62f, wood, seed + 110);
    }

    /// <summary>A rounded mass of leaves: ragged, lighter on top and darker under it.</summary>
    public static void Clump(Cubes cubes, Vector3 at, float radius, Wood wood, uint seed)
    {
        const float flat = 0.74f;
        int reach = (int)(radius * 1.25f) + 1;
        (int cx, int cy, int cz) = ((int)at.X, (int)at.Y, (int)at.Z);
        for (int dz = -reach; dz <= reach; dz++)
        for (int dy = (int)(-reach * flat); dy <= reach * flat; dy++)
        for (int dx = -reach; dx <= reach; dx++)
        {
            float off = MathF.Sqrt(dx * dx + dy * dy / (flat * flat) + dz * dz) / radius;
            if (off > 1.25f) continue;
            (int x, int y, int z) = (cx + dx, cy + dy, cz + dz);
            // Only near its skin is it worth asking how ragged it is.
            if (off > 0.62f)
            {
                float swell = Chance.Noise(x / 5.2f, y / 5.2f, z / 5.2f, 511) - 0.5f;
                if (off + 0.62f * swell + 0.20f * (Chance.Of(x, y, z, seed) - 0.5f) > 0.94f) continue;
            }
            if (cubes[x, y, z] != 0) continue;
            float up = dy / (radius * flat) + 0.7f * (Chance.Of(x, y, z, seed + 1) - 0.5f);
            cubes[x, y, z] = (ushort)(up > 0.42f ? wood.Light : up < -0.34f ? wood.Dark : wood.Leaf);
        }
    }

    /// <summary>A low bush, or a cushion of leaves on the ground.</summary>
    public static void Bush(Cubes cubes, int x, int y, int z, float radius, Stuff leaf, uint seed) =>
        Clump(cubes, new(x, y + radius * 0.3f, z), radius, new(Stuff.Bark, leaf, Stuff.LeafLight, Stuff.LeafDark), seed);

    private static void Disc(Cubes cubes, Vector3 at, float radius, float knotted, Stuff stuff, uint seed)
    {
        int reach = (int)(radius * (1 + knotted)) + 1;
        (int cx, int cy, int cz) = ((int)MathF.Round(at.X), (int)MathF.Round(at.Y), (int)MathF.Round(at.Z));
        for (int dz = -reach; dz <= reach; dz++)
        for (int dx = -reach; dx <= reach; dx++)
        {
            float turn = MathF.Atan2(dz, dx), edge = radius * (1 + knotted * MathF.Sin(turn * 5 + seed) + 0.10f * (Chance.Of((int)(turn * 6), cy / 5, 0, seed) - 0.5f));
            if (MathF.Sqrt(dx * dx + dz * dz) <= edge) cubes[cx + dx, cy, cz + dz] = (ushort)stuff;
        }
    }

    private static void Ball(Cubes cubes, Vector3 at, float radius, Stuff stuff, uint seed)
    {
        int reach = (int)radius + 1;
        (int cx, int cy, int cz) = ((int)MathF.Round(at.X), (int)MathF.Round(at.Y), (int)MathF.Round(at.Z));
        for (int dz = -reach; dz <= reach; dz++)
        for (int dy = -reach; dy <= reach; dy++)
        for (int dx = -reach; dx <= reach; dx++)
            if (dx * dx + dy * dy + dz * dz <= radius * radius + 0.4f) cubes[cx + dx, cy + dy, cz + dz] = (ushort)stuff;
    }
}
