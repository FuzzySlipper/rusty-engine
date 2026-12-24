using System.Numerics;
using Rusty.Engine;

namespace CsharpSkirmish;

/// <summary>Two ranks of muskets, which fire by turns, each rank all but together.</summary>
internal sealed class Line
{
    /// <summary>From the butt to the muzzle, and the muzzle's height when it is aimed.</summary>
    internal const float MuzzleReach = 1.45f, MuzzleHeight = 1.42f;
    internal const float Between = 0.6f, LoadSeconds = 20, Depth = 0.95f;
    private const float AimSeconds = 2.2f, Straggle = 0.9f, FlashLength = 0.85f;
    private const int Ranks = 2, LightEvery = 6, BallsSeen = 12;

    private readonly Look look;
    private readonly Powder powder;
    private readonly Stuff coat;
    private readonly ulong firstId;
    private readonly int files;
    private readonly float x, z, facing, target;
    private readonly double[] next = [double.PositiveInfinity, double.PositiveInfinity];
    private readonly bool[] fired;
    private readonly bool[] aims = new bool[Ranks];
    private int volleys;

    /// <summary>Its middle at x, z. It fires toward −z, or toward +z when it faces the other way.</summary>
    internal Line(Look look, Powder powder, Stuff coat, ulong firstId, int files, float x, float z, bool south, float target)
    {
        (this.look, this.powder, this.coat, this.firstId, this.files, this.x, this.z, facing, this.target) = (look, powder, coat, firstId, files, x, z, south ? 1 : -1, target);
        fired = new bool[files * Ranks];
        for (int man = 0; man < files * Ranks; man++) Stand(man, Pose.Loads);
    }

    /// <summary>The first rank fires in <paramref name="seconds"/> and the ranks go on by turns, or once if not.</summary>
    internal void Begin(double now, double seconds, bool goesOn)
    {
        (next[0], next[1]) = (now + seconds, now + seconds + LoadSeconds / 2);
        keeps = goesOn;
        aims[0] = aims[1] = false;
        Array.Clear(fired);
    }

    private bool keeps;

    internal void Cease() => (next[0], next[1], keeps) = (double.PositiveInfinity, double.PositiveInfinity, false);

    internal void Step(double now)
    {
        for (int rank = 0; rank < Ranks; rank++)
        {
            if (now < next[rank] - AimSeconds) continue;
            if (!aims[rank])
            {
                aims[rank] = true;
                for (int file = 0; file < files; file++) Stand(rank * files + file, Pose.Aims);
            }
            for (int file = 0; file < files; file++)
            {
                int man = rank * files + file;
                if (fired[man] || now < next[rank] + Late(man)) continue;
                fired[man] = true;
                Fire(man);
            }
            if (now < next[rank] + Straggle + 0.6) continue;
            for (int file = 0; file < files; file++)
            {
                Stand(rank * files + file, Pose.Loads);
                fired[rank * files + file] = false;
            }
            aims[rank] = false;
            volleys++;
            next[rank] = keeps ? next[rank] + LoadSeconds : double.PositiveInfinity;
        }
    }

    /// <summary>Most fire at the word; a few hang.</summary>
    private float Late(int man) => Straggle * MathF.Pow(Land.Unit(man, volleys, 21), 4) + 0.06f * Land.Unit(man, volleys, 22);

    private void Fire(int man)
    {
        Vector3 foot = Foot(man), aim = new(0.09f * (Land.Unit(man, volleys, 23) - 0.5f), 0.03f * (Land.Unit(man, volleys, 24) - 0.4f), facing);
        aim = Vector3.Normalize(aim);
        Vector3 butt = foot + new Vector3(-0.11f * facing, MuzzleHeight, -0.12f * facing);
        powder.Fire(butt + aim * MuzzleReach, aim, Powder.MusketGrams, FlashLength, man % LightEvery == 0);
        // The pan's, by the lock: up and to the right.
        powder.Smoke(butt + aim * 0.42f, new(-0.5f * facing, 1, 0), Powder.PanGrams);
        if (Land.Unit(man, volleys, 25) * files < BallsSeen)
            powder.Strike(Land.Point(foot.X + 14 * (Land.Unit(man, volleys, 26) - 0.5f), target + 16 * (Land.Unit(man, volleys, 27) - 0.3f) * -facing), 0.3f);
    }

    private Vector3 Foot(int man)
    {
        int rank = man / files, file = man % files;
        // The second rank fires past the first one's shoulders.
        return Land.Point(x + (file - (files - 1) / 2f) * Between + rank * 0.3f, z - facing * rank * Depth + 0.06f * Land.Unit(man, 0, 20));
    }

    private void Stand(int man, Pose pose) =>
        look.Put(firstId + (ulong)man, look.Man(coat, pose), Foot(man), (facing > 0 ? MathF.PI : 0) + 0.06f * (Land.Unit(man, 1, 20) - 0.5f));
}
