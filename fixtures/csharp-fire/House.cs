using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>
/// The house with fire, smoke and gravity in it. The Engine burns it, and the SDK's <see cref="VoxelUpkeep"/> takes away what
/// burnt, voxels and cells of bodies alike. What is here is the house's own rule of what wood holds up and how far.
/// </summary>
internal sealed class House : Play
{
    /// <summary>How far sound wood reaches out from what holds it, in voxels of its length. Charred, it reaches less than half of that.</summary>
    private const int Reach = 60, SoundStep = 2, CharredStep = 5;
    private const int FewestToFall = 8;
    private const float Density = 500, TimberSeconds = 45;
    private const ulong FirstPane = 1;
    private const uint FogRegion = 1;
    // A game's smoke hides an eighth of what real smoke does, or there is no fire to see.
    private static readonly SmokeLook Look = new() { Hides = 1.1f, Albedo = new(0.3f, 0.29f, 0.28f) };

    private readonly IEngineContext engine;
    private readonly HouseLook look;
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation scene;
    private readonly VoxelBodyPresentation debris;
    private readonly DynamicsWorld world;
    private readonly Dictionary<VoxelAddress, Of> voxels = Plan.Build();
    /// <summary>Has the table, and what came down.</summary>
    private readonly VoxelUpkeep kept;
    private readonly VoxelPlace place;
    private readonly FirePresentation flames;
    private int charred, gone;

    public House(IEngineContext engine)
    {
        this.engine = engine;
        look = new(engine);
        VoxelSceneMaterialBinding[] looks = look.Materials;
        session = engine.Spatial.CreateSession(new(Plan.Voxel, Plan.ChunkSize, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ConfigureVertexOcclusion(new(session, 0.7f));
        engine.Voxel.ApplyEdits(new(session, voxels.Select(voxel => new VoxelEdit(0, VoxelEditKind.Set, voxel.Key, (uint)voxel.Value)).ToArray()));
        scene = engine.VoxelScenePresentation.ProjectScene(new(session, looks));
        debris = engine.VoxelBodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(looks) with { Drawing = VoxelBodyDrawing.Automatic, CornerOcclusion = 0.7f });
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.BindWorldCollision(new(world, session));

        place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(session, default, Plan.Width, Plan.Height, Plan.Depth));
        engine.VoxelPlace.SetSolids(new(place, Plan.Panes.Select((pane, at) =>
            new VoxelPlaceSolid(FirstPane + (ulong)at, pane.Middle, Quaternion.Identity, pane.Half, (uint)Of.Stone)).ToArray(), default));
        engine.Smoke.SetMaterials(new(place, Plan.Heat));
        engine.Smoke.Show(place, FogRegion, Look);

        Fire = engine.Fire.Create(new FireCreateRequest(session));
        engine.Fire.SetMatters(Fire,
            FireMatters.Timber((uint)Of.Timber, (uint)Of.Char) with { Seconds = TimberSeconds, Grows = 4, Skin = 1_700 },
            FireMatters.Char((uint)Of.Char) with { Seconds = TimberSeconds, Grows = 4, Skin = 1_700 },
            FireMatters.Thatch((uint)Of.Books) with { Seconds = 60 }, FireMatters.Cloth((uint)Of.Cloth), FireMatters.Oil((uint)Of.Oil));
        engine.Fire.SetPlaces(Fire, place);
        flames = new(engine, Fire, new FireLook { Session = session, VoxelSize = Plan.Voxel, Blocks = Plan.Glass });

        (VoxelBodyCell size, uint[] slots) = Plan.Table();
        kept = new(engine, session, world)
        {
            Scene = scene, Drawn = debris, Place = place, Fire = Fire,
            Rules = new() { SmallestBody = FewestToFall, Body = new(Density), Loosens = Loosens },
        };
        kept.Keep(engine.VoxelBodies.Create(new VoxelBodyCreateRequest(size, Plan.Voxel, Plan.TableStands.Low, slots)));
    }

    public override Fire Fire { get; }
    public override VoxelPlace? Place => place;
    public override IReadOnlyDictionary<string, (Vector3 Eye, Vector3 Target)> Views { get; } = new Dictionary<string, (Vector3, Vector3)>
    {
        ["wide"] = (new(6.6f, 3.6f, 8.9f), new(3, 2.75f, 1.6f)),
        ["books"] = (new(4.6f, 1.7f, 4.3f), new(0.9f, 1.2f, 1)),
        ["under"] = (new(5.9f, 1.2f, 4.2f), new(2.6f, 2.4f, 1.6f)),
        ["upstairs"] = (new(6.3f, 4.6f, 4.4f), new(2.8f, 3, 1.8f)),
    };

    public override IReadOnlyList<Cue> Show =>
        [new(1, () => engine.Fire.SetTorch(Fire, Match, Plan.Kindling, TorchWatts)), new(9, () => engine.Fire.RemoveTorch(Fire, Match))];

    public override void Step(float seconds)
    {
        kept.Follow();
        engine.Dynamics.Step(new(world, seconds, 1, default));
    }

    public override void Update(float seconds) => flames.Update(seconds);

