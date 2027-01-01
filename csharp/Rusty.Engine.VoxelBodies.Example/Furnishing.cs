using System.Numerics;
using System.Text;
using System.Text.Json;
using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>A room of furniture from cube objects' files: it stands, tips, opens, hangs, breaks, and is saved.</summary>
internal static class Furnishing
{
    private const uint Stone = 1, Wood = 2, Glass = 3, Soot = 4;
    private const float Cell = 0.05f, FineCell = 0.025f, StepSeconds = 1f / 60;
    private const string Table = "table.cubeobject", Chest = "chest.cubeobject", Lamp = "lamp.cubeobject", Crate = "crate.cubeobject", Sign = "sign.cubeobject", Rail = "rail.cubeobject", Roof = "roof.cubeobject";
    private const float Glued = 0.3f;

    public static void Run()
    {
        Dictionary<string, ReadOnlyMemory<byte>> files = new() { [Table] = TableFile(), [Chest] = ChestFile(), [Lamp] = LampFile(), [Crate] = CrateFile(), [Sign] = SignFile(), [Rail] = RailFile(), [Roof] = RoofFile() };
        using EngineTestHost host = EngineTestHost.Create(new() { Content = files });
        host.Call(Stand);
        host.Call(Strike);
        host.Call(Open);
        host.Call(Hang);
        host.Call(Push);
        host.Call(Obstruct);
        host.Call(Keep);
        host.Call(Cling);
        host.Call(GoOn);
        host.Call(Picture);
        host.Call(Slope);
        host.Call(Lose);
    }

    /// <summary>Twenty tables lie asleep where they were put. One loses a leg and tips under the crate on that corner, and one falls and loses its legs whole.</summary>
    private static void Stand(IEngineContext engine)
    {
        using Room room = new(engine);
        CubeObjectKind kind = room.Things.Open(Table, room.Slots);
        Check.That(kind is { Name: "table", Stands: VoxelBodyModelStands.Floor, Parts.Count: 1, Lamps.Count: 0 }, "what the file says of it");
        CubeObject[] tables = [.. Enumerable.Range(0, 20).Select(at => room.Things.Place(kind, new(at % 5 * 2 - 4, 0, at / 5 * 2 - 3), Quaternion.CreateFromAxisAngle(Vector3.UnitY, at * 0.7f)))];
        Vector3 corner = new(-0.525f, 0, -0.525f);
        CubeObject crate = room.Things.Place(room.Things.Open(Crate, room.Slots), tables[7].Position + Vector3.Transform(new(-0.35f, 17 * Cell, -0.35f), tables[7].Turn), tables[7].Turn);
        room.Step(30);
        Check.That(room.Things.All.All(thing => room.Read(thing).Sleeping), "they lie asleep, and so does what stands on one");
        Check.That(room.Things.Save().All(save => save.Bodies is null), "each where it was put");
        VoxelBodyReadout seen = engine.VoxelBodies.Read(tables[7].Bodies.Single().Body);
        Check.That(Vector3.Distance(seen.Transform.Translation + Vector3.Transform(-kind.Parts[0].Corner, tables[7].Turn), tables[7].Position) < 1e-4f, "with its foot there");

        // A shot through one leg.
        LooseVoxelBody shot = tables[7].Bodies.Single();
        Vector3 leg = tables[7].Position + Vector3.Transform(corner with { Y = 0.4f }, tables[7].Turn);
        room.Kept.Take(engine.VoxelBodies.Edit(new VoxelBodyEditRequest(shot.Body, VoxelBodyBrush.Sphere(leg, 0.12f)) with { RubbleBelow = 4 }));
        Check.That(tables[7].Bodies.Count() == 2 && tables[7].Bodies.All(body => room.Things.Find(body.Body) == tables[7]), "the foot of the leg is still of the table");
        LooseVoxelBody foot = tables[7].Bodies.Single(body => body.Body != shot.Body);
        room.Kept.Take(engine.VoxelBodies.Edit(new VoxelBodyEditRequest(foot.Body, VoxelBodyBrush.Sphere(leg, 1))));
        Check.That(tables[7].Bodies.Single().Body == shot.Body, "until it is gone too");
        room.Step(120);
        Vector3 up = Vector3.Transform(Vector3.UnitY, engine.VoxelBodies.Read(shot.Body).Transform.Rotation);
        Check.That(up.Y < 0.95f, $"it tips onto what is left of the leg: {up}");
        Check.That(!room.Things.Save()[^1].Bodies![0].Turn.Equals(tables[7].Turn), "and the crate with it");
        Check.That(tables.Where(table => table != tables[7]).All(table => room.Read(table).Sleeping && table.Bodies.Count() == 1), "and no other woke");

        // The floor goes from under another.
        Vector3 under = tables[19].Position;
        room.Kept.Edit(Enumerable.Range(0, 9).Select(at => new VoxelEdit(VoxelEditKind.Clear, new((long)under.X + at % 3 - 1, -1, (long)under.Z + at / 3 - 1), 0)));
        room.Step(30);
        Check.That(engine.VoxelBodies.Read(tables[19].Bodies.First().Body).Transform.Translation.Y < -0.5f, "it falls with its floor");

        // One that falls from the height of a room lands on its feet, which come off where they are glued.
        CubeObject falls = room.Things.Place(kind, new(0, 3.2f, 8), Quaternion.Identity, loose: true);
        room.Step(120);
        Check.That(falls.Bodies.Count() > 1, "glue gave way");
        LooseVoxelBody[] legs = [.. falls.Bodies.Where(body => room.Cells(body) == 3 * 3 * 15)];
        Check.That(legs.Length > 0, $"and whole legs came off: {string.Join(' ', falls.Bodies.Select(room.Cells))}");
        Console.WriteLine($"A table shot through a leg leans by {MathF.Acos(up.Y) * 180 / MathF.PI:0} degrees, and one that fell 3 m lost {legs.Length} legs.");
    }

