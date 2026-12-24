using System.Numerics;
using Rusty.Engine;

namespace CsharpSkirmish;

/// <summary>Six twelve-pounders and their crews, which fire one after another and run their guns up again.</summary>
internal sealed class Battery
{
    private const int Guns = 6, Crew = 5;
    internal const float Between = 11, X = 78, Z = 6;
    private const float Muzzle = 1.02f, MuzzleAhead = 1.35f, Recoil = 1.5f, RecoilSeconds = 0.5f, RunUpSeconds = 5, RunUpAfter = 6;
    private const double LoadSeconds = 24, Apart = 1.1;
    private const float FlashLength = 3.4f, BallSpeed = 330;
    private static readonly Vector3[] Places = [new(-1.5f, 0, 0.6f), new(1.5f, 0, 0.5f), new(-1.7f, 0, 2.2f), new(1.6f, 0, 2.4f), new(0.6f, 0, 4.2f)];

    private readonly Look look;
    private readonly Powder powder;
    private readonly Appearance gun;
    private readonly ulong firstId;
    private readonly float target;
    private readonly double[] next = new double[Guns], last = new double[Guns];
    private readonly List<(double At, Vector3 Where)> balls = [];
    private bool keeps;
    private int rounds;

    internal Battery(Look look, Powder powder, ulong firstId, float target)
    {
        (this.look, this.powder, this.firstId, this.target) = (look, powder, firstId, target);
        gun = look.Of(Gun());
        Array.Fill(next, double.PositiveInfinity);
        Array.Fill(last, double.NegativeInfinity);
        for (int index = 0; index < Guns; index++)
        {
            look.Put(Id(index), gun, Place(index, 0));
            for (int man = 0; man < Crew; man++)
            {
                Vector3 at = Place(index, 0) + Places[man];
                look.Put(Id(index) + 1 + (ulong)man, look.Man(Stuff.Blue, Pose.Stands), Land.Point(at.X, at.Z), man < 2 ? (man == 0 ? -1.4f : 1.4f) : 0);
            }
        }
    }

    internal static Vector3 Place(int gun, float back) => Land.Point(X + (gun - (Guns - 1) / 2f) * Between, Z + back);

    internal void Begin(double now, double seconds, bool goesOn)
    {
        for (int index = 0; index < Guns; index++) next[index] = now + seconds + index * Apart;
        keeps = goesOn;
    }

    internal void Cease()
    {
        Array.Fill(next, double.PositiveInfinity);
        keeps = false;
    }

    internal void Step(double now)
    {
        for (int index = 0; index < Guns; index++)
        {
            if (now >= next[index]) Fire(index, now);
            double since = now - last[index];
            if (since > RunUpAfter + RunUpSeconds + 1) continue;
            float back = since < RecoilSeconds ? Recoil * MathF.Sqrt((float)since / RecoilSeconds)
                : Recoil * (1 - Math.Clamp((float)(since - RunUpAfter) / RunUpSeconds, 0, 1));
            look.Put(Id(index), gun, Place(index, back));
        }
        foreach ((_, Vector3 where) in balls.Where(ball => ball.At <= now)) powder.Strike(where, 2.4f);
        balls.RemoveAll(ball => ball.At <= now);
    }

    private void Fire(int index, double now)
    {
        rounds++;
        last[index] = now;
        next[index] = keeps ? now + LoadSeconds + 6 * Land.Unit(index, rounds, 31) : double.PositiveInfinity;
        Vector3 direction = Vector3.Normalize(new(0.05f * (Land.Unit(index, rounds, 32) - 0.5f), 0.02f, -1));
        Vector3 muzzle = Place(index, 0) + new Vector3(0, Muzzle, -MuzzleAhead);
        powder.Fire(muzzle, direction, Powder.GunGrams, FlashLength, true);
        // The vent's, straight up.
        powder.Smoke(muzzle + new Vector3(0, 0.15f, 1.9f), Vector3.UnitY, 12);
        Vector3 where = Land.Point(muzzle.X * 0.75 + 30 * (Land.Unit(index, rounds, 33) - 0.5f), target + 24 * Land.Unit(index, rounds, 34));
        balls.Add((now + Vector3.Distance(muzzle, where) / BallSpeed, where));
    }

    private ulong Id(int gun) => firstId + (ulong)gun * (Crew + 1);

    /// <summary>A bronze barrel on two cheeks, a trail to the ground and two wheels, its axle at z = 0.</summary>
    private static Shapes Gun()
    {
        Vector3 At(float z, float y = Muzzle) => new(0, y, z);
        Shapes gun = new Shapes()
            .Limb(Stuff.Bronze, 16, (At(0.72f), 0.04f), (At(0.66f), 0.075f), (At(0.6f), 0.05f), (At(0.56f), 0.17f), (At(0.5f), 0.185f), (At(0), 0.165f), (At(-0.02f), 0.15f),
                (At(-1.1f), 0.115f), (At(-1.22f), 0.15f), (At(-1.32f), 0.13f))
            .Limb(Stuff.Black, 12, (At(-1.3f), 0.062f), (At(-1.324f), 0.062f))
            .Box(Stuff.Wood, new(0, 0.68f, 0), new(1.5f, 0.14f, 0.16f))
            .Limb(Stuff.Black, 6, (At(1.2f, 0.62f), 0.03f), (At(1.9f, 0.4f), 0.03f));
        foreach (float side in (float[])[-1, 1])
        {
            gun.Box(Stuff.Wood, new(0.21f * side, 0.83f, 0.12f), new(0.09f, 0.34f, 1.1f));
            gun.Box(Stuff.Wood, new(0.17f * side, 0.45f, 1.5f), new(0.09f, 0.22f, 2.1f), Quaternion.CreateFromAxisAngle(Vector3.UnitX, 0.34f));
            gun.Wheel(new(0.78f * side, 0.7f, 0), 0.66f, 12);
        }
        return gun.Box(Stuff.Wood, new(0, 0.18f, 2.42f), new(0.42f, 0.12f, 0.35f));
    }
}