    public override Vector3? Aim(Vector3 from, Vector3 along)
    {
        SpatialHit hit = engine.Spatial.PickVoxel(new(session, from, along, 30));
        return hit.Present ? from + along * ((float)hit.Distance - Plan.Voxel / 2) : null;
    }

    public override void Splash(Vector3 at) => engine.Fire.Wet(Fire, at, new(0.7f, 0.5f, 0.7f), 1.5f);

    public override void Pour(Vector3 at) => engine.Fire.Cover(Fire, at, new(0.2f, 0.2f, 0.2f), (uint)Of.Oil);

    public override string Inspect()
    {
        SmokeRoom library = engine.Smoke.ReadRoom(new(place, Plan.Library.Low, Plan.Library.High));
        SmokeRoom bedroom = engine.Smoke.ReadRoom(new(place, Plan.Bedroom.Low, Plan.Bedroom.High));
        return string.Join('\n',
            $"house: {charred} charred, {gone} gone, {kept.Bodies.Count} bodies",
            $"library: {library.Smoke:F1} g, {library.Warmth:F0} K at the mean, {library.Warmest:F0} at most",
            $"bedroom: {bedroom.Smoke:F1} g, {bedroom.Warmth:F0} K at the mean, {bedroom.Warmest:F0} at most",
            $"smoke: load {engine.Smoke.Read(place).Load:P2}");
    }

    public override void Dispose()
    {
        flames.Dispose();
        kept.Dispose();
        Fire.Dispose();
        place.Dispose();
        debris.Dispose();
        scene.Dispose();
        world.Dispose();
        session.Dispose();
        look.Dispose();
    }

    /// <summary>What falls once the house is as the fire says it is.</summary>
    private IEnumerable<ReadOnlyMemory<VoxelAddress>> Loosens(IReadOnlyList<VoxelEdit> edits)
    {
        foreach (VoxelEdit edit in edits)
        {
            if (edit.Kind == VoxelEditKind.Clear) { gone += voxels.Remove(edit.Address) ? 1 : 0; continue; }
            charred++;
            voxels[edit.Address] = (Of)edit.MaterialSlot;
        }
        foreach (List<VoxelAddress> loose in Loose())
        {
            foreach (VoxelAddress at in loose) voxels.Remove(at);
            if (loose.Count < FewestToFall) gone += loose.Count;
            yield return loose.ToArray();
        }
    }

    /// <summary>
    /// The groups of voxels that nothing holds any more. Stone stands, and holds what stands on it and the floor
    /// that is let into the walls; everything else hangs on those by the shortest way through wood, and charred wood
    /// makes that way longer.
    /// </summary>
    private List<List<VoxelAddress>> Loose()
    {
        Dictionary<VoxelAddress, int> held = [];
        Queue<VoxelAddress>[] waits = [.. Enumerable.Range(0, CharredStep + 1).Select(_ => new Queue<VoxelAddress>())];
        foreach ((VoxelAddress at, Of of) in voxels)
            if (of != Of.Stone && (Plan.LetIn(at) ? Beside(at) : [at with { Y = at.Y - 1 }]).Any(by => voxels.GetValueOrDefault(by) == Of.Stone)) { held[at] = 0; waits[0].Enqueue(at); }
        for (int far = 0, empty = 0; far <= Reach && empty <= CharredStep; far++)
        {
            Queue<VoxelAddress> now = waits[far % waits.Length];
            empty = now.Count == 0 ? empty + 1 : 0;
            while (now.TryDequeue(out VoxelAddress at))
            {
                if (held[at] < far) continue;
                foreach (VoxelAddress by in Beside(at))
                {
                    if (!voxels.TryGetValue(by, out Of of) || of == Of.Stone) continue;
                    int along = far + (of == Of.Char ? CharredStep : SoundStep);
                    if (along > Reach || held.TryGetValue(by, out int known) && known <= along) continue;
                    held[by] = along;
                    waits[along % waits.Length].Enqueue(by);
                }
            }
        }
        List<List<VoxelAddress>> groups = [];
        HashSet<VoxelAddress> seen = [];
        foreach ((VoxelAddress at, Of of) in voxels)
        {
            if (of == Of.Stone || held.ContainsKey(at) || !seen.Add(at)) continue;
            List<VoxelAddress> group = [at];
            for (int next = 0; next < group.Count; next++)
                foreach (VoxelAddress by in Beside(group[next]))
                    if (voxels.TryGetValue(by, out Of other) && other != Of.Stone && !held.ContainsKey(by) && seen.Add(by)) group.Add(by);
            groups.Add(group);
        }
        return groups;
    }

    private static VoxelAddress[] Beside(VoxelAddress at) =>
    [
        at with { X = at.X - 1 }, at with { X = at.X + 1 }, at with { Y = at.Y - 1 },
        at with { Y = at.Y + 1 }, at with { Z = at.Z - 1 }, at with { Z = at.Z + 1 },
    ];

    private static VoxelAddress Address(Vector3 at) =>
        new((long)MathF.Floor(at.X / Plan.Voxel), (long)MathF.Floor(at.Y / Plan.Voxel), (long)MathF.Floor(at.Z / Plan.Voxel));
}
