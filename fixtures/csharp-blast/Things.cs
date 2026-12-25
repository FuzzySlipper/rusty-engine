using System.Numerics;
using Rusty.Engine;

namespace CsharpBlast;

/// <summary>Someone in the house, and the worst that a blast has done to them.</summary>
internal sealed class Someone(string name, DynamicsBody body)
{
    private readonly BlastExposure exposure = new();

    public string Name { get; } = name;
    public DynamicsBody Body { get; } = body;
    public BlastHit Worst { get; private set; }

    /// <summary>What it did to them is the game's: this one goes by the pressure, which hurts ears and lungs, and by the wind, which throws.</summary>
    public string Harm => (Worst.Peak, Worst.Gust) switch
    {
        ( > 60_000, _) => "killed",
        ( > 25_000, _) or (_, > 100) => "badly hurt",
        (_, > 20) => "knocked down",
        ( > 1_000, _) => "ears ringing",
        _ => "unhurt",
    };

    public void Step(IEngineContext engine, Blast blast)
    {
        exposure.Step(engine.Blast, blast, engine.Dynamics.Read(new(Body)).Transform.Translation);
        // Kept as it grows: the wind through a doorway comes after the front.
        BlastFront here = exposure.Here.Front;
        if (exposure.Here.Fronts > 0)
            Worst = new(here.Charge, MathF.Max(Worst.Peak, here.Peak), MathF.Max(Worst.Impulse, here.Impulse), here.Peak > Worst.Peak ? here.Direction : Worst.Direction, MathF.Max(Worst.Gust, here.Gust));
    }
}

/// <summary>What the Engine throws about: loose things, whoever is there, the door, and pieces of what broke.</summary>
internal sealed class Things : IDisposable
{
    public static readonly Vector3 PersonHalf = new(0.22f, 0.87f, 0.15f);
    private const float PersonMass = 75, DoorMass = 28, GrenadeRadius = 0.05f, GrenadeMass = 0.4f, Fuse = 2.2f, ThrowSpeed = 9;
    private const int MostPieces = 420, Longest = 6;
    private const float PlankDensity = 450, BrickDensity = 1_700, SmallestSpin = 2, MostSpin = 14, DoorGap = 0.03f;

    private readonly IEngineContext engine;
    private readonly House house;
    private readonly Random chance = new(12403);
    private readonly List<(Kind Kind, Vector3 Size, DynamicsBody Body)> loose = [];
    private readonly Queue<(Stuff Stuff, Vector3 Size, DynamicsBody Body)> pieces = [];
    private readonly List<(DynamicsBody Body, float Left)> grenades = [];
    private DynamicsBody? door;

    public Things(IEngineContext engine, House house)
    {
        this.engine = engine;
        this.house = house;
        foreach ((Kind kind, Vector3 at, Vector3 half, float turn, float mass) in Plan.Loose)
            loose.Add((kind, half * 2, Box(at, Quaternion.CreateFromAxisAngle(Vector3.UnitY, turn), half, mass)));
        People = [.. Plan.People.Select(person => new Someone(person.Name,
            Box(person.Feet + new Vector3(0, PersonHalf.Y, 0), Quaternion.CreateFromAxisAngle(Vector3.UnitY, person.Turn), PersonHalf, PersonMass)))];
    }

    public Someone[] People { get; }

    public IEnumerable<(Kind Kind, Transform At)> Loose => loose.Select(thing => (thing.Kind, Where(thing.Body, thing.Size)));
    public IEnumerable<(Stuff Stuff, Transform At)> Pieces => pieces.Select(piece => (piece.Stuff, Where(piece.Body, piece.Size)));
    public IEnumerable<Transform> Grenades => grenades.Select(grenade => Where(grenade.Body, new(GrenadeRadius * 2)));

    /// <summary>The door: where it hangs, or lies.</summary>
    public Transform Door => door is { } flies ? Where(flies, Plan.Leaf.Half * 2) : new(Plan.Leaf.Middle, Quaternion.Identity, Plan.Leaf.Half * 2);

    /// <summary>Steps them, and says where grenades went off.</summary>
    public List<Vector3> Step(float seconds)
    {
        engine.Dynamics.Step(new(house.World, seconds, 1, default));
        foreach (Someone person in People) person.Step(engine, house.Blast);
        List<Vector3> due = [];
        for (int at = grenades.Count - 1; at >= 0; at--)
        {
            (DynamicsBody body, float left) = grenades[at];
            grenades[at] = (body, left - seconds);
            if (left > seconds) continue;
            due.Add(Where(body, Vector3.One).Translation);
            body.Dispose();
            grenades.RemoveAt(at);
        }
        return due;
    }

