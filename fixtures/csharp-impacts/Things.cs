using System.Numerics;
using Rusty.Engine;

namespace CsharpImpacts;

/// <summary>Something to throw or knock over: a box, a ball or a cylinder of one material.</summary>
/// <param name="Half">Half its size; a ball is as large as X, a cylinder as wide as X and as high as Y.</param>
/// <param name="Weight">Kilograms for a cubic metre of its outside: a crate is mostly air.</param>
/// <param name="Bounce">How much of its speed it keeps when it strikes.</param>
/// <param name="Breaks">How fast it meets something to break, in metres a second.</param>
/// <param name="Hollow">Whether there is air in it. What it breaks into is solid.</param>
internal sealed record Thing(
    string Name, Stuff Stuff, DynamicsPartShape Shape, Vector3 Half, float Weight, float Bounce, float Breaks = float.PositiveInfinity,
    bool Hollow = false)
{
    /// <summary>What is thinner than this stays whole.</summary>
    private const float ThinnestHalf = 0.03f;

    public static readonly Thing Ram = new("ram", Stuff.Metal, DynamicsPartShape.Sphere, new(0.4f), 3000, 0);
    public static readonly Thing WallBrick = new("wall brick", Stuff.Brick, DynamicsPartShape.Box, new(0.15f, 0.1f, 0.1f), 1900, 0.05f);
    /// <summary>What can be thrown, in the order of their keys.</summary>
    public static readonly Thing[] All =
    [
        new("crate", Stuff.Wood, DynamicsPartShape.Box, new(0.3f), 180, 0.1f, 8, true),
        new("barrel", Stuff.Wood, DynamicsPartShape.Cylinder, new(0.3f, 0.45f, 0.3f), 200, 0.1f, 8, true),
        new("pebble", Stuff.Stone, DynamicsPartShape.Sphere, new(0.02f), 2600, 0.3f),
        new("boulder", Stuff.Stone, DynamicsPartShape.Sphere, new(0.35f), 2600, 0.05f, 9),
        new("brick", Stuff.Brick, DynamicsPartShape.Box, new(0.11f, 0.033f, 0.053f), 1900, 0.1f, 7),
        new("drum", Stuff.Metal, DynamicsPartShape.Cylinder, new(0.29f, 0.44f, 0.29f), 90, 0.2f, Hollow: true),
        new("pipe", Stuff.Metal, DynamicsPartShape.Cylinder, new(0.025f, 0.6f, 0.025f), 3000, 0.35f),
        new("bottle", Stuff.Glass, DynamicsPartShape.Cylinder, new(0.04f, 0.13f, 0.04f), 900, 0.25f, 3.5f, true),
        new("bone", Stuff.Bone, DynamicsPartShape.Cylinder, new(0.018f, 0.2f, 0.018f), 1500, 0.3f, 7),
        new("clod", Stuff.Earth, DynamicsPartShape.Sphere, new(0.12f), 1500, 0, 4),
        new("crystal", Stuff.Crystal, DynamicsPartShape.Box, new(0.06f, 0.18f, 0.06f), 2650, 0.2f, 5),
    ];

    /// <summary>The product's number for how it sounds.</summary>
    public uint Sound => Hollow ? Sounds.HollowOf(Stuff) : (uint)Stuff;

    public float Mass => Weight * Shape switch
    {
        DynamicsPartShape.Sphere => 4f / 3 * MathF.PI * MathF.Pow(Half.X, 3),
        DynamicsPartShape.Cylinder => MathF.PI * Half.X * Half.X * 2 * Half.Y,
        _ => 8 * Half.X * Half.Y * Half.Z,
    };

    /// <summary>What it breaks into: boxes of its material that weigh as much together, and where each was in it.</summary>
    public (Thing Piece, Vector3 At)[] Pieces()
    {
        // A box as large as what is round in it.
        Vector3 box = Shape switch
        {
            DynamicsPartShape.Sphere => Half * 0.75f,
            DynamicsPartShape.Cylinder => Half * new Vector3(0.85f, 1, 0.85f),
            _ => Half,
        };
        int Along(float half) => half < ThinnestHalf ? 1 : half > 3 * ThinnestHalf && half > 1.9f * MathF.Min(box.X, box.Z) ? 4 : 2;
        (int x, int y, int z) = (Along(box.X), Along(box.Y), Along(box.Z));
        Vector3 half = box / new Vector3(x, y, z);
        Thing piece = new($"piece of {Name}", Stuff, DynamicsPartShape.Box, half, Mass / (8 * box.X * box.Y * box.Z), Bounce);
        return [.. from i in Enumerable.Range(0, x) from j in Enumerable.Range(0, y) from k in Enumerable.Range(0, z)
                   select (piece, half * new Vector3(2 * i + 1 - x, 2 * j + 1 - y, 2 * k + 1 - z))];
    }
}

