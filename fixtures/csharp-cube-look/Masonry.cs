namespace CsharpCubeLook;

/// <summary>A pillar as weather and time would lay it: courses of uneven blocks, each standing out as far as it likes.</summary>
/// <param name="Radius">Of its shaft, in cubes.</param>
/// <param name="Foot">How much wider it stands on the ground, as a share.</param>
/// <param name="Head">How much wider it is under what it carries.</param>
/// <param name="WaistAt">Where it is slimmest, as a share of its height, and by how much.</param>
internal readonly record struct Masonry(float Radius, float Foot, float Head, float WaistAt, float Waist, Stuff Stone, Stuff Dark)
{
    /// <summary>Corners are cut in steps of this many cubes, as a mason would.</summary>
    private const int Corner = 3;

    public void Raise(Cubes cubes, int x, int z, int foot, int top, uint seed)
    {
        for (int y = foot, course = 0; y < top; course++)
        {
            int high = Chance.Between(4, 10, course, 0, 0, seed);
            float share = (y - foot) / (float)(top - foot), off = (share - WaistAt) / 0.13f;
            float radius = Radius * (1 + Foot * MathF.Exp(-share * 11) + Head * MathF.Exp((share - 1) * 9) - Waist * MathF.Exp(-off * off))
                + Chance.Between(-1, 2, course, 1, 0, seed);
            Course(cubes, x + Chance.Between(-1, 1, course, 2, 0, seed), z + Chance.Between(-1, 1, course, 3, 0, seed), y, high, radius, course, seed);
            y += high;
        }
    }

    private void Course(Cubes cubes, int cx, int cz, int y, int high, float radius, int course, uint seed)
    {
        int reach = (int)radius + 6, slide = 300 + Chance.Between(0, 2, course, 7, 0, seed);
        for (int dz = -reach; dz <= reach; dz++)
        for (int dx = -reach; dx <= reach; dx++)
        {
            int ax = Math.Abs((dx + slide) / Corner * Corner + 1 - slide), az = Math.Abs((dz + slide) / Corner * Corner + 1 - slide);
            float round = (ax + az) * 0.70f, off = MathF.Max(MathF.Max(Math.Abs(dx), Math.Abs(dz)), round);
            if (off > radius + 4) continue;
            bool alongX = az >= ax;
            int side = alongX ? dz > 0 ? 0 : 1 : dx > 0 ? 2 : 3;
            int wide = Chance.Between(7, 17, course, side, 4, seed), along = (alongX ? dx : dz) + 40 * wide + Chance.Between(0, 9, course, side, 5, seed);
            int block = along / wide, proud = Chance.Between(-3, 3, course, side, block, seed + 1);
            if (Chance.Of(course, side, block, seed + 2) < 0.06f) proud -= 4;
            // A block may be lower than its course, with another on it.
            int split = Chance.Of(course, side, block, seed + 4) < 0.35f && high > 5 ? Chance.Between(2, high - 3, course, side, block, seed + 5) : 0;
            Stuff stuff = Chance.Of(course, side, block, seed + 3) < 0.2f ? Dark : Stone;
            if (off <= radius + proud) cubes.Column(cx + dx, cz + dz, y + split, y + high - 1, stuff);
            if (split > 0 && off <= radius + Chance.Between(-3, 2, course, side, block, seed + 6)) cubes.Column(cx + dx, cz + dz, y, y + split, Stone);
            // The bed between two courses lies back in the shade.
            if (off <= radius + Math.Min(proud, 0) - 1) cubes.Column(cx + dx, cz + dz, y + high - 1, y + high, Dark);
        }
    }
}