    public void ThrowGrenade(Vector3 from, Vector3 along) => grenades.Add((engine.Dynamics.CreateSphereBodyWithProperties(new(house.World,
        new DynamicsSphereBodyPropertiesConfig(new(from + along * 0.4f, Quaternion.Identity, Vector3.One), GrenadeRadius,
            Properties(GrenadeMass, along * ThrowSpeed, Vector3.Zero) with { AngularDamping = 2, Restitution = 0.35f, ContinuousCollision = true }))), Fuse));

    /// <summary>Throws the pieces of what broke: the door whole, boards in planks, bricks in lumps. Glass and straw have none.
    /// The door has room in its frame and no spin of its own, or it would jam there.</summary>
    public void Scatter(ReadOnlySpan<BlastBreak> breaks)
    {
        Dictionary<VoxelAddress, BlastBreak> left = [];
        foreach (BlastBreak broken in breaks)
            if (broken.Kind == BlastBreakKind.Solid) door = Box(broken.Position, Quaternion.Identity, Plan.Leaf.Half - new Vector3(0, DoorGap, DoorGap), DoorMass, broken.Velocity);
            else if (broken.Kind == BlastBreakKind.Voxel && (Stuff)broken.MaterialSlot is Stuff.Boards or Stuff.Roof or Stuff.Brick) left[broken.Address] = broken;
        foreach (VoxelAddress first in left.Keys.OrderBy(at => at.Y).ThenBy(at => at.Z).ThenBy(at => at.X).ToArray())
        {
            if (!left.TryGetValue(first, out BlastBreak broken)) continue;
            Stuff stuff = (Stuff)broken.MaterialSlot;
            // Planks run up a wall and along a roof.
            (int x, int y, int z) = stuff switch { Stuff.Boards => (1, Longest, 1), Stuff.Roof => (1, 1, Longest), _ => (2, 1, 2) };
            int length = 0;
            Vector3 size = Vector3.One;
            if (stuff == Stuff.Brick)
            {
                size = new(left.ContainsKey(first with { X = first.X + 1 }) ? x : 1, 1, left.ContainsKey(first with { Z = first.Z + 1 }) ? z : 1);
            }
            else
            {
                int most = chance.Next(2, Longest + 1);
                while (length < most && left.TryGetValue(first with { Y = first.Y + (y > 1 ? length : 0), Z = first.Z + (z > 1 ? length : 0) }, out BlastBreak next)
                    && next.MaterialSlot == broken.MaterialSlot) length++;
                size = y > 1 ? new(1, length, 1) : new(1, 1, length);
            }
            foreach (VoxelAddress at in new Box((int)first.X, (int)first.Y, (int)first.Z, (int)(first.X + size.X), (int)(first.Y + size.Y), (int)(first.Z + size.Z)).Voxels()) left.Remove(at);
            Vector3 half = size * Plan.Voxel / 2;
            Vector3 middle = new Vector3(first.X, first.Y, first.Z) * Plan.Voxel + half;
            // Planks are thinner than the voxels they were.
            if (stuff != Stuff.Brick) half -= new Vector3(0.02f, 0.02f, 0.03f);
            else half -= new Vector3(0.012f);
            float mass = 8 * half.X * half.Y * half.Z * (stuff == Stuff.Brick ? BrickDensity : PlankDensity);
            pieces.Enqueue((stuff, half * 2, Box(middle, Quaternion.Identity, half, mass, broken.Velocity * (0.6f + 0.6f * chance.NextSingle()), Spin())));
            if (pieces.Count > MostPieces) pieces.Dequeue().Body.Dispose();
        }
    }

    public int PieceCount => pieces.Count;

    public void Dispose()
    {
        foreach ((_, _, DynamicsBody body) in loose) body.Dispose();
        foreach ((_, _, DynamicsBody body) in pieces) body.Dispose();
        foreach ((DynamicsBody body, _) in grenades) body.Dispose();
        foreach (Someone person in People) person.Body.Dispose();
        door?.Dispose();
    }

    private Vector3 Spin()
    {
        float Any() => (chance.NextSingle() * 2 - 1) * MostSpin;
        Vector3 spin = new(Any(), Any(), Any());
        return spin.Length() < SmallestSpin ? new(SmallestSpin, 0, 0) : spin;
    }

    private Transform Where(DynamicsBody body, Vector3 size) => engine.Dynamics.Read(new(body)).Transform with { Scale = size };

    private DynamicsBody Box(Vector3 at, Quaternion turn, Vector3 half, float mass, Vector3 goes = default, Vector3 spins = default) =>
        engine.Dynamics.CreateCuboidBody(new(house.World, new DynamicsCuboidBodyConfig(new(at, turn, Vector3.One), half, Properties(mass, goes, spins))));

    private static DynamicsBodyProperties Properties(float mass, Vector3 goes, Vector3 spins) =>
        new(mass, default, goes, spins, default, 0.05f, 0.3f, 1, 0.6f, 0.15f, uint.MaxValue, uint.MaxValue, true, false, false);
}
