using System.Numerics;
using CsharpVoyage;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>
/// Six logs lashed together off the beach, on a line to a stone, with a lamp on a pole. The water holds each
/// log up by itself, so it dips under whoever climbs onto it and leans to the side they walk to.
/// </summary>
internal sealed class Raft : IDisposable
{
    private const ulong Id = 90, LineId = 91, TetherId = 1;
    private const int Logs = 6;
    private const float LogRadius = 0.13f, LogDensity = 520, HalfLength = 1.1f, HalfWidth = Logs * LogRadius, Slack = 1.35f;
    private const float BeamHeight = 0.05f, PoleHeight = 1.7f, PoleAt = HalfLength - 0.2f, Friction = 0.8f;
    /// <summary>What the water between the logs takes of its heaving and its rocking, a second.</summary>
    private const float Drag = 0.6f, SpinDrag = 3;
    private const float Hangs = 1, Steps = 0.3f, Out = 0.34f, In = 0.35f;
    private const uint Bark = 0, Iron = 1, Lamp = 2;
    internal static readonly Vector2 Lies = new(18, 98);
    private static readonly Vector3 Ring = new(0, 0, -HalfLength);

    private readonly IEngineContext engine;
    private readonly Appearance look, line;
    private readonly Vector3 stone = Land.Point(Lies - new Vector2(0, 1.5f));

