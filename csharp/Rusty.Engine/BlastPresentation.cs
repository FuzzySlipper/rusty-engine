using System;
using System.Collections.Generic;
using System.Numerics;
using System.Runtime.InteropServices;

namespace Rusty.Engine;

/// <summary>What <see cref="BlastPresentation"/> draws a blast with.</summary>
public enum BlastPart
{
    Fireball,
    Sparks,
    /// <summary>The dust the charge itself throws up.</summary>
    Cloud,
    /// <summary>The bits of what broke.</summary>
    Splinters,
    /// <summary>The dust of what broke.</summary>
    Dust,
}

/// <summary>What a matter breaks into. Change the ones there are with <c>with</c>.</summary>
public sealed record BlastSplinters
{
    /// <summary>Linear, as what the bits reflect.</summary>
    public Color Colour { get; init; } = new(0.5f, 0.38f, 0.28f, 1);
    /// <summary>How large the bits are, in metres.</summary>
    public float Size { get; init; } = 0.04f;
    /// <summary>How many a voxel breaks into.</summary>
    public float Each { get; init; } = 3;
    /// <summary>How far to the side of the way it is blown they fly.</summary>
    public float Degrees { get; init; } = 42;
    /// <summary>The dust that hangs where it broke, or none.</summary>
    public Color? Dust { get; init; } = new Color(0.42f, 0.37f, 0.31f, 0.5f);

    /// <summary>Stone, brick and plaster.</summary>
    public static BlastSplinters Masonry { get; } = new();
    public static BlastSplinters Timber { get; } = new() { Colour = new(0.3f, 0.17f, 0.08f, 1) };
    public static BlastSplinters Glass { get; } = new() { Colour = new(0.6f, 0.75f, 0.78f, 1), Size = 0.03f, Each = 9, Degrees = 28, Dust = null };
}

/// <summary>How blasts are to look: change what the game wants otherwise with <c>with</c>.</summary>
public sealed record BlastLook
{
    /// <summary>The light of a kilogram as it goes off, how far that reaches, and how long it is there.</summary>
    public Vector3 FlashColour { get; init; } = new(1, 0.66f, 0.34f);
    public float FlashIntensity { get; init; } = 170;
    public float FlashReach { get; init; } = 16;
    public float FlashSeconds { get; init; } = 0.35f;

    /// <summary>How large the ball of fire is, and how many sparks fly, against a charge of powder's.</summary>
    public float Fireball { get; init; } = 1;
    public float SparkAmount { get; init; } = 1;
    /// <summary>The dust the charge throws up.</summary>
    public Color Dust { get; init; } = new(0.42f, 0.37f, 0.31f, 0.5f);

    /// <summary>What a material slot breaks into.</summary>
    public Func<uint, BlastSplinters> Splinters { get; init; } = _ => BlastSplinters.Masonry;

    /// <summary>
    /// At most so many bits fly from what broke at once, and from so many lumps of it. The more breaks, the larger the lumps are.
    /// </summary>
    public int MostSplinters { get; init; } = 4_000;
    public int MostLumps { get; init; } = 60;

    /// <summary>Has the last word on all that flies: a sprite of the game's own, another size, a signal.</summary>
    public Func<BlastPart, PresentationParticleDescriptor, PresentationParticleDescriptor>? Vary { get; init; }

    /// <summary>
    /// Its lights take ids from here up, which the game's own are to stay below, and its
    /// <see href="https://github.com/FuzzySlipper/rusty-engine/blob/main/docs/weather.md">stirrers</see> from
    /// <see cref="FirstStirrer"/>.
    /// </summary>
    public ulong FirstId { get; init; } = 2UL << 40;
    public uint FirstStirrer { get; init; } = 1u << 20;
}

/// <summary>
/// Draws what is seen of blasts: the flash and its light, the ball of fire, sparks and dust, what they push aside of mist and
/// smoke, and the bits and dust of all that breaks. Tell it of each charge (<see cref="GoesOff"/>) and of what
/// <c>engine.Blast.ReadBreaks</c> gives (<see cref="Break(ReadOnlySpan{BlastBreak})"/>), and call <see cref="Update"/> once
/// an update.
/// </summary>
public sealed class BlastPresentation : IDisposable
{
    /// <summary>So many flashes shine at once. One more takes the place of the faintest.</summary>
    private const int Flashes = 3;
    private const float StirSeconds = 0.1f, MostGrown = 2.5f, SmallestLump = 0.5f, LargestLump = 8, Drops = 0.8f;
    private const uint FireballBursts = 18, FewestSplinters = 6;
    private const float SparksAKilogram = 280;

    private readonly IEngineContext engine;
    private readonly Flash[] flashes = new Flash[Flashes];
    private readonly Dictionary<(uint, int, int, int), Lump> lumps = [];
    private readonly List<(uint Slot, Lump Lump)> kept = [];
    private readonly List<BlastBreak> cracks = [];
    private readonly ulong firstId;
    private readonly uint firstStirrer;
    private ulong seed;