    /// <summary>A ball goes through a table, a ram takes a leg off one, a globe falls to shards, and what is spared only moves.</summary>
    private static void Strike(IEngineContext engine)
    {
        using Room room = new(engine);
        CubeObjectKind table = room.Things.Open(Table, room.Slots);
        CubeObject shot = room.Things.Place(table, new(-5, 0, 0), Quaternion.Identity), kicked = room.Things.Place(table, new(0, 0, 0), Quaternion.Identity);
        CubeObject spared = room.Things.Place(table, new(5, 0, 0), Quaternion.Identity), lamp = room.Things.Place(room.Things.Open(Lamp, room.Slots), new(0, 2, -9), Quaternion.Identity);
        uint whole = room.Cells(shot.Bodies.Single());
        // Its table is of thick timber, and takes more than a boot.
        Vector3 ball = new(0, -12, 0), ram = new(0, 0, -4 * room.Read(kicked).MassProperties.Mass);

        room.Strike(shot.Position + new Vector3(0, 2, 0), ball, 1_500);
        uint left = room.Cells(shot.Bodies.Single());
        Check.That(left < whole && left > whole * 0.8f, $"a hole in one table, whose legs stay on: {left} of {whole} cells");
        room.Strike(kicked.Position + new Vector3(-0.525f, 0.3f, 2), ram, 400);
        Check.That(kicked.Bodies.Count() > 1 && kicked.Bodies.Any(body => room.Cells(body) == 3 * 3 * 15), $"a leg off another: {string.Join(' ', kicked.Bodies.Select(room.Cells))}");
        room.Kept.Spare(spared.Bodies.Single().Body);
        room.Strike(spared.Position + new Vector3(-0.525f, 0.3f, 2), ram, 400);
        room.Strike(lamp.Position + new Vector3(0, 0, 3), new(0, 0, -4), 300);
        room.Step(10);
        Check.That(spared.Bodies.Single() is { } moved && room.Cells(moved) == whole && !room.Read(spared).Sleeping, "one that is spared is pushed");
        Check.That(!lamp.IsLit(0) && lamp.Bodies.Count() > 2, $"and a globe is shards: {string.Join(' ', lamp.Bodies.Select(room.Cells))}");
    }

    /// <summary>A lid turns on its hinge as far as it may, and is off it once the hinge is gone.</summary>
    private static void Open(IEngineContext engine)
    {
        using Room room = new(engine);
        CubeObject chest = room.Things.Place(room.Things.Open(Chest, room.Slots), Vector3.Zero, Quaternion.CreateFromAxisAngle(Vector3.UnitY, 1));
        room.Step(60);
        LooseVoxelBody box = chest.Bodies.First(), lid = chest.Bodies.Last();
        Check.That(room.Things.Save()[0].Bodies is null && engine.Dynamics.Read(new DynamicsReadRequest(lid.Moving)).Sleeping, "the lid lies on it");
        float Opened() => 2 * MathF.Acos(Math.Clamp(MathF.Abs(Quaternion.Dot(engine.VoxelBodies.Read(box.Body).Transform.Rotation, engine.VoxelBodies.Read(lid.Body).Transform.Rotation)), 0, 1));
        // Its front edge is thrown up.
        engine.Dynamics.ApplyPointImpulse(new(lid.Moving, Vector3.Transform(new Vector3(0, 0.5f, 0.25f), chest.Turn), Vector3.UnitY * 45));
        float most = 0;
        for (int step = 0; step < 90; step++)
        {
            room.Step(1);
            most = MathF.Max(most, Opened());
        }
        Check.That(most is > 1 and < 1.85f, $"it opens as far as it may: {most}");
        Vector3 hinge = Vector3.Transform(new Vector3(0, 0.5f, -0.25f), engine.VoxelBodies.Read(box.Body).Transform.Rotation) + engine.VoxelBodies.Read(box.Body).Transform.Translation;
        Check.That(Vector3.Distance(hinge, engine.VoxelBodies.Read(lid.Body).Transform.Translation) < 1.2f, "and hangs there");

        // The rim that it hangs on is blown away.
        VoxelBodyCell size = engine.VoxelBodies.Read(box.Body).Size;
        VoxelBodyCellEdit[] rim = [.. Enumerable.Range(0, (int)(size.X * 4)).Select(at => new VoxelBodyCellEdit(new((uint)at % size.X, size.Y - 1 - (uint)at / size.X % 2, (uint)at / (2 * size.X)), 0, 0))];
        room.Kept.Take(engine.VoxelBodies.Edit(new(box.Body, rim)));
        room.Things.Follow();
        engine.Dynamics.ApplyPointImpulse(new(lid.Moving, engine.VoxelBodies.Read(lid.Body).Transform.Translation, Vector3.UnitY * 120));
        float high = 0;
        for (int step = 0; step < 40; step++)
        {
            room.Step(1);
            high = MathF.Max(high, engine.VoxelBodies.Read(lid.Body).Transform.Translation.Y);
        }
        Check.That(high > 1, $"nothing holds it any more: {high}");
    }

