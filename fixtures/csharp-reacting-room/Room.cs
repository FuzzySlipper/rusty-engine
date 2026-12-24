using System.Numerics;
using Rusty.Engine;

namespace CsharpReactingRoom;

/// <summary>What the room is made of. The numbers are the voxels' material slots, by which every service knows them.</summary>
internal enum Stuff : uint { Wood = 1, Char, Brick, Glass, Iron, Oil }

/// <summary>A room that burns, floods and blows up: everything it takes, in the order it takes it.</summary>
internal sealed class Room : IDisposable
{
    private const float Voxel = 0.125f;
    private const int Wide = 72, High = 34, Deep = 60, Floor = 4;
    private const ulong Door = 1, Main = 1, Lamp = 1;
    private static readonly Vector3 Burst = new Vector3(50, 25, 13) * Voxel;

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation scene;
    private readonly VoxelBodyPresentation debris;
    private readonly DynamicsWorld world;
    private readonly VoxelPlace place;
    private readonly Fire fire;
    private readonly FirePresentation flames;
    private readonly Blast blast;
    private readonly BlastPresentation bangs;
    private readonly WaterPresentation spray;
    private readonly SmokePresentation drift;
    private readonly VoxelUpkeep kept;
    private Vector3 wind;

    public Room(IEngineContext engine, VoxelSceneMaterialBinding[] looks, Material water, Material falls)
    {
        this.engine = engine;

        // The voxels, their picture, and a world for what falls and flies.
        session = engine.Spatial.CreateSession(new(Voxel, 16, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ApplyEdits(new(session, Build().Select(voxel => new VoxelEdit(0, VoxelEditKind.Set, voxel.Key, (uint)voxel.Value)).ToArray()));
        engine.Voxel.ConfigureMaterialOcclusion(new(session, new VoxelMaterialOcclusion[] { new((uint)Stuff.Glass, false) }));
        scene = engine.VoxelScenePresentation.ProjectScene(new(session, looks));
        debris = engine.VoxelBodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(looks) with { Drawing = VoxelBodyDrawing.Automatic });
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.BindWorldCollision(new(world, session));

        // The place: a box round the room with a metre of air about it. All that flows, flows in here.
        place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(session, default, Wide, High, Deep));

        // Smoke and heat: how each material passes warmth on. What is not named is stone.
        engine.Smoke.SetMaterials(new(place, new SmokeMaterial[]
        {
            new((uint)Stuff.Wood, Conductivity: 0.15f, HeatCapacity: 800_000), new((uint)Stuff.Char, 0.1f, 300_000), new((uint)Stuff.Iron, 45, 3_500_000),
        }));
        engine.Smoke.Show(place, fogRegion: 1, new SmokeLook() with { Hides = 0.4f });
        drift = new(engine, place);                                                 // and what of it leaves the place

        // Water: only how it looks.
        engine.PlaceWater.Present(place, water, falls, new[] { (uint)Stuff.Glass });
        spray = new(engine, place);

        // Fire: what burns. Brick, glass and iron are not named, so they only get warm.
        fire = engine.Fire.Create(new FireCreateRequest(session));
        engine.Fire.SetMatters(fire, FireMatters.Timber((uint)Stuff.Wood, (uint)Stuff.Char) with { Seconds = 60, Grows = 4, Skin = 1_700 },
            FireMatters.Char((uint)Stuff.Char) with { Seconds = 60, Grows = 4, Skin = 1_700 }, FireMatters.Oil((uint)Stuff.Oil));
        engine.Fire.SetPlaces(fire, place);
        flames = new(engine, fire, new FireLook { Session = session, VoxelSize = Voxel });

        // Blasts: what gives way, and how much it stands. Iron is not named, so it stands anything.
        blast = engine.Blast.Create(new BlastCreateRequest(place, world) with { Throws = 3 });
        engine.Blast.SetMatters(blast, BlastMatters.Boards((uint)Stuff.Wood) with { Dust = 0.5f }, BlastMatters.Boards((uint)Stuff.Char) with { Pressure = 3_000, Dust = 2 },
            BlastMatters.Brick((uint)Stuff.Brick) with { Dust = 1 }, BlastMatters.Glass((uint)Stuff.Glass) with { Dust = 0 });
        bangs = new(engine, new BlastLook
        {
            Splinters = slot => (Stuff)slot switch { Stuff.Glass => BlastSplinters.Glass, Stuff.Brick => BlastSplinters.Masonry, _ => BlastSplinters.Timber },
        });

        // Sound: walls and doors muffle it, and what each is like when something hits it.
        engine.Audio.SetAcousticSpace(session);
        engine.Impacts.SetSounds(new ImpactSoundsRequest(
            new ImpactMaterial[] { new((uint)Stuff.Wood, ImpactSound.Wood), new((uint)Stuff.Brick, ImpactSound.Brick), new((uint)Stuff.Glass, ImpactSound.Glass), new((uint)Stuff.Iron, ImpactSound.Metal) },
            new ImpactVoxel[] { new((uint)Stuff.Wood, (uint)Stuff.Wood), new((uint)Stuff.Char, (uint)Stuff.Wood), new((uint)Stuff.Brick, (uint)Stuff.Brick), new((uint)Stuff.Glass, (uint)Stuff.Glass), new((uint)Stuff.Iron, (uint)Stuff.Iron) }));
        engine.Impacts.Listen(world);

        // And what keeps the voxels, their picture and what falls of them in step with the fire and the blasts.
        kept = new VoxelUpkeep(engine, session, world)
        {
            Scene = scene, Drawn = debris, Place = place, Fire = fire, Blast = blast,
            Rules = new() { Ground = new[] { VoxelBodySceneRegion.Below(Floor) }, SmallestBody = 8, Body = new(Density: 500) },
        };

        // A door in the doorway and a table to float, burn and fly.
        SetDoor(open: true);
        kept.Keep(engine.VoxelBodies.Create(new VoxelBodyCreateRequest(new(14, 6, 8), Voxel, new Vector3(28, Floor, 16) * Voxel, Table())));
        Float();
    }