    /// <summary>The same <paramref name="seed"/> and the same blasts look the same.</summary>
    public BlastPresentation(IEngineContext engine, BlastLook? look = null, int seed = 1)
    {
        this.engine = engine;
        Look = look ?? new();
        this.seed = (ulong)seed << 32;
        (firstId, firstStirrer) = (Look.FirstId, Look.FirstStirrer);
        // They are there from the start: a light that casts shadows takes a while to make.
        for (int at = 0; at < Flashes; at++)
        {
            flashes[at].Since = float.PositiveInfinity;
            flashes[at].Light = engine.Graphics.CreateLight(Shining(at));
        }
    }

    /// <summary>Changed at any time, it holds for what comes after.</summary>
    public BlastLook Look { get; set; }

    /// <summary>A charge goes off. Several that go off at once in one place are one, with all their kilograms.</summary>
    public void GoesOff(Vector3 at, float kilograms)
    {
        if (kilograms <= 0) return;
        float size = MathF.Cbrt(kilograms), wide = size * Look.Fireball;
        int faintest = 0;
        for (int flash = 1; flash < Flashes; flash++)
            if (Left(flash) < Left(faintest)) faintest = flash;
        flashes[faintest] = flashes[faintest] with { At = at, Since = 0, Size = MathF.Min(size, MostGrown) };
        engine.Graphics.UpdateLight(new(flashes[faintest].Light!, Shining(faintest)));
        if (wide > 0)
        {
            PresentationParticleDescriptor ball = ParticleEffects.MuzzleFlash(at, Vector3.UnitY, seed++, 1.6f * wide);
            Emit(BlastPart.Fireball, ball with
            {
                SignalId = "engine.blast.fireball",
                BurstCount = FireballBursts,
                MaxParticles = FireballBursts,
                LifetimeMinSeconds = 0.06f,
                LifetimeMaxSeconds = 0.22f,
                Motion = ball.Motion with { ConeDegrees = 180, ConeSpeedMin = 2 * wide, ConeSpeedMax = 22 * wide },
            });
        }
        uint count = (uint)(SparksAKilogram * Look.SparkAmount);
        if (count > 0)
        {
            PresentationParticleDescriptor sparks = ParticleEffects.Sparks(at, Vector3.UnitY, seed++, count, 25 * size);
            Emit(BlastPart.Sparks, sparks with { SignalId = "engine.blast.sparks", Motion = sparks.Motion with { ConeDegrees = 180 } });
        }
        Emit(BlastPart.Cloud, ParticleEffects.Impact(at, Vector3.UnitY, seed++, 1.4f * size, Look.Dust) with { SignalId = "engine.blast.cloud" });
        engine.CameraView.SetFogStirrer(new(firstStirrer + (uint)faintest, at, Vector3.Zero, 1.5f * size, 0, 0, 14 * size));
    }

    /// <summary>What a blast broke of the voxels flies off, in a burst for each lump of it. What broke of solids is the game's to throw.</summary>
    public void Break(ReadOnlySpan<BlastBreak> breaks)
    {
        // As many lumps as show how it broke, and no more.
        for (float wide = SmallestLump; ; wide *= 2)
        {
            Gather(breaks, wide);
            if (lumps.Count <= Look.MostLumps || wide >= LargestLump) break;
        }
        // Materials do not lump together, so there can still be too many: then the largest are shown.
        kept.Clear();
        foreach (((uint slot, _, _, _), Lump lump) in lumps) kept.Add((slot, lump));
        kept.Sort((one, other) => other.Lump.Count.CompareTo(one.Lump.Count));
        int most = Math.Clamp(Look.MostLumps, 0, kept.Count);
        kept.RemoveRange(most, kept.Count - most);
        float all = 0;
        foreach ((uint slot, Lump lump) in kept) all += lump.Count * Look.Splinters(slot).Each;
        float share = Math.Min(1, Look.MostSplinters / Math.Max(all, 1));
        uint left = (uint)Math.Max(Look.MostSplinters, 0);
        foreach ((uint slot, Lump lump) in kept)
            Scatter((lump.Low + lump.High) / 2, lump.Velocity / lump.Count, slot, lump.Count * share, (lump.High - lump.Low) / 2, ref left);
    }

    /// <summary>
    /// What a fire's heat cracked (<see cref="FireEvent.Broke"/>) drops from where it was, of voxels so many metres wide.
    /// </summary>
    public void Crack(ReadOnlySpan<FireChange> changes, float voxelSize)
    {
        cracks.Clear();
        foreach (FireChange change in changes)
            if (change.Event == FireEvent.Broke)
                cracks.Add(new(BlastBreakKind.Voxel, change.MaterialSlot, change.Address, 0, change.Position, voxelSize, new(0, -Drops, 0)));
        if (cracks.Count > 0) Break(CollectionsMarshal.AsSpan(cracks));
    }