    /// <summary>A lamp hangs on a wall, falls with it, and goes out as its glass breaks.</summary>
    private static void Hang(IEngineContext engine)
    {
        using Room room = new(engine);
        CubeObjectKind kind = room.Things.Open(Lamp, room.Slots);
        Check.That(kind.Stands == VoxelBodyModelStands.Wall && kind.Lamps.Count == 1 && kind.Parts[0].SupportCount == 64, "a lamp for a wall");
        // The wall's face is at the south side of its voxels.
        CubeObject lamp = room.Things.Place(kind, new(0.5f, 2.5f, -9), Quaternion.Identity), other = room.Things.Place(kind, new(4.5f, 2.5f, -9), Quaternion.Identity);
        room.Step(60);
        Check.That(lamp.IsLit(0) && room.Things.Save().All(save => save.Bodies is null), "it hangs and shines");
        room.Kept.Edit(Enumerable.Range(0, 9).Select(at => new VoxelEdit(VoxelEditKind.Clear, new(at % 3 - 1, at / 3 + 1, -10), 0)));
        room.Things.Follow();
        Check.That(room.Things.Save()[0].Bodies is [{ Support: [], Cells: null }], "a save made before it has moved knows that nothing holds it");
        room.Step(20);
        Vector3 falls = engine.VoxelBodies.Read(lamp.Bodies.Single().Body).Transform.Translation;
        Check.That(falls.Y < 2 && lamp.IsLit(0), $"it falls with the wall, and shines: {falls}");
        Check.That(room.Things.Save()[1].Bodies is null, "and the other hangs still");
        room.Step(100);
        Check.That(!lamp.IsLit(0) && other.IsLit(0), "its glass broke on the floor");
        Check.That(lamp.Bodies.Count() > 1 && lamp.Bodies.All(body => engine.VoxelBodies.ReadCells(body.Body).ToArray().All(cell => cell.MaterialSlot != Glass)), "and is dark");
    }

    /// <summary>Someone walks into a crate and pushes it along.</summary>
    private static void Push(IEngineContext engine)
    {
        using Room room = new(engine);
        CubeObject crate = room.Things.Place(room.Things.Open(Crate, room.Slots), new(2, 0, 0), Quaternion.Identity);
        room.Step(10);
        Check.That(room.Read(crate).Sleeping, "it stands");
        float went = room.Walk(new(0.6f, 0, 0), Vector2.UnitX, 120);
        float along = engine.VoxelBodies.Read(crate.Bodies.Single().Body).Transform.Translation.X - (2 + crate.Kind.Parts[0].Corner.X);
        Check.That(along > 0.4f, $"it was pushed {along} m by someone who went {went} m");
        Check.That(crate.Bodies.Count() == 1 && room.Things.Save()[0].Bodies is [{ Cells: null }], "whole");
    }

    /// <summary>A path goes round a table where it stands, and round it where it was thrown.</summary>
    private static void Obstruct(IEngineContext engine)
    {
        using Room room = new(engine);
        const ulong Grid = 3;
        room.Kept.Rules = room.Kept.Rules with { Obstructs = new[] { Grid } };
        CubeObject table = room.Things.Place(room.Things.Open(Table, room.Slots), Vector3.Zero, Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.3f));
        room.LayGrid(Grid);
        Check.That(room.Path(Grid, new(-4, 0, 0), new(4, 0, 0)) == 9, "nothing was said of it yet");
        room.Step(2);
        int round = room.Path(Grid, new(-4, 0, 0), new(4, 0, 0));
        Check.That(round > 9, $"{round} cells go round it");
        LooseVoxelBody body = table.Bodies.Single();
        engine.Dynamics.ApplyPointImpulse(new(body.Moving, engine.VoxelBodies.Read(body.Body).Transform.Translation + Vector3.UnitY, new(0, 100, 300)));
        room.Step(20);
        Check.That(room.Path(Grid, new(-4, 0, 0), new(4, 0, 0)) == 9, "on the move it is in nobody's way");
        room.Step(300);
        Transform now = engine.VoxelBodies.Read(body.Body).Transform;
        Vector3 lies = now.Translation + Vector3.Transform(new Vector3(12, 8, 12) * Cell, now.Rotation);
        Check.That(room.Read(table).Sleeping && lies.Z > 2, $"it lies elsewhere: {lies}");
        (int before, int there) = (room.Path(Grid, new(-4, 0, 0), new(4, 0, 0)), room.Path(Grid, new(-4, 0, lies.Z), new(4, 0, lies.Z)));
        Check.That(before == 9 && there > 9, $"and is in the way there: {before} cells where it was and {there} at {lies}");
        room.Things.Remove(table);
        room.Step(2);
        Check.That(room.Path(Grid, new(-4, 0, lies.Z), new(4, 0, lies.Z)) == 9, "until it is gone");