    public bool DoorOpen { get; private set; }
    public bool DoorStands { get; private set; } = true;
    public bool Flows { get; private set; }

    /// <summary>What the fire, the blast and the water did to the room, once an update.</summary>
    public void Update(uint steps, float seconds)
    {
        // What burnt and broke goes, and what hung on it falls.
        VoxelUpkeepResult done = kept.Follow();
        if (done.Came.Count + done.Went.Count > 0) Float();
        if (done.Broken.ToArray().Any(piece => piece.Kind == BlastBreakKind.Solid && piece.Id == Door)) DoorStands = false;
        if (steps > 0) engine.Dynamics.Step(new(world, seconds, steps, default));

        // And what is seen of it all.
        bangs.Break(done.Broken.Span);
        bangs.Update(steps * seconds);
        flames.Update(steps * seconds);
        spray.Update(steps * seconds);
        drift.Update(steps * seconds, wind);
    }

    /// <summary>Holds a flame to a point, or takes it away.</summary>
    public void Light(Vector3? at)
    {
        if (at is { } point) engine.Fire.SetTorch(fire, Lamp, point, watts: 25_000);
        else engine.Fire.RemoveTorch(fire, Lamp);
    }

    /// <summary>Oil on whatever is solid about a point. Bare wood is slow to catch, oil is not.</summary>
    public void Spill(Vector3 at) => engine.Fire.Cover(fire, at, new(0.4f), (uint)Stuff.Oil);

    /// <summary>A blast throws and breaks and lights nothing, so its fireball is a flare of the fire's.</summary>
    public void Explode(Vector3 at, float kilograms)
    {
        engine.Blast.Detonate(blast, at, kilograms, smoke: 60 * kilograms);
        engine.Fire.Flare(fire, at, new(0.8f * MathF.Cbrt(kilograms)), joules: 400_000 * kilograms);
        bangs.GoesOff(at, kilograms);
    }

    /// <summary>A burst main under the ceiling, cubic metres a second.</summary>
    public void Flood(bool on)
    {
        Flows = on;
        if (on) engine.PlaceWater.SetSource(place, new(Main, Burst, default, Rate: 0.8f));
        else engine.PlaceWater.RemoveSource(place, Main);
    }

