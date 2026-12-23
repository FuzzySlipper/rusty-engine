using System.Numerics;
using Rusty.Engine;

namespace CsharpVoxelBodies;

/// <summary>What the walker fires, and when it may fire again. Everything lands where the eye looks.</summary>
internal sealed class Guns(SceneFile scene)
{
    public const uint RoundEvery = 6, SpreadEvery = 32, BlastEvery = 45;
    private const uint Pellets = 9;
    private const float SpreadTurn = 0.07f, RoundScatter = 0.006f;
    /// <summary>The hero sequence's rounds and pellets, in cells.</summary>
    private const float RoundRadius = 2.4f, PelletRadius = 1.6f, BlastRadius = 6.5f, BiteShare = 0.4f;
    private const float RoundPower = 2, PelletPower = 1;
    private const ulong ScatterSeed = 0x766f_7865;
    private const int ScatterSteps = 1000;
    private const float RoundPush = 25, PelletPush = 12, BlastPush = 900;

    private readonly float cell = (float)scene.CellSize;
    private uint readyAt;
    private uint drawn;

    public bool Ready(uint step) => step >= readyAt;

    /// <summary>Scatters from the start again, so the same shots after a reset land in the same places.</summary>
    public void Reset() => drawn = 0;

    public Round[] Fire(uint step, Vector3 eye, LookReceipt aim)
    {
        readyAt = step + RoundEvery;
        return [Bullet(eye, aim, Scatter(RoundScatter), RoundRadius, RoundPower, RoundPush)];
    }

    /// <summary>One pellet down the middle and a ring around it.</summary>
    public Round[] Spread(uint step, Vector3 eye, LookReceipt aim)
    {
        readyAt = step + SpreadEvery;
        Round[] pellets = new Round[Pellets];
        for (uint pellet = 0; pellet < Pellets; pellet++)
        {
            float turn = MathF.Tau * pellet / (Pellets - 1);
            Vector2 off = pellet == Pellets - 1 ? Vector2.Zero : new Vector2(MathF.Cos(turn), MathF.Sin(turn)) * SpreadTurn;
            pellets[pellet] = Bullet(eye, aim, off + Scatter(SpreadTurn / 4), PelletRadius, PelletPower, PelletPush);
        }
        return pellets;
    }

    /// <summary>Takes everything but the hull and the floor out of a ball where it lands.</summary>
    public Round[] Blast(uint step, Vector3 eye, LookReceipt aim)
    {
        readyAt = step + BlastEvery;
        return [Bullet(eye, aim, Vector2.Zero, BlastRadius, scene.BlastPower, BlastPush)];
    }

    private Round Bullet(Vector3 eye, LookReceipt aim, Vector2 off, float radius, float power, float push) =>
        new(eye, Vector3.Normalize(aim.Forward + aim.Right * off.X + aim.Up * off.Y),
            radius * cell, radius * cell * BiteShare, power, push);

    private Vector2 Scatter(float width) => new(Share() * width, Share() * width);

    /// <summary>Between -1 and 1.</summary>
    private float Share() =>
        KeyedRng.Draw(ScatterSeed, "scatter", $"{drawn++}", -ScatterSteps, ScatterSteps) / (float)ScatterSteps;
}