/// <summary>The bodies in the yard, and how they look.</summary>
internal sealed class Things : IDisposable
{
    private const ulong FirstObject = 100;
    private const int MostThrown = 240, CylinderSides = 20;
    private const float Friction = 0.6f;
    /// <summary>How fast the pieces of a thing fly apart.</summary>
    private const float Apart = 1.2f;
    /// <summary>The wall: bricks along, courses, and where it stands.</summary>
    private const int WallLength = 18, WallCourses = 20;
    private const float WallZ = -8, WallGap = 0.002f;
    /// <summary>How far every other course is shifted, in bricks: at a half, the brick at its end tips off.</summary>
    private const float CourseShift = 0.4f;

    private readonly IEngineContext engine;
    private readonly DynamicsWorld world;
    private readonly List<(DynamicsBody Body, Thing Thing)> bodies = [];
    private readonly Dictionary<Stuff, Appearance> boxes = [], balls = [], cylinders = [];
    private readonly List<IDisposable> kept = [];
    private int standing;
    private AppearanceFact[] facts = [];

    public Things(IEngineContext engine, DynamicsWorld world)
    {
        (this.engine, this.world) = (engine, world);
        foreach (Stuff stuff in Yard.All)
        {
            boxes[stuff] = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, Yard.Paint(stuff))));
            balls[stuff] = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Sphere, false, Yard.Paint(stuff))));
            Material material = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(Yard.Paint(stuff), default, 0.6f, new(1, 1, 1, 1), default, 0, false)));
            cylinders[stuff] = Keep(engine.Graphics.CreateMeshAppearance(Keep(engine.Graphics.CreateMeshResource(Cylinder(material)))));
        }
        Reset();
    }

    public int Count => bodies.Count;
    public IReadOnlyList<AppearanceFact> Facts => facts;

    /// <summary>The wall whole again, a row of everything on the strip it is made of, and nothing else; asleep until something touches it.</summary>
    public void Reset()
    {
        Clear();
        Thing brick = Thing.WallBrick;
        for (int course = 0; course < WallCourses; course++)
        for (int at = 0; at < WallLength; at++)
        {
            float x = (at - WallLength / 2f + (course % 2) * CourseShift) * 2 * (brick.Half.X + WallGap / 2);
            Add(brick, new(x, brick.Half.Y + course * 2 * brick.Half.Y, WallZ), Quaternion.Identity, Vector3.Zero, Vector3.Zero, sleeping: true);
        }
        for (int index = 0; index < Thing.All.Length; index++)
        {
            Thing thing = Thing.All[index];
            bool first = index == 0 || Thing.All[index - 1].Stuff != thing.Stuff;
            float height = thing.Shape == DynamicsPartShape.Sphere ? thing.Half.X : thing.Half.Y;
            Vector3 at = new(Yard.Middle(thing.Stuff) + (first ? -0.7f : 0.7f), height, 1);
            Add(thing, at, Quaternion.Identity, Vector3.Zero, Vector3.Zero, sleeping: true);
        }
        standing = bodies.Count;
        Follow(index => engine.Dynamics.Read(new(bodies[index].Body)).Transform);
    }

    /// <summary>Throws one thing in.</summary>
    public void Throw(Thing thing, Vector3 from, Vector3 velocity, Vector3 spin)
    {
        Room();
        Add(thing, from, Quaternion.CreateFromYawPitchRoll(0.4f, 0.2f, 0.1f), velocity, spin);
    }

    /// <summary>Pushes the body a ray meets.</summary>
    public void Push(DynamicsRayHit hit, Vector3 direction, float speed, float mostImpulse)
    {
        if (Find(hit.Body) is not { Thing: { } thing } found) return;
        engine.Dynamics.ApplyPointImpulse(new(found.Body, hit.Point, direction * MathF.Min(thing.Mass * speed, mostImpulse)));
    }

    /// <summary>
    /// Breaks a thing in two or more, if it is one that breaks. Its pieces go on as it did, and that it breaks is a blow of
    /// its own (<c>Impacts.Strike</c>): the solver only knows that there are other bodies now.
    /// </summary>
    public void Break(DynamicsBodyReference broken, float speed)
    {
        int at = bodies.FindIndex(each => broken == each.Body);
        if (at < 0 || !float.IsFinite(bodies[at].Thing.Breaks)) return;
        (DynamicsBody body, Thing thing) = bodies[at];
        var was = engine.Dynamics.Read(new(body));
        engine.Impacts.Strike(was.Transform.Translation, thing.Sound, thing.Mass, speed);
        body.Dispose();
        bodies.RemoveAt(at);
        if (at < standing) standing--;
        foreach ((Thing piece, Vector3 from) in thing.Pieces())
        {
            Vector3 away = Vector3.Transform(from, was.Transform.Rotation);
            Vector3 flies = was.LinearVelocity + Vector3.Cross(was.AngularVelocity, away) + Apart * Vector3.Normalize(away + 0.01f * Vector3.UnitY);
            Room();
            Add(piece, was.Transform.Translation + away, was.Transform.Rotation, flies, was.AngularVelocity);
        }
    }

    public (DynamicsBody Body, Thing? Thing) Find(DynamicsBodyReference body) => bodies.FirstOrDefault(each => body == each.Body);

    public string Name(DynamicsBodyReference body) => body.Value == 0 ? "ground" : Find(body).Thing?.Name ?? "walker";

    /// <summary>Lets the world go on by a step, and gives how many contacts it had.</summary>
    public uint Step(float seconds)
    {
        DynamicsStepAndReadResult result = engine.Dynamics.StepAndRead(
            new(world, seconds, 1, default, bodies.Select(each => each.Body).ToArray()));
        Follow(index => result.Bodies.Span[index].Readout.Transform);
        return result.ContactCount;
    }

    private void Follow(Func<int, Transform> read)
    {
        if (facts.Length != bodies.Count) facts = new AppearanceFact[bodies.Count];
        for (int index = 0; index < facts.Length; index++)
        {
            Transform at = read(index);
            Thing thing = bodies[index].Thing;
            (Appearance look, Vector3 size) = thing.Shape switch
            {
                DynamicsPartShape.Sphere => (balls[thing.Stuff], new Vector3(2 * thing.Half.X)),
                DynamicsPartShape.Cylinder => (cylinders[thing.Stuff], new Vector3(thing.Half.X, thing.Half.Y, thing.Half.X)),
                _ => (boxes[thing.Stuff], 2 * thing.Half),
            };
            facts[index] = new(FirstObject + (ulong)index, false, 0, new(at.Translation, at.Rotation, size), look, true, RenderLayer.Scene);
        }
    }

    public void Dispose()
    {
        Clear();
        for (int index = kept.Count - 1; index >= 0; index--) kept[index].Dispose();
    }

    /// <summary>Takes the oldest thing away that was thrown, when there are many.</summary>
    private void Room()
    {
        if (bodies.Count - standing < MostThrown) return;
        bodies[standing].Body.Dispose();
        bodies.RemoveAt(standing);
    }

    private void Add(Thing thing, Vector3 at, Quaternion turned, Vector3 velocity, Vector3 spin, bool sleeping = false)
    {
        DynamicsBodyProperties properties = new(thing.Mass, default, velocity, spin, default, 0, 0.1f, 1, Friction, thing.Bounce,
            uint.MaxValue, uint.MaxValue, true, sleeping, thing.Half.Y < 0.1f);
        DynamicsPart part = new(thing.Shape, Vector3.Zero, Quaternion.Identity, thing.Half, thing.Half.Y, thing.Half.X, 0, 0);
        DynamicsBody body = engine.Dynamics.CreateCompoundBody(new(world, new(at, turned, Vector3.One), new[] { part }, default, properties));
        engine.Impacts.SetBody(body, thing.Sound);
        bodies.Add((body, thing));
    }

    private void Clear()
    {
        foreach ((DynamicsBody body, _) in bodies) body.Dispose();
        bodies.Clear();
    }

    private T Keep<T>(T made) where T : IDisposable
    {
        kept.Add(made);
        return made;
    }

    /// <summary>A cylinder of radius 1 from -1 to 1 along Y.</summary>
    private static MeshResourceCreateRequest Cylinder(Material material)
    {
        List<Vector3> positions = [], normals = [];
        List<uint> indices = [];
        void Quad(Vector3 a, Vector3 b, Vector3 c, Vector3 d, Vector3 left, Vector3 right)
        {
            uint first = (uint)positions.Count;
            positions.AddRange([a, b, c, d]);
            normals.AddRange([left, right, right, left]);
            indices.AddRange([first, first + 2, first + 1, first, first + 3, first + 2]);
        }
        for (int side = 0; side < CylinderSides; side++)
        {
            Vector3 left = Round(side), right = Round(side + 1), up = Vector3.UnitY;
            Quad(left - up, right - up, right + up, left + up, left, right);
            Quad(left + up, right + up, up, up, up, up);
            Quad(right - up, left - up, -up, -up, -up, -up);
        }
        return new(positions.ToArray(), normals.ToArray(), new Vector2[positions.Count], indices.ToArray(),
            new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) });
    }

    private static Vector3 Round(int side)
    {
        (float sin, float cos) = MathF.SinCos(side * MathF.Tau / CylinderSides);
        return new(cos, 0, sin);
    }
}