    /// <summary>
    /// So many voxels of a material break in a box and fly with a velocity: for what something else broke, as a shot or a
    /// fall.
    /// </summary>
    public void Break(Vector3 at, Vector3 velocity, uint materialSlot, int voxels, Vector3 halfExtents)
    {
        uint left = (uint)Math.Max(Look.MostSplinters, 0);
        Scatter(at, velocity, materialSlot, voxels, halfExtents, ref left);
    }

    /// <summary>Goes on by <paramref name="seconds"/> of game time.</summary>
    public void Update(float seconds)
    {
        for (int at = 0; at < Flashes; at++)
        {
            ref Flash flash = ref flashes[at];
            if (float.IsPositiveInfinity(flash.Since)) continue;
            if (flash.Since < StirSeconds && flash.Since + seconds >= StirSeconds) engine.CameraView.RemoveFogStirrer(new(firstStirrer + (uint)at));
            flash.Since += seconds;
            engine.Graphics.UpdateLight(new(flash.Light!, Shining(at)));
            if (flash.Since > Math.Max(Look.FlashSeconds, StirSeconds)) flash.Since = float.PositiveInfinity;
        }
    }

    /// <summary>Takes its lights away.</summary>
    public void Dispose()
    {
        for (int at = 0; at < Flashes; at++)
        {
            if (flashes[at].Since < StirSeconds) engine.CameraView.RemoveFogStirrer(new(firstStirrer + (uint)at));
            flashes[at].Light?.Dispose();
        }
    }

    private void Gather(ReadOnlySpan<BlastBreak> breaks, float wide)
    {
        lumps.Clear();
        foreach (BlastBreak broken in breaks)
        {
            if (broken.Kind != BlastBreakKind.Voxel) continue;
            Vector3 cell = broken.Position / wide, half = new(broken.Size / 2);
            (uint, int, int, int) key = (broken.MaterialSlot, (int)MathF.Floor(cell.X), (int)MathF.Floor(cell.Y), (int)MathF.Floor(cell.Z));
            (Vector3 low, Vector3 high) = (broken.Position - half, broken.Position + half);
            lumps[key] = lumps.TryGetValue(key, out Lump lump)
                ? new(Vector3.Min(lump.Low, low), Vector3.Max(lump.High, high), lump.Velocity + broken.Velocity, lump.Count + 1)
                : new(low, high, broken.Velocity, 1);
        }
    }

    /// <summary>A lump flies in at least a few bits, as far as there are any <paramref name="left"/>.</summary>
    private void Scatter(Vector3 at, Vector3 velocity, uint slot, float voxels, Vector3 half, ref uint left)
    {
        BlastSplinters of = Look.Splinters(slot);
        float speed = velocity.Length();
        Vector3 way = speed > 0 ? velocity / speed : Vector3.UnitY;
        uint count = of.Each > 0 ? Math.Min(Math.Max((uint)(voxels * of.Each), FewestSplinters), left) : 0;
        if (count > 0)
        {
            left -= count;
            PresentationParticleDescriptor bits = ParticleEffects.Chips(at, way, seed++, of.Size, count, of.Colour);
            Emit(BlastPart.Splinters, bits with
            {
                SignalId = "engine.blast.splinters",
                Motion = bits.Motion with { SpawnHalfExtents = half, ConeDegrees = of.Degrees, ConeSpeedMin = speed * 0.25f, ConeSpeedMax = speed * 1.1f },
            });
        }
        if (of.Dust is not { } dust) return;
        float size = 0.8f * Math.Clamp(2 * MathF.Max(half.X, MathF.Max(half.Y, half.Z)), 0.6f, 2);
        PresentationParticleDescriptor cloud = ParticleEffects.Impact(at, way, seed++, size, dust);
        Emit(BlastPart.Dust, cloud with { SignalId = "engine.blast.dust", Motion = cloud.Motion with { SpawnBall = false, SpawnHalfExtents = half } });
    }

    private void Emit(BlastPart part, PresentationParticleDescriptor burst) => engine.Presentation.EmitParticles(Look.Vary?.Invoke(part, burst) ?? burst);

    /// <summary>How much of a flash is left, of what a kilogram's has.</summary>
    private float Left(int at)
    {
        float left = MathF.Max(1 - flashes[at].Since / Look.FlashSeconds, 0);
        return flashes[at].Size * left * left * left;
    }

    private LightRequest Shining(int at)
    {
        float left = Left(at);
        return new(firstId + (ulong)at, false, 0, new(LightKind.Point, Look.FlashColour, Look.FlashIntensity * left, left > 0, flashes[at].At + new Vector3(0, 0.3f, 0),
            -Vector3.UnitY, true, Look.FlashReach * MathF.Max(flashes[at].Size, 1), 2, 0, 0, LightShadowIntent.Requested));
    }

    private struct Flash
    {
        public Light? Light;
        public Vector3 At;
        public float Since, Size;
    }

    private readonly record struct Lump(Vector3 Low, Vector3 High, Vector3 Velocity, int Count);
}