    /// <summary>The leaf shut in the doorway, or turned out of it.</summary>
    public void SetDoor(bool open)
    {
        if (!DoorStands) return;
        DoorOpen = open;
        Vector3 shut = new Vector3(52, Floor + 8, 45) * Voxel, half = new Vector3(4, 8, 0.4f) * Voxel, hinge = shut + new Vector3(half.X, 0, 0);
        Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, open ? MathF.PI / 2 : 0);
        Leaf = new(Door, hinge + Vector3.Transform(shut - hinge, turn), turn, half, (uint)Stuff.Wood);
        engine.VoxelPlace.SetSolid(place, Leaf);
    }

    public VoxelPlaceSolid Leaf { get; private set; }

    /// <summary>Wind in metres a second and rain in millimetres an hour. The fire has the same as its place.</summary>
    public void Weather(Vector3 blows, float rain)
    {
        wind = blows;
        engine.VoxelPlace.SetWeather(place, blows, warmth: 5, rain);
    }

    /// <summary>What it is like for someone whose eyes are at a point. What it does to them is the game's.</summary>
    public (SmokeSample Air, FireSample Heat, PlaceWaterSample Water, BlastSample Blast) Feel(Vector3 eyes) =>
        (engine.Smoke.Sample(place, eyes), engine.Fire.Sample(fire, eyes), engine.PlaceWater.Sample(place, eyes), engine.Blast.Sample(blast, eyes));

    /// <summary>Where a line of sight meets the room.</summary>
    public Vector3? Aim(Vector3 from, Vector3 along)
    {
        SpatialHit hit = engine.Spatial.PickVoxel(new(session, from, along, 30));
        return hit.Present ? from + along * ((float)hit.Distance - Voxel / 2) : null;
    }

    public (FireReadout Fire, SmokeReadout Smoke, PlaceWaterReadout Water, BlastReadout Blast, VoxelPlaceReadout Place, int Bodies) Read() =>
        (engine.Fire.Read(fire), engine.Smoke.Read(place), engine.PlaceWater.Read(place), engine.Blast.Read(blast), engine.VoxelPlace.Read(place), kept.Bodies.Count);

    public void Dispose()
    {
        engine.Impacts.Ignore(world);
        flames.Dispose();
        bangs.Dispose();
        spray.Dispose();
        drift.Dispose();
        kept.Dispose();
        blast.Dispose();
        fire.Dispose();
        engine.PlaceWater.Hide(place);
        place.Dispose();
        debris.Dispose();
        scene.Dispose();
        world.Dispose();
        session.Dispose();
    }

    /// <summary>Whatever is loose floats, the table and what came down alike.</summary>
    private void Float() => engine.Dynamics.SetWater(new DynamicsWaterRequest(world, place, kept.Bodies.Select(body => body.Moving).ToArray()));

    private static Dictionary<VoxelAddress, Stuff> Build()
    {
        Dictionary<VoxelAddress, Stuff> voxels = [];
        void Box(Stuff? of, int x0, int y0, int z0, int x1, int y1, int z1)
        {
            for (int z = z0; z < z1; z++)
                for (int y = y0; y < y1; y++)
                    for (int x = x0; x < x1; x++)
                        if (of is { } stuff) voxels[new(x, y, z)] = stuff;
                        else voxels.Remove(new(x, y, z));
        }
        Box(Stuff.Brick, 0, 0, 0, Wide, Floor, Deep);
        Box(Stuff.Brick, 8, Floor, 8, 60, 28, 46);                                  // four walls
        Box(null, 10, Floor, 10, 58, 28, 44);
        Box(Stuff.Glass, 14, 9, 44, 44, 24, 45);                                    // a window all along the front
        Box(null, 14, 9, 45, 44, 24, 46);
        Box(null, 48, Floor, 44, 56, 20, 46);                                       // the doorway beside it
        Box(Stuff.Iron, 33, Floor, 26, 35, 24, 28);                                 // a post and a girder
        Box(Stuff.Iron, 10, 24, 26, 58, 26, 28);
        for (int x = 14; x < 58; x += 10) Box(Stuff.Wood, x, 26, 8, x + 2, 28, 46); // beams, and boards over them
        Box(Stuff.Wood, 8, 28, 8, 60, 29, 46);
        Box(Stuff.Wood, 10, Floor, 10, 11, 26, 30);                                 // a corner panelled up to them, with shelves
        Box(Stuff.Wood, 10, Floor, 10, 26, 26, 11);
        for (int y = 8; y < 24; y += 5) Box(Stuff.Wood, 11, y, 11, 14, y + 1, 26);
        return voxels;
    }

    private static uint[] Table()
    {
        uint[] cells = new uint[14 * 6 * 8];
        for (int at = 0; at < cells.Length; at++)
        {
            (int x, int y, int z) = (at % 14, at / 14 % 6, at / (14 * 6));
            if (y == 5 || x is 0 or 13 && z is 0 or 7) cells[at] = (uint)Stuff.Wood;
        }
        return cells;
    }
}