    internal Raft(IEngineContext engine, DynamicsWorld world, RaftLook look)
    {
        (this.engine, this.look, line) = (engine, look.Raft, look.Line);
        BodyShape shape = new();
        for (int log = 0; log < Logs; log++) shape.Cylinder(Log(log, -1), Log(log, 1), LogRadius);
        float mass = Logs * MathF.PI * LogRadius * LogRadius * 2 * HalfLength * LogDensity;
        Pose = new(new(Lies.X, 0, Lies.Y), Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.5f), Vector3.One);
        Body = engine.Dynamics.CreateBody(world, Pose, shape, new DynamicsBodyProperties(mass, default, default, default, default, Drag, SpinDrag, 1, Friction, 0,
            uint.MaxValue, uint.MaxValue, true, false, false));
        float length = Vector3.Distance(stone, Pose.Translation + Vector3.Transform(Ring, Pose.Rotation)) * Slack;
        engine.Dynamics.SetFixedTether(new(world, Body, Ring, stone, new DynamicsTetherConfig(TetherId, length, length, 0, false)));
    }

    internal DynamicsBody Body { get; }
    internal Transform Pose { get; private set; }
    /// <summary>How far it leans, in radians.</summary>
    internal float Leans => MathF.Acos(float.Clamp(Vector3.Transform(Vector3.UnitY, Pose.Rotation).Y, -1, 1));

    /// <summary>Up over any side of it out of the water.</summary>
    internal IEnumerable<Ladder> Sides => new[] { Vector3.UnitX * HalfWidth, Vector3.UnitX * -HalfWidth, Vector3.UnitZ * -HalfLength }.Select(edge =>
    {
        Vector3 away = Vector3.Normalize(edge), over = Vector3.UnitY * (LogRadius + BeamHeight + Steps);
        return new Ladder(Body, edge + away * Out - Vector3.UnitY * Hangs, edge + away * Out + over, edge - away * In + over);
    });

    internal Vector3 At(Vector3 local) => Pose.Translation + Vector3.Transform(local, Pose.Rotation);

    internal void Follow(DynamicsReadout now) => Pose = now.Transform;

    internal IEnumerable<AppearanceFact> Facts()
    {
        yield return new(Id, false, 0, Pose, look, true, RenderLayer.Scene, ShadowCasting.Cast);
        Vector3 along = At(Ring) - stone, way = Vector3.Normalize(along);
        yield return new(LineId, false, 0, new(stone, Quaternion.Normalize(new Quaternion(Vector3.Cross(Vector3.UnitY, way), 1 + way.Y)), new(1, along.Length(), 1)),
            line, true, RenderLayer.Scene, ShadowCasting.None);
    }

    public void Dispose() => Body.Dispose();

    private static Vector3 Log(int log, int end) => new((2 * log + 1 - Logs) * LogRadius, 0, end * HalfLength);

    /// <summary>What it looks like, made once.</summary>
    internal sealed class RaftLook
    {
        internal RaftLook(IGraphicsService graphics, RenderResource wood)
        {
            Color white = new(1, 1, 1, 1);
            Material[] materials =
            [
                graphics.CreateMaterial(new(Color.FromSrgb(0.62f, 0.47f, 0.32f), wood, 0.85f, white, Vector3.Zero, 0, false)),
                graphics.CreateMaterial(new(Color.FromSrgb(0.16f, 0.15f, 0.14f), default, 0.6f, white, Vector3.Zero, 0, false)),
                graphics.CreateMaterial(new(new(0, 0, 0, 1), default, 1, white, new(9, 5, 1.8f), 1, false)),
            ];
            Shapes raft = new();
            const int sides = 12;
            for (int log = 0; log < Logs; log++)
                for (int side = 0; side < sides; side++)
                {
                    (float sin, float cos) = MathF.SinCos(MathF.Tau * side / sides);
                    (float nextSin, float nextCos) = MathF.SinCos(MathF.Tau * (side + 1) / sides);
                    // Logs were never cut to one length.
                    float aft = HalfLength + 0.09f * MathF.Sin(log * 2.4f), fore = HalfLength + 0.09f * MathF.Cos(log * 3.1f), x = Log(log, 0).X;
                    Vector3 from = new Vector3(cos, sin, 0) * LogRadius + new Vector3(x, 0, 0), to = new Vector3(nextCos, nextSin, 0) * LogRadius + new Vector3(x, 0, 0);
                    Vector3 Aft(Vector3 at) => at with { Z = -aft };
                    Vector3 Fore(Vector3 at) => at with { Z = fore };
                    raft.Face(Bark, Aft(from), Aft(to), Fore(to), Fore(from));
                    raft.Face(Bark, Fore(new(x, 0, 0)), Fore(from), Fore(to), Fore(new(x, 0, 0)));
                    raft.Face(Bark, Aft(new(x, 0, 0)), Aft(to), Aft(from), Aft(new(x, 0, 0)));
                }
            foreach (int end in (int[])[-1, 1])
            {
                raft.Box(Bark, new(0, LogRadius + BeamHeight / 2, end * (HalfLength - 0.25f)), new(HalfWidth, BeamHeight / 2, 0.07f));
                for (int log = 0; log < Logs; log++) raft.Box(Iron, new(Log(log, 0).X, LogRadius + BeamHeight, end * (HalfLength - 0.25f)), new(0.03f, 0.008f, 0.09f));
            }
            raft.Post(Bark, new(0, 0, PoleAt), PoleHeight, 0.035f, 0.025f, 8);
            raft.Box(Iron, new(0, PoleHeight, PoleAt - 0.12f), new(0.012f, 0.012f, 0.14f));
            raft.Post(Iron, new(0, PoleHeight - 0.1f, PoleAt - 0.24f), 0.07f, 0.09f, 0.02f);
            raft.Post(Lamp, new(0, PoleHeight - 0.26f, PoleAt - 0.24f), 0.16f, 0.055f, 0.055f);
            raft.Post(Iron, new(0, PoleHeight - 0.3f, PoleAt - 0.24f), 0.04f, 0.07f, 0.07f);
            Raft = graphics.CreateMeshAppearance(graphics.CreateMeshResource(raft.Mesh(materials)));
            Shapes line = new();
            line.Post(0, Vector3.Zero, 1, 0.018f, 0.018f, 6);
            Line = graphics.CreateMeshAppearance(graphics.CreateMeshResource(line.Mesh(materials[Iron])));
        }

        internal Appearance Raft { get; }
        internal Appearance Line { get; }
    }
}