        // One that lay still in the world before the upkeep had it.
        VoxelBody late = engine.VoxelBodies.Place(new(table.Kind.Model, 0, new(Vector3.Zero, Quaternion.Identity, Vector3.One), false));
        DynamicsBody moving = room.Bind(late);
        room.Step(5);
        Check.That(room.Path(Grid, new(-4, 0, 0), new(4, 0, 0)) == 9, "what the upkeep has not is not its business");
        room.Kept.Keep(late, moving);
        room.Step(2);
        Check.That(room.Path(Grid, new(-4, 0, 0), new(4, 0, 0)) > 9, "a table that is kept later is in the way too");
        room.Kept.Dispose();
        Check.That(room.Path(Grid, new(-4, 0, 0), new(4, 0, 0)) == 9, "and none is once the upkeep is gone");
    }

    /// <summary>All of it is saved while one falls, and is there again in another room.</summary>
    private static void Keep(IEngineContext engine)
    {
        CubeObjectSave[] saved;
        uint[] cells;
        using (Room room = new(engine))
        {
            CubeObjectKind table = room.Things.Open(Table, room.Slots), lamp = room.Things.Open(Lamp, room.Slots), chest = room.Things.Open(Chest, room.Slots);
            room.Things.Place(table, new(-3, 0, 0), Quaternion.Identity, id: 5);
            CubeObject shot = room.Things.Place(table, new(0, 0, 0), Quaternion.Identity), gone = room.Things.Place(table, new(3, 0, 0), Quaternion.Identity);
            CubeObject dark = room.Things.Place(lamp, new(0.5f, 2.5f, -9), Quaternion.Identity);
            room.Things.Place(chest, new(3, 0, 3), Quaternion.Identity);
            room.Step(60);
            room.Things.Place(table, new(-3, 3, 3), Quaternion.Identity, loose: true);
            room.Kept.Take(engine.VoxelBodies.Edit(new VoxelBodyEditRequest(shot.Bodies.Single().Body, VoxelBodyBrush.Sphere(new(-0.525f, 0.4f, -0.525f), 0.12f))));
            room.Kept.Take(engine.VoxelBodies.Edit(new VoxelBodyEditRequest(gone.Bodies.Single().Body, VoxelBodyBrush.Sphere(new(3, 0.4f, 0), 3))));
            VoxelBody bulb = dark.Bodies.Single().Body;
            room.Kept.Take(engine.VoxelBodies.Edit(new VoxelBodyEditRequest(bulb, VoxelBodyBrush.Sphere(new(0.5f, 2.5f, -8.7f), 0.12f))));
            room.Step(20);
            saved = JsonSerializer.Deserialize<CubeObjectSave[]>(JsonSerializer.Serialize(room.Things.Save(), Json), Json)!;
            cells = [.. room.Things.All.SelectMany(one => one.Bodies).Select(room.Cells)];
            Check.That(saved[0] is { Bodies: null, Id: 5 } && saved[1].Bodies!.Length == 2 && saved[2].Bodies is [] && !saved[3].Lit[0], "a name and a place, pieces, nothing, and a dark lamp");
            Check.That(saved[4].Bodies is null && saved[5].Bodies is [{ Cells: null, Asleep: false }], "and one that falls");
        }
        using Room other = new(engine);
        foreach (string file in (string[])[Table, Lamp, Chest]) other.Things.Open(file, other.Slots);
        other.Things.Load(saved);
        CubeObjectSave[] again = other.Things.Save();
        Check.That(other.Things.All.SelectMany(one => one.Bodies).Select(other.Cells).SequenceEqual(cells), "all that was there is there");
        Check.That(again.Zip(saved).All(two => Same(two.First, two.Second)), "as it was");
        other.Step(90);
        Check.That(!other.Things.All[3].IsLit(0) && other.Things.All[0].Bodies.Count() == 1, "it goes on from there");
        Check.That(other.Things.All[5].Bodies.Count() > 1, "and the one that fell has come apart at its glue");
        LooseVoxelBody leans = other.Things.All[1].Bodies.MaxBy(other.Cells)!;
        VoxelBodyEditResult hit = engine.VoxelBodies.Edit(new VoxelBodyEditRequest(leans.Body, ReadOnlyMemory<VoxelBodyBrush>.Empty) with
        {
            Jolts = new[] { new VoxelBodyJolt(engine.VoxelBodies.Read(leans.Body).Transform.Translation, 1, 20) },
        });
        Check.That(hit.Pieces.Length >= 3, $"a broken one knows its glue: {hit.Pieces.Length}");
        other.Kept.Take(hit);

        static bool Same(CubeObjectSave one, CubeObjectSave two) => one.Kind == two.Kind && one.Id == two.Id && one.Position == two.Position && one.Lit.SequenceEqual(two.Lit)
            && (one.Bodies is null) == (two.Bodies is null)
            && (one.Bodies is null || one.Bodies.Zip(two.Bodies!).All(pair => pair.First.Origin == pair.Second.Origin && Vector3.Distance(pair.First.Position, pair.Second.Position) < 1e-4f
                && (pair.First.Cells ?? []).SequenceEqual(pair.Second.Cells ?? [])));
    }

    /// <summary>What was on the move when it was saved goes on as it would have.</summary>
    private static void GoOn(IEngineContext engine)
    {
        using Room room = new(engine);
        using Room other = new(engine);
        CubeObjectKind table = room.Things.Open(Table, room.Slots), crate = room.Things.Open(Crate, room.Slots);
        foreach (string file in (string[])[Table, Crate]) other.Things.Open(file, other.Slots);
        // A crate and the half of a table in the air, and a crate that was pushed in this very step.
        CubeObject thrown = room.Things.Place(crate, new(-4, 0, 0), Quaternion.Identity), cut = room.Things.Place(table, new(0, 0, 0), Quaternion.Identity);
        CubeObject pushed = room.Things.Place(crate, new(4, 0, 0), Quaternion.Identity);
        room.Kept.Take(engine.VoxelBodies.Edit(new(cut.Bodies.Single().Body, VoxelBodyBrush.Box(new Vector3(0, 0.4f, 0), new(0.06f, 1, 2), Quaternion.Identity))));
        foreach (LooseVoxelBody body in thrown.Bodies.Concat(cut.Bodies)) room.Throw(body, new(1, 6, 0.5f));
        room.Step(20);
        room.Throw(pushed.Bodies.Single(), new(0, 5, 2));
        other.Things.Load(JsonSerializer.Deserialize<CubeObjectSave[]>(JsonSerializer.Serialize(room.Things.Save(), Json), Json)!);
        (Vector3 At, DynamicsReadout Moves)[] Now(Room of) => [.. of.Things.All.SelectMany(one => one.Bodies)
            .Select(body => (engine.VoxelBodies.Read(body.Body).Transform.Translation, engine.Dynamics.Read(new DynamicsReadRequest(body.Moving))))];
        (Vector3 At, DynamicsReadout Moves)[] before = Now(room), loaded = Now(other);
        Check.That(before.Length == 4 && before.All(body => body.Moves.LinearVelocity.Length() > 1 && body.Moves.AngularVelocity.Length() > 0.5f), "all of them fly and spin");
        Check.That(before.Zip(loaded).All(two => Vector3.Distance(two.First.Moves.LinearVelocity, two.Second.Moves.LinearVelocity) < 1e-3f
            && Vector3.Distance(two.First.Moves.AngularVelocity, two.Second.Moves.AngularVelocity) < 1e-3f && !two.Second.Moves.Sleeping), "as fast after the load");
        room.Step(20);
        other.Step(20);
        float apart = Now(room).Zip(Now(other)).Max(two => Vector3.Distance(two.First.At, two.Second.At));
        Check.That(apart < 0.01f, $"and on the same way: {apart} m apart");
    }

    /// <summary>A rail that lost the wall behind one end hangs by the other, also after a load, and falls once that is gone.</summary>
    private static void Cling(IEngineContext engine)
    {
        VoxelEdit[] west = [new(VoxelEditKind.Clear, new(-2, 2, -10), 0)], east = [new(VoxelEditKind.Clear, new(1, 2, -10), 0)];
        CubeObjectSave[] saved;
        using (Room room = new(engine))
        {
            CubeObject rail = room.Things.Place(room.Things.Open(Rail, room.Slots), new(0, 2.5f, -9), Quaternion.Identity);
            room.Step(2);
            Check.That(room.Things.Save()[0].Bodies is null, "it hangs as it was put");
            room.Kept.Edit(west);
            room.Step(30);
            Check.That(engine.VoxelBodies.Read(rail.Bodies.Single().Body).State.SupportCount == 16, "one end holds it");
            saved = JsonSerializer.Deserialize<CubeObjectSave[]>(JsonSerializer.Serialize(room.Things.Save(), Json), Json)!;
        }
        using Room other = new(engine);
        other.Things.Open(Rail, other.Slots);
        other.Kept.Edit(west);
        other.Step(1);
        other.Things.Load(saved);
        VoxelBody loaded = other.Things.All[0].Bodies.Single().Body;
        other.Step(30);
        Transform hangs = engine.VoxelBodies.Read(loaded).Transform;
        Check.That(engine.VoxelBodies.Read(loaded).State.SupportCount == 16 && Vector3.Distance(hangs.Translation, new(-1.6f, 2.4f, -9)) < 1e-3f, $"and does after a load: {engine.VoxelBodies.Read(loaded).State.SupportCount} cells at {hangs.Translation}");
        other.Kept.Edit(east);
        // Saved again in the same update, it is not held either.
        CubeObjectSave[] again = other.Things.Save();
        other.Step(20);
        Check.That(engine.VoxelBodies.Read(loaded) is { State.SupportCount: 0, Transform.Translation.Y: < 2.2f }, "until its wall is gone too");
        foreach (CubeObject placed in other.Things.All.ToArray()) other.Things.Remove(placed);
        other.Things.Load(again);
        other.Step(20);
        Check.That(engine.VoxelBodies.Read(other.Things.All[0].Bodies.First().Body).Transform.Translation.Y < 2.2f, "nor does a save bring it back");
    }

    /// <summary>Signs show their pictures, each choice of them with a look of its own, on what breaks off and in a save too.</summary>
    private static void Picture(IEngineContext engine)
    {
        using Room room = new(engine);
        const uint Charred = 1;
        using Material pine = engine.Graphics.CreateMaterial(Paint(0.6f)), planed = engine.Graphics.CreateMaterial(Paint(0.8f)), char_ = engine.Graphics.CreateMaterial(Paint(0));
        VoxelBodyPresentationCreateRequest look = new VoxelBodyPresentationCreateRequest(new VoxelSceneMaterialBinding[] { new(Wood, pine) }) with
        {
            FaceMaterials = new VoxelSceneFaceMaterialBinding[] { new(3, Wood, SpatialFace.PosY, planed), new(Charred, Wood, SpatialFace.NegZ, char_) },
        };
        using VoxelBodyPresentation drawn = engine.VoxelBodies.CreatePresentation(look);
        room.Kept.Drawn = drawn;
        uint Plain() => engine.VoxelBodies.ReadPresentation(drawn).BodyCount;
        List<string> asked = [];
        MaterialRequest Show(string name)
        {
            asked.Add(name);
            return Paint(0.1f);
        }

        CubeObjectKind sign = room.Things.Open(Sign, room.Slots);
        Check.That(sign.Pictures is [{ Name: "board", Shows: "inn" }], "a place for a picture, and the one it was made with");
        VoxelBodyModelPictureFit fit = engine.VoxelBodies.ReadModel(sign.Model).PictureFits.Span[0];
        Check.That(fit is { MaterialSlot: Wood, Variant: 4096, PlainVariant: 3, Face: SpatialFace.PosZ }, $"on the south of cubes of its own: {fit}");
        Check.That(fit.TextureScale == new Vector2(1 / 16f, 1 / 8f) && fit.TextureOffset == new Vector2(0.5f, 1), $"once over all of it: {fit}");

        CubeObject first = room.Things.Place(sign, new(-3, 0, 0), Quaternion.Identity);
        Check.That(Plain() == 1 && asked.Count == 0, "without pictures it is drawn as all else");
        room.Things.SetPictures(look, Show);
        CubeObject second = room.Things.Place(sign, new(0, 0, 0), Quaternion.Identity);
        CubeObject smith = room.Things.Place(sign, new(3, 0, 0), Quaternion.Identity, pictures: new Dictionary<string, string> { ["board"] = "smith" });
        room.Things.Place(room.Things.Open(Crate, room.Slots), new(0, 0, 4), Quaternion.Identity);
        Check.That(asked.SequenceEqual(["inn", "smith"]) && Plain() == 1, $"two signs are drawn as one, and one as another: {string.Join(' ', asked)}");
        room.Things.SetPicture(second, "board", "smith");
        room.Things.SetPicture(first, "board", "smith");
        Check.That(asked.Count == 2, "one that is there is not made again");
        room.Things.SetPicture(first, "board", null);
        Check.That(asked.SequenceEqual(["inn", "smith", "inn"]), "and one is gone with the last that shows it");

        // Scorched at its left end, those cubes are the game's charred ones, and no longer the picture's.
        VoxelBody burns = second.Bodies.Single().Body;
        uint Variants(uint variant) => (uint)engine.VoxelBodies.ReadCells(burns).ToArray().Count(cell => cell.MaterialSlot == Wood && VoxelCellState.Variant(cell.State) == variant);
        engine.VoxelBodies.Edit(new VoxelBodyEditRequest(burns, VoxelBodyBrush.Sphere(new(-0.4f, 0.2f, 0), 0.15f, power: -1, scorch: 0)) with { Scorches = new[] { new VoxelBodyScorch(Wood, Charred) } });
        Check.That(Variants(Charred) is > 8 and < 64 && Variants(Charred) + Variants(4096) == 128, $"scorched cubes lose their picture: {Variants(Charred)} of 128");

        // Shot in two: a strip through the middle.
        VoxelBody board = smith.Bodies.Single().Body;
        VoxelBodyCell size = engine.VoxelBodies.Read(board).Size;
        room.Kept.Take(engine.VoxelBodies.Edit(new(board, Enumerable.Range(0, (int)size.Y).Select(y => new VoxelBodyCellEdit(new(size.X / 2, (uint)y, 0), 0, 0)).ToArray())));
        Check.That(smith.Bodies.Count() == 2 && Plain() == 1, "both halves go on showing their own part");
        room.Things.SetPictures(look, Show);
        Check.That(asked.Count == 5, "a new look asks for each that shows");

        CubeObjectSave[] saved = JsonSerializer.Deserialize<CubeObjectSave[]>(JsonSerializer.Serialize(room.Things.Save(), Json), Json)!;
        Check.That(saved[0].Pictures is null && saved[2].Pictures!["board"] == "smith", "a save has the names of what was chosen");
        foreach (CubeObject placed in room.Things.All.ToArray()) room.Things.Remove(placed);
        asked.Clear();
        room.Things.Load(saved);
        Check.That(asked.SequenceEqual(["inn", "smith"]) && room.Things.All[2].Bodies.Count() == 2 && Plain() == 1, $"and they show it again: {string.Join(' ', asked)}");
    }

    /// <summary>A board of slopes keeps them where it is charred and shot in two, and in a save. No whole cube is numbered as one.</summary>
    private static void Slope(IEngineContext engine)
    {
        foreach (uint variant in new uint[] { VoxelCellState.MaximumVariant, 4096, 8191 })
        {
            uint state = VoxelCellState.Encode(1, variant);
            Check.That(!VoxelCellState.HasSlope(state) && VoxelCellState.Variant(state) == variant && VoxelCellState.QuarterTurns(state) == 1, $"{variant} is a whole cube's");
        }
        foreach (uint variant in new uint[] { 2048, 2304, 4095 })
        {
            string? said = null;
            try { VoxelCellState.Encode(0, variant); }
            catch (ArgumentOutOfRangeException refused) { said = refused.Message; }
            Check.That(said?.Contains("slope", StringComparison.Ordinal) == true, $"{variant} is a slope's, and refused: {said}");
        }

        using Room room = new(engine);
        const uint Charred = 5;
        CubeObject roof = room.Things.Place(room.Things.Open(Roof, room.Slots), Vector3.Zero, Quaternion.Identity);
        VoxelBody board = roof.Bodies.Single().Body;
        VoxelBodyCellValue[] Cells() => [.. roof.Bodies.SelectMany(body => engine.VoxelBodies.ReadCells(body.Body).ToArray()).Where(cell => cell.MaterialSlot != 0).OrderBy(cell => cell.State)];
        Check.That(Cells() is { Length: 128 } made && made.All(cell => VoxelCellState.HasSlope(cell.State) && VoxelCellState.Variant(cell.State) == SlopedVariant), "every cube of it has a slope, and a variant");

        engine.VoxelBodies.Edit(new VoxelBodyEditRequest(board, VoxelBodyBrush.Sphere(new(-0.4f, 0.2f, 0), 0.15f, power: -1, scorch: 0)) with { Scorches = new[] { new VoxelBodyScorch(Wood, Charred) } });
        VoxelBodyCell size = engine.VoxelBodies.Read(board).Size;
        room.Kept.Take(engine.VoxelBodies.Edit(new(board, Enumerable.Range(0, (int)size.Y).Select(y => new VoxelBodyCellEdit(new(size.X / 2, (uint)y, 0), 0, 0)).ToArray())));
        VoxelBodyCellValue[] left = Cells();
        uint[] kinds = [.. left.Select(cell => cell.State).Distinct()];
        Check.That(roof.Bodies.Count() == 2 && left.Length == 120, $"in two pieces: {left.Length} cubes");
        Check.That(kinds.Length == 2 && kinds.All(VoxelCellState.HasSlope) && kinds.Select(VoxelCellState.Variant).Order().SequenceEqual([SlopedVariant, Charred]), $"charred or not, they have their slope: {string.Join(' ', kinds)}");

        CubeObjectSave[] saved = JsonSerializer.Deserialize<CubeObjectSave[]>(JsonSerializer.Serialize(room.Things.Save(), Json), Json)!;
        room.Things.Remove(roof);
        room.Things.Load(saved);
        roof = room.Things.All.Single();
        Check.That(Cells().SequenceEqual(left), "and after a load");
    }

    private static MaterialRequest Paint(float grey) => new(new Color(grey, grey, grey, 1), default, 0.9f, new Color(1, 1, 1, 1), Vector3.Zero, 0, false);

    /// <summary>What goes over the edge of the world is gone once it is far down, with its hinges, and what lies on the floor stays.</summary>
    private static void Lose(IEngineContext engine)
    {
        using Room room = new(engine);
        const float Bottom = -20;
        room.Kept.Rules = room.Kept.Rules with { LostBelow = Bottom };
        CubeObjectKind table = room.Things.Open(Table, room.Slots), chest = room.Things.Open(Chest, room.Slots);
        CubeObject stays = room.Things.Place(table, Vector3.Zero, Quaternion.Identity);
        // More than an update looks at, at heights that part a chest from its lid.
        CubeObject[] falls = [.. Enumerable.Range(0, 24).Select(at => room.Things.Place(at % 2 == 0 ? chest : table, new(20 + at * 2, at * 0.13f, 0), Quaternion.Identity, loose: true))];
        VoxelBodyReference[] fell = [.. falls.SelectMany(one => one.Bodies).Select(body => (VoxelBodyReference)body.Body)];
        HashSet<VoxelBodyReference> went = [];
        float lowest = 0;
        for (int step = 0; step < 240; step++)
        {
            foreach (VoxelBodyReference body in room.Step(1)) Check.That(went.Add(body), "each goes once");
            foreach (LooseVoxelBody body in room.Kept.Bodies) lowest = MathF.Min(lowest, engine.VoxelBodies.Read(body.Body).Transform.Translation.Y);
        }
        Check.That(went.SetEquals(fell) && fell.All(body => !engine.VoxelBodies.Read(body).State.Present), $"{went.Count} of {fell.Length} are gone");
        Check.That(lowest is < Bottom and > 1.5f * Bottom, $"soon after they are below it: {lowest}");
        Check.That(room.Kept.Bodies.Single() == stays.Bodies.Single(), "and what stands on the floor stays");
        Check.That(falls.All(one => !one.Bodies.Any()) && room.Things.Save().Skip(1).All(save => save.Bodies is []), "a save knows that they are gone");
    }

    private static readonly JsonSerializerOptions Json = new() { IncludeFields = true };

    /// <summary>A top on four legs, each glued on.</summary>
    private static byte[] TableFile() => File("table", Cell, "floor", [Look(0, 0), Look(0, 1), Look(0, 2), Look(0, 3), Look(0, 4)], [Glued, Glued, Glued, Glued], "",
        Body("", new(24, 17, 24), new(-12, 0, -12), (x, y, z) =>
        {
            if (y >= 15) return 1;
            int leg = (x < 3 ? 0 : x >= 21 ? 1 : 4) + (z < 3 ? 0 : z >= 21 ? 2 : 4);
            return leg < 4 ? 2 + leg : 0;
        }));

    /// <summary>A box with a lid that turns on its north rim.</summary>
    private static byte[] ChestFile() => File("chest", Cell, "floor", [Look(0, 0)], [], "",
        Body("", new(16, 10, 10), new(-8, 0, -5), (x, y, z) => y == 0 || x is 0 or 15 || z is 0 or 9 ? 1 : 0),
        Body("lid", new(16, 2, 10), new(-8, 10, -5), (_, _, _) => 1, ""","hinge":{"on":0,"pivot":[0,10,-5],"axis":[1,0,0],"from":-100,"to":0,"drag":0.1}"""));

    /// <summary>An arm with a globe on it, held at its back.</summary>
    private static byte[] LampFile() => File("lamp", FineCell, "wall", ["""{"surface":0,"held":true}""", Look(0, 0), Look(1, 0), Look(2, 0)], [],
        ""","lamps":[{"name":"globe","body":0,"at":[0,0,12],"color":[1,0.8,0.5],"candela":40,"reach":8,"looks":[3],"spent":[[3,4]]}]""",
        Body("", new(8, 8, 16), new(-4, -4, 0), (x, y, z) => z == 0 ? 1 : z < 8 ? x is > 1 and < 6 && y is > 1 and < 6 ? 2 : 0 : 3));

    private static byte[] CrateFile() => File("crate", Cell, "floor", [Look(0, 0)], [], "",
        Body("", new(12, 12, 12), new(-6, 0, -6), (x, y, z) => x is 0 or 11 || y is 0 or 11 || z is 0 or 11 ? 1 : 0));

    /// <summary>A board with a picture on its south, of wood that has a variant.</summary>
    private static byte[] SignFile() => File("sign", Cell, "floor", ["""{"surface":0,"state":16384,"plain":3}"""], [],
        ""","pictures":[{"name":"board","shows":"inn","side":"south","from":[-8,0,0],"to":[8,8,1],"looks":[1]}]""",
        Body("", new(16, 8, 1), new(-8, 0, 0), (_, _, _) => 1));

    private const uint SlopedVariant = 3;

    /// <summary>A board whose cubes look south and up: variant 3 of those with the fourth of the slopes.</summary>
    private static byte[] RoofFile() => File("roof", Cell, "floor", [$$"""{"surface":0,"state":{{(2048 + 64 * 4 + SlopedVariant) << 2}}}"""], [], "",
        Body("", new(16, 8, 1), new(-8, 0, 0), (_, _, _) => 1));

    /// <summary>A bar of 3.2 m that is held at both of its ends.</summary>
    private static byte[] RailFile() => File("rail", Cell, "wall", ["""{"surface":0,"held":true}""", Look(0, 0)], [], "",
        Body("", new(64, 4, 2), new(-32, -2, 0), (x, _, z) => z == 0 && x is < 4 or >= 60 ? 1 : 2));

    private static string Look(int surface, int part) => $$"""{"surface":{{surface}},"part":{{part}}}""";

    private static string Body(string part, (int X, int Y, int Z) size, (int, int, int) corner, Func<int, int, int, int> look, string hinge = "")
    {
        List<string> runs = [];
        for (int z = 0; z < size.Z; z++)
            for (int y = 0; y < size.Y; y++)
                for (int x = 0; x < size.X; x++) runs.Add($"[1,{look(x, y, z)}]");
        return $$"""{"part":"{{part}}","size":[{{size.X}},{{size.Y}},{{size.Z}}],"corner":[{{corner.Item1}},{{corner.Item2}},{{corner.Item3}}],"runs":[{{string.Join(',', runs)}}]{{hinge}}}""";
    }

    private static byte[] File(string id, float cell, string stands, string[] looks, float[] glues, string lamps, params string[] bodies) => Encoding.UTF8.GetBytes(
        FormattableString.Invariant($$"""{"id":"{{id}}","cellSize":{{cell}},"stands":"{{stands}}","surfaces":["wood","glass","soot"],"looks":[""") + string.Join(',', looks)
        + "],\"glues\":[" + string.Join(',', glues.Select(glue => FormattableString.Invariant($"{glue}"))) + "],\"bodies\":[" + string.Join(',', bodies) + "]" + lamps + "}");

    /// <summary>A stone floor with a wall to the north, and the things in it.</summary>
    private sealed class Room : IDisposable
    {
        private readonly IEngineContext _engine;
        private readonly SpatialSession _session;
        private readonly DynamicsWorld _world;

        public Room(IEngineContext engine)
        {
            _engine = engine;
            _session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
            List<VoxelEdit> stone = [];
            for (int x = -10; x < 10; x++)
            {
                for (int z = -10; z < 12; z++) stone.Add(new(VoxelEditKind.Set, new(x, -1, z), Stone));
                for (int y = 0; y < 4; y++) stone.Add(new(VoxelEditKind.Set, new(x, y, -10), Stone));
            }
            engine.Voxel.ApplyEdits(new(_session, stone.ToArray()));
            _world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
            engine.Dynamics.BindWorldCollision(new(_world, _session));
            MatterTable matters = new() { [Stone] = Matters.Stone, [Wood] = Matters.Boards(Wood), [Glass] = Matters.Glass, [Soot] = Matters.Glass };
            Kept = new(engine, _session, _world) { Rules = new() { Weights = matters.Weights, Knocks = matters.Knocks } };
            Things = new(engine, _session, _world, Kept);
        }

        public VoxelUpkeep Kept { get; }
        public CubeObjects Things { get; }

        public uint Slots(string surface) => surface switch { "wood" => Wood, "glass" => Glass, "soot" => Soot, _ => throw new ArgumentException(surface) };

        public uint Cells(LooseVoxelBody of) => _engine.VoxelBodies.Read(of.Body).State.SolidCount;

        public DynamicsReadout Read(CubeObject of) => _engine.Dynamics.Read(new DynamicsReadRequest(of.Bodies.First().Moving));

        /// <summary>Puts a body into the world, asleep.</summary>
        public DynamicsBody Bind(VoxelBody body) =>
            _engine.VoxelBodies.Bind(new VoxelBodyBindRequest(body, _world, Kept.Rules.Body with { Sleeping = true }) with { Weights = Kept.Rules.Weights });

        /// <summary>Has a body go at a speed, and spin.</summary>
        public void Throw(LooseVoxelBody body, Vector3 speed) => _engine.VoxelBodies.SetProperties(new(body.Body, Kept.Rules.Body with { LinearVelocity = speed, AngularVelocity = new(1, 2, 0.5f) }));

        public void Strike(Vector3 from, Vector3 impulse, float energy) =>
            Kept.Strike(_engine.Dynamics.CastRay(new(_world, from, Vector3.Normalize(impulse), 5)), impulse, energy);

        /// <summary>Gives the bodies that went.</summary>
        public IReadOnlyList<VoxelBodyReference> Step(int steps)
        {
            List<VoxelBodyReference> went = [];
            for (int step = 0; step < steps; step++)
            {
                went.AddRange(Kept.Follow().Went);
                Things.Follow();
                _engine.Dynamics.Step(new(_world, StepSeconds, 1, default));
            }
            return went;
        }

        public void LayGrid(ulong grid) =>
            _engine.Spatial.ReplaceCollisionNavigation(new(_session, new(-9, -1, -9), new(9, 3, 11), _engine.Spatial.DefaultCollisionNavigationConfig() with
            {
                GridId = grid, CellSize = 1, DiagonalNeighbors = false,
            }, false));

        /// <summary>How many cells a path has from one place on the floor to another; 0 if there is none.</summary>
        public int Path(ulong grid, Vector3 from, Vector3 to) => _engine.Spatial.RequestNavigationPath(new(_session, Cell(from), Cell(to), 10_000, grid)).Path.Length;

        private static PlanarNavCell Cell(Vector3 at) => new((long)MathF.Floor(at.X), (long)MathF.Floor(at.Y), (long)MathF.Floor(at.Z));

        /// <summary>Someone walks for so many steps, from where their feet are, and tells how far they came.</summary>
        public float Walk(Vector3 feet, Vector2 way, int steps)
        {
            CharacterControllerConfig config = _engine.Spatial.DefaultCharacterControllerConfig();
            Vector3 from = feet + Vector3.UnitY * (config.Shape.StandingHeight / 2 + config.Shape.ContactSkin), at = from;
            CharacterMotion motion = new CharacterMotion() with { FallOriginY = at.Y, PeakY = at.Y };
            DynamicsAnchorReaction[] reactions = [default];
            for (int step = 1; step <= steps; step++)
            {
                Kept.Follow();
                Things.Follow();
                _engine.Dynamics.StepWithReactions(new(_world, StepSeconds, 1, default, reactions));
                CharacterControllerCommand command = new(way, 0, false, false, false, Vector3.Zero, Vector3.Zero, StepSeconds, (ulong)step);
                CharacterStepReceipt receipt = _engine.Spatial.ProposeCharacterStep(new CharacterStepRequest(_session, at, motion, default, default, default, config, command)
                    with { Dynamics = CharacterDynamics.In(_world) });
                (at, motion) = (receipt.Transform.Translation, receipt.Motion);
                reactions[0] = receipt.BodyTouch.Reaction;
            }
            return Vector3.Distance(from, at);
        }

        public void Dispose()
        {
            Things.Dispose();
            Kept.Dispose();
            _world.Dispose();
            _session.Dispose();
        }
    }
}
