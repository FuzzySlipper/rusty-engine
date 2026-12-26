using System;
using System.Collections.Generic;
using System.Linq;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>A kind of cube object, a chair say, as its file has it. <see cref="CubeObjects.Open"/> gives one.</summary>
public sealed class CubeObjectKind : IDisposable
{
    internal CubeObjectKind(IEngineContext engine, VoxelBodyModel model, Func<string, uint> slots)
    {
        Model = model;
        engine.VoxelBodies.SetModelSlots(new(model, engine.VoxelBodies.ReadModel(model).Surfaces.ToArray().Select(surface => slots(surface.Name)).ToArray()));
        VoxelBodyModelResult read = engine.VoxelBodies.ReadModel(model);
        (Name, CellSize, Stands) = (read.Id, (float)read.CellSize, read.Stands);
        (Parts, Lamps, LampCells) = (read.Parts.ToArray(), read.Lamps.ToArray(), read.LampCells.ToArray());
        (Pictures, Fits) = (read.Pictures.ToArray(), read.PictureFits.ToArray());
    }

    /// <summary>The model's own name, by which a save knows it.</summary>
    public string Name { get; }

    /// <summary>Metres across one of its cubes.</summary>
    public float CellSize { get; }

    /// <summary>What it is put onto.</summary>
    public VoxelBodyModelStands Stands { get; }

    /// <summary>Each part that is a body of its own. The first holds the others.</summary>
    public IReadOnlyList<VoxelBodyModelPart> Parts { get; }

    public IReadOnlyList<VoxelBodyModelLamp> Lamps { get; }

    /// <summary>The places for a picture, such as a label or a screen, and the picture that its author gave each.</summary>
    public IReadOnlyList<VoxelBodyModelPicture> Pictures { get; }

    public VoxelBodyModel Model { get; }

    internal VoxelBodyModelLampCell[] LampCells { get; }

    internal VoxelBodyModelPictureFit[] Fits { get; }

    /// <summary>Closes the file. What was placed of it stays.</summary>
    public void Dispose() => Model.Dispose();
}

/// <summary>A cube object in the world, and whatever is left of it.</summary>
public sealed class CubeObject
{
    internal readonly Dictionary<VoxelBodyReference, Piece> Pieces = [];
    internal readonly Shining?[] Lights;
    internal readonly bool[] Shines;
    internal readonly Dictionary<string, string> Chosen;
    internal PictureLook? Look;

    /// <summary>A body of it: which part it was, and its revisions as it was placed.</summary>
    internal sealed record Piece(LooseVoxelBody Body, uint Part, ulong Material, ulong Occupancy, bool Whole);

    /// <summary>A lamp that is on: the light, as it was last sent, and the piece it is on.</summary>
    internal sealed class Shining(Light light, LightRequest sent, Piece on)
    {
        public Light Light => light;
        public LightRequest Sent { get; set; } = sent;
        public Piece On { get; set; } = on;
    }

    internal CubeObject(CubeObjectKind kind, Vector3 position, Quaternion turn, bool loose, ulong id, IReadOnlyDictionary<string, string>? pictures)
    {
        Chosen = pictures is null ? [] : new(pictures);
        (Kind, Position, Turn, Loose, Id) = (kind, position, turn, loose, id);
        (Lights, Shines) = (new Shining?[kind.Lamps.Count], new bool[kind.Lamps.Count]);
        Array.Fill(Shines, true);
    }

    public CubeObjectKind Kind { get; }

    /// <summary>The product's own number for it.</summary>
    public ulong Id { get; }

    /// <summary>Where it was put.</summary>
    public Vector3 Position { get; }
    public Quaternion Turn { get; }
    public bool Loose { get; }

    /// <summary>The bodies it is in: one for each part, and all that broke off. None once nothing is left.</summary>
    public IEnumerable<LooseVoxelBody> Bodies => Pieces.Values.Select(piece => piece.Body);

    /// <summary>Its pictures that are not those of its model, by the names of their places.</summary>
    public IReadOnlyDictionary<string, string> Pictures => Chosen;

    /// <summary>Whether a lamp of it, by its number in <see cref="CubeObjectKind.Lamps"/>, still shines.</summary>
    public bool IsLit(int lamp) => Shines[lamp];
}

/// <summary>What the objects of a kind that show the same pictures are drawn with, as long as there is one.</summary>
internal sealed class PictureLook(CubeObjectKind kind, string[] shows, VoxelBodyPresentation presentation)
{
    public CubeObjectKind Kind => kind;
    /// <summary>The picture of each of the kind's places.</summary>
    public string[] Shows => shows;
    public VoxelBodyPresentation Presentation => presentation;
    public List<Material> Materials { get; set; } = [];
    public int Objects { get; set; }
}

/// <summary>
/// What a game keeps of a cube object. One that stands as it was put has no <paramref name="Bodies"/>; one that is gone has an
/// empty array of them. All of it is plain data, for the product's own format.
/// </summary>
/// <param name="Pictures">Those that are not its model's, by the names of their places; none if all are.</param>
public sealed record CubeObjectSave(string Kind, ulong Id, Vector3 Position, Quaternion Turn, bool Loose, CubeBodySave[]? Bodies, bool[] Lit,
    Dictionary<string, string>? Pictures = null);

/// <summary>A body of a cube object: whole and only elsewhere, or with the <paramref name="Cells"/> that are left of it.</summary>
/// <param name="Asleep">Whether it lay still.</param>
/// <param name="Velocity">How fast its centre of mass went, in metres a second.</param>
/// <param name="Spin">How fast it turned, in radians a second about the world's axes.</param>
/// <param name="Support">The cells that hold it to its wall or ceiling; none if nothing does.</param>
/// <param name="Cells">Pairs of how many cells follow each other and what they are: the slot, and the state in the upper half. None for
/// a whole part that all of its support holds, or nothing.</param>
public sealed record CubeBodySave(uint Part, Vector3 Position, Quaternion Turn, bool Asleep, Vector3 Velocity, Vector3 Spin, VoxelBodyRegion[] Support,
    VoxelBodyCell Size, VoxelAddress Origin, uint[]? Cells);

/// <summary>
/// Furniture and other things of small cubes, from files of the Voxel Lab that <c>rusty asset cube-objects</c> packed. Each is a
/// voxel body that <see cref="VoxelUpkeep"/> keeps with the others, so that it is shot, burnt, blown up, soaked and pushed as they
/// are. As long as nothing has touched them, all of a kind share their cells, their mesh and their shape, and lie asleep: a
/// hundred chairs cost little more than one.
/// <code>
/// furniture = new CubeObjects(engine, session, world, kept);
/// CubeObjectKind chair = furniture.Open("objects/chair.cubeobject", surface => slots[surface]);
/// CubeObject seat = furniture.Place(chair, new(2, 0, 3), Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.6f));
/// ...
/// kept.Follow();
/// furniture.Follow();
/// </code>
/// Call <see cref="Follow"/> once an update, after the upkeep's. What it leaves to the product is what the objects mean.
/// </summary>
public sealed class CubeObjects : IDisposable
{
    /// <summary>Its joints and lights are numbered from here, out of the way of a product that counts its own from 1.</summary>
    private const ulong FirstNumber = 1UL << 48;

    /// <summary>What is so near the axis of a hinge holds it, in cubes.</summary>
    private const float HingeReach = 1.6f;

    /// <summary>Metres and radians within which a thing stands where it was put.</summary>
    private const float Stays = 0.002f;

    private readonly IEngineContext _engine;
    private readonly SpatialSession _session;
    private readonly DynamicsWorld _world;
    private readonly VoxelUpkeep _kept;
    private readonly Dictionary<string, CubeObjectKind> _kinds = [];
    private readonly List<CubeObject> _all = [];
    private readonly Dictionary<VoxelBodyReference, CubeObject> _of = [];
    /// <summary>Those that something changed since the last call of <see cref="Follow"/>.</summary>
    private readonly HashSet<CubeObject> _altered = [];
    private readonly HashSet<CubeObject> _lamps = [];
    private readonly Dictionary<(CubeObject, uint), (VoxelBodyReference, VoxelBodyReference)> _hinged = [];
    private readonly Dictionary<(CubeObject, uint), ulong> _joints = [];
    private readonly HashSet<VoxelBodyReference> _held = [];
    private readonly List<VoxelBodySceneRegion> _changed = [];
    private readonly List<PictureLook> _looks = [];
    private VoxelBodyPresentationCreateRequest _look;
    private Func<string, MaterialRequest>? _pictures;
    private ulong _lastLight = FirstNumber, _lastJoint = FirstNumber;

    public CubeObjects(IEngineContext engine, SpatialSession session, DynamicsWorld world, VoxelUpkeep kept)
    {
        (_engine, _session, _world, _kept) = (engine, session, world, kept);
        _kept.Parted += Part;
        _kept.Altered += Alter;
        _kept.Rebuilt += _changed.Add;
    }

    /// <summary>Whether its lamps cast shadows.</summary>
    public bool ShadowsOfLamps { get; set; }

    /// <summary>Whether what is placed from now on is in the upkeep's fire, if that has one.</summary>
    public bool Burns { get; set; } = true;

    public IReadOnlyList<CubeObject> All => _all;

    /// <summary>The object a body is of, or came off: what a ray met, say.</summary>
    public CubeObject? Find(VoxelBodyReference body) => _of.GetValueOrDefault(body);

    /// <summary>
    /// Opens a file of the product's content. <paramref name="slots"/> says which material slot each surface of the model has in
    /// this game, by the name its author gave it; 0 leaves it out.
    /// </summary>
    public CubeObjectKind Open(string path, Func<string, uint> slots)
    {
        CubeObjectKind kind = new(_engine, _engine.VoxelBodies.OpenModel(new(path)), slots);
        return _kinds[kind.Name] = kind;
    }

    /// <summary>
    /// Has the models with places for pictures show them, those there are too. <paramref name="look"/> is what all bodies are drawn
    /// with, as <see cref="VoxelUpkeep.Drawn"/> was made with. <paramref name="pictures"/> gives the material of a picture by its
    /// name: its texture, opened with <see cref="TextureWrap.Clamp"/>, how rough it is, and what of it glows. The Engine lays it
    /// over its place. Call it again when the look or a picture is another.
    /// </summary>
    public void SetPictures(VoxelBodyPresentationCreateRequest look, Func<string, MaterialRequest> pictures)
    {
        (_look, _pictures) = (look, pictures);
        foreach (PictureLook shown in _looks)
        {
            List<Material> before = shown.Materials;
            shown.Materials = [];
            _engine.VoxelBodies.UpdatePresentation(new(shown.Presentation, With(shown.Kind, shown.Shows, shown.Materials)));
            foreach (Material material in before) material.Dispose();
        }
        foreach (CubeObject placed in _all)
            if (placed.Look is null) Show(placed);
    }

    /// <summary>
    /// Has one object show the picture <paramref name="name"/> at a <paramref name="place"/> of its model, or its model's own again
    /// if there is no name. All with the same pictures are drawn as one kind; those with others share its cubes and shape with it, and
    /// have a mesh of their own.
    /// </summary>
    public void SetPicture(CubeObject placed, string place, string? name)
    {
        bool changed = name is null ? placed.Chosen.Remove(place) : placed.Chosen.GetValueOrDefault(place) != name;
        if (!changed) return;
        if (name is not null) placed.Chosen[place] = name;
        Show(placed);
    }

    /// <summary>
    /// Puts one there: its foot, or what it hangs by, at <paramref name="position"/>. It lies asleep until something touches it.
    /// With <paramref name="loose"/> it falls from there, and what is made to hang on a wall is held by none.
    /// <paramref name="pictures"/> has the names of those that it shows in place of its model's, by the names of their places.
    /// </summary>
    public CubeObject Place(CubeObjectKind kind, Vector3 position, Quaternion turn, bool loose = false, ulong id = 0,
        IReadOnlyDictionary<string, string>? pictures = null)
    {
        CubeObject placed = new(kind, position, turn, loose, id, pictures);
        _all.Add(placed);
        Transform at = new(position, turn, Vector3.One);
        for (uint part = 0; part < kind.Parts.Count; part++)
            Keep(placed, part, _engine.VoxelBodies.Place(new(kind.Model, part, at, loose)), asleep: !loose, whole: true);
        Finish(placed);
        return placed;
    }

    /// <summary>Takes one away with all that is left of it.</summary>
    public void Remove(CubeObject placed)
    {
        foreach (CubeObject.Piece piece in placed.Pieces.Values.ToArray())
        {
            Forget(placed, piece.Body.Body);
            _kept.Release(piece.Body.Body)?.Body.Dispose();
        }
        foreach (CubeObject.Shining? lamp in placed.Lights) lamp?.Light.Dispose();
        Leave(placed);
        for (uint part = 0; part < placed.Kind.Parts.Count; part++)
        {
            _hinged.Remove((placed, part));
            _joints.Remove((placed, part));
        }
        _lamps.Remove(placed);
        _altered.Remove(placed);
        _all.Remove(placed);
    }

    /// <summary>
    /// Has the lamps go where their bodies go, puts those out that are broken, lets doors off hinges that are gone, and drops
    /// what hung on a wall that is no longer there.
    /// </summary>
    public void Follow()
    {
        if (_changed.Count > 0) LoseHold();
        foreach (CubeObject altered in _altered)
        {
            Hang(altered);
            for (int lamp = 0; lamp < altered.Lights.Length; lamp++)
            {
                if (altered.Lights[lamp] is not { } on) continue;
                if (LampOf(altered, lamp) is { } piece) on.On = piece;
                else PutOut(altered, lamp);
            }
        }
        _altered.Clear();
        foreach (CubeObject lit in _lamps)
            for (int lamp = 0; lamp < lit.Lights.Length; lamp++)
            {
                if (lit.Lights[lamp] is not { } on) continue;
                LightRequest now = Lamp(lit, lamp, on.On, on.Sent.LogicalId);
                if (now == on.Sent) continue;
                _engine.Graphics.UpdateLight(new(on.Light, now));
                on.Sent = now;
            }
    }

    /// <summary>What to keep of all that was placed and not removed, in that order, once they have followed what happened to them.</summary>
    public CubeObjectSave[] Save()
    {
        Follow();
        return [.. _all.Select(Save)];
    }

    /// <summary>Puts back what <see cref="Save()"/> gave. The kinds are open already.</summary>
    public void Load(IEnumerable<CubeObjectSave> saves)
    {
        foreach (CubeObjectSave save in saves)
        {
            CubeObjectKind kind = _kinds[save.Kind];
            if (save.Bodies is null)
            {
                Place(kind, save.Position, save.Turn, save.Loose, save.Id, save.Pictures);
                continue;
            }
            CubeObject placed = new(kind, save.Position, save.Turn, save.Loose, save.Id, save.Pictures);
            _all.Add(placed);
            save.Lit.CopyTo(placed.Shines, 0);
            foreach (CubeBodySave body in save.Bodies)
            {
                Transform at = new(body.Position, body.Turn, Vector3.One);
                VoxelBody made;
                if (body.Cells is null)
                {
                    made = _engine.VoxelBodies.Place(new(kind.Model, body.Part, at, body.Support.Length == 0));
                    _engine.VoxelBodies.SetPose(new(made, at));
                }
                else made = _engine.VoxelBodies.Restore(new(kind.Model, body.Part, body.Size, body.Origin, at, Unpack(body.Cells), body.Support));
                Keep(placed, body.Part, made, body.Asleep, body.Cells is null, body.Velocity, body.Spin);
            }
            Finish(placed);
        }
    }

    /// <summary>Takes away all that was placed, and closes the files.</summary>
    public void Dispose()
    {
        foreach (CubeObject placed in _all.ToArray()) Remove(placed);
        foreach (CubeObjectKind kind in _kinds.Values) kind.Dispose();
        _kinds.Clear();
        _kept.Parted -= Part;
        _kept.Altered -= Alter;
        _kept.Rebuilt -= _changed.Add;
    }

    private void Keep(CubeObject placed, uint part, VoxelBody body, bool asleep, bool whole, Vector3 velocity = default, Vector3 spin = default)
    {
        VoxelUpkeepRules rules = _kept.Rules;
        VoxelBodyProperties moves = rules.Body with { Sleeping = asleep, LinearVelocity = velocity, AngularVelocity = spin };
        DynamicsBody moving = _engine.VoxelBodies.Bind(new VoxelBodyBindRequest(body, _world, moves) with { Weights = rules.Weights });
        Add(placed, part, _kept.Keep(body, moving, Burns), whole);
    }

    private void Add(CubeObject placed, uint part, LooseVoxelBody body, bool whole)
    {
        VoxelBodyState state = _engine.VoxelBodies.Read(body.Body).State;
        placed.Pieces[body.Body] = new(body, part, state.MaterialRevision, state.OccupancyRevision, whole);
        _of[body.Body] = placed;
        if (state.SupportCount > 0) _held.Add(body.Body);
    }

    private void Forget(CubeObject placed, VoxelBodyReference body)
    {
        placed.Pieces.Remove(body);
        _of.Remove(body);
        _held.Remove(body);
    }

    /// <summary>Hangs its doors, puts up its pictures and lights its lamps once its bodies are there.</summary>
    private void Finish(CubeObject placed)
    {
        Hang(placed);
        Show(placed);
        for (int lamp = 0; lamp < placed.Lights.Length; lamp++)
        {
            if (!placed.Shines[lamp] || LampOf(placed, lamp) is not { } on) continue;
            LightRequest light = Lamp(placed, lamp, on, _lastLight++);
            placed.Lights[lamp] = new(_engine.Graphics.CreateLight(light), light, on);
            _lamps.Add(placed);
        }
    }

    /// <summary>Draws one with the pictures it has. What breaks off it goes on being drawn with them.</summary>
    private void Show(CubeObject placed)
    {
        if (_pictures is null || placed.Kind.Fits.Length == 0) return;
        string[] shows = [.. placed.Kind.Pictures.Select(place => placed.Chosen.GetValueOrDefault(place.Name, place.Shows))];
        PictureLook? look = _looks.Find(look => look.Kind == placed.Kind && look.Shows.SequenceEqual(shows));
        if (look is null)
        {
            List<Material> materials = [];
            look = new(placed.Kind, shows, _engine.VoxelBodies.CreatePresentation(With(placed.Kind, shows, materials))) { Materials = materials };
            _looks.Add(look);
        }
        look.Objects++;
        foreach (VoxelBodyReference body in placed.Pieces.Keys) _engine.VoxelBodies.Show(new(look.Presentation, body));
        Leave(placed);
        placed.Look = look;
    }

    /// <summary>Takes one out of the look it had, which goes with the last one in it.</summary>
    private void Leave(CubeObject placed)
    {
        if (placed.Look is not { } look) return;
        placed.Look = null;
        if (--look.Objects > 0) return;
        _looks.Remove(look);
        look.Presentation.Dispose();
        foreach (Material material in look.Materials) material.Dispose();
    }

    /// <summary>The game's look with a material for each side of a cube that shows one of the pictures.</summary>
    private VoxelBodyPresentationCreateRequest With(CubeObjectKind kind, string[] shows, List<Material> materials)
    {
        VoxelSceneFaceMaterialBinding[] own = _look.FaceMaterials.ToArray();
        List<VoxelSceneFaceMaterialBinding> faces = [.. own];
        Dictionary<(uint, Vector2, Vector2), Material> made = [];
        foreach (VoxelBodyModelPictureFit fit in kind.Fits)
        {
            (uint, Vector2, Vector2) laid = (fit.Picture, fit.TextureScale, fit.TextureOffset);
            if (!made.TryGetValue(laid, out Material? material))
            {
                MaterialRequest picture = _pictures!(shows[fit.Picture]) with { TextureScale = fit.TextureScale, TextureOffset = fit.TextureOffset };
                materials.Add(made[laid] = material = _engine.Graphics.CreateMaterial(picture));
            }
            faces.Add(new(fit.Variant, fit.MaterialSlot, fit.Face, material));
        }
        // The other sides of those cubes are as the game has them.
        foreach ((uint slot, uint plain, uint variant) in kind.Fits.Select(fit => (fit.MaterialSlot, fit.PlainVariant, fit.Variant)).Distinct())
            foreach (VoxelSceneFaceMaterialBinding side in own)
                if (plain > 0 && side.MaterialSlot == slot && side.Variant == plain
                    && !Array.Exists(kind.Fits, fit => fit.MaterialSlot == slot && fit.Variant == variant && fit.Face == side.Face))
                    faces.Add(side with { Variant = variant });
        return _look with { FaceMaterials = faces.ToArray() };
    }

    private void Part(VoxelBodyReference from, LooseVoxelBody piece)
    {
        if (_of.TryGetValue(from, out CubeObject? placed)) Add(placed, placed.Pieces[from].Part, piece, whole: false);
    }

    private void Alter(VoxelBodyReference body, bool present)
    {
        if (!_of.TryGetValue(body, out CubeObject? placed)) return;
        _altered.Add(placed);
        if (!present) Forget(placed, body);
    }

    /// <summary>Lets go of what a wall, a ceiling or a floor no longer holds.</summary>
    private void LoseHold()
    {
        if (_held.Count > 0)
        {
            VoxelBodyReference[] held = [.. _held];
            foreach (VoxelBodyReference let in _engine.VoxelBodies.LetGo(new(_session, held, _changed.ToArray())).Span) _held.Remove(let);
        }
        _changed.Clear();
    }

    /// <summary>
    /// Joins each hinged part to what it hangs on by the pieces of both that have cubes at the hinge, or lets it go if there are
    /// none.
    /// </summary>
    private void Hang(CubeObject placed)
    {
        for (uint part = 0; part < placed.Kind.Parts.Count; part++)
        {
            VoxelBodyModelPart hung = placed.Kind.Parts[(int)part];
            if (!hung.Hinged) continue;
            CubeObject.Piece? on = AtHinge(placed, hung.HingePart, hung), door = AtHinge(placed, part, hung);
            (CubeObject, uint) hinge = (placed, part);
            bool was = _hinged.TryGetValue(hinge, out (VoxelBodyReference, VoxelBodyReference) now);
            if (on is null || door is null)
            {
                if (was) _hinged.Remove(hinge);
                if (was && _engine.VoxelBodies.Read(now.Item2).State.Present) _engine.Dynamics.RemoveJoint(new(_world, Joint(placed, part)));
                continue;
            }
            (VoxelBodyReference, VoxelBodyReference) then = (on.Body.Body, door.Body.Body);
            if (was && now == then) continue;
            _hinged[hinge] = then;
            Quaternion turn = Along(hung.HingeAxis);
            _engine.Dynamics.SetJoint(new(_world, Joint(placed, part), on.Body.Moving, door.Body.Moving,
                Within(placed, on, hung.HingePivot), turn, Within(placed, door, hung.HingePivot), turn,
                new(DynamicsJointKind.Hinge, hung.HingeMin, hung.HingeMax, 0, hung.HingeDrag), false));
        }
    }

    private ulong Joint(CubeObject placed, uint part)
    {
        if (!_joints.TryGetValue((placed, part), out ulong joint)) _joints[(placed, part)] = joint = _lastJoint++;
        return joint;
    }

    /// <summary>The piece of a part with the most cubes along a hinge.</summary>
    private CubeObject.Piece? AtHinge(CubeObject placed, uint part, VoxelBodyModelPart hung)
    {
        CubeObject.Piece[] pieces = [.. placed.Pieces.Values.Where(piece => piece.Part == part)];
        if (pieces is [{ Whole: true } only] && !IsAltered(only)) return only;
        float cell = placed.Kind.CellSize, reach = HingeReach * cell;
        CubeObject.Piece? holds = null;
        int most = 0;
        foreach (CubeObject.Piece piece in pieces)
        {
            Vector3 pivot = Within(placed, piece, hung.HingePivot);
            int count = 0;
            foreach ((Vector3 middle, _) in Cells(piece, cell))
            {
                Vector3 away = middle - pivot;
                if ((away - hung.HingeAxis * Vector3.Dot(away, hung.HingeAxis)).LengthSquared() < reach * reach) count++;
            }
            if (count > most) (most, holds) = (count, piece);
        }
        return holds;
    }

    private bool IsAltered(CubeObject.Piece piece)
    {
        VoxelBodyState state = _engine.VoxelBodies.Read(piece.Body.Body).State;
        return state.OccupancyRevision != piece.Occupancy || state.MaterialRevision != piece.Material;
    }

    /// <summary>The solid cells of a body, by where their middles are in its frame.</summary>
    private IEnumerable<(Vector3 Middle, VoxelBodyCellValue Value)> Cells(CubeObject.Piece piece, float cell)
    {
        VoxelBodyCell size = _engine.VoxelBodies.Read(piece.Body.Body).Size;
        VoxelBodyCellValue[] cells = _engine.VoxelBodies.ReadCells(piece.Body.Body).ToArray();
        for (uint at = 0; at < cells.Length; at++)
            if (cells[at].MaterialSlot != 0)
                yield return (new Vector3(at % size.X + 0.5f, at / size.X % size.Y + 0.5f, at / (size.X * size.Y) + 0.5f) * cell, cells[at]);
    }

    /// <summary>Where a place of the object, as it was drawn, is in the frame of one of its bodies.</summary>
    private Vector3 Within(CubeObject placed, CubeObject.Piece piece, Vector3 place)
    {
        VoxelAddress origin = _engine.VoxelBodies.Read(piece.Body.Body).TextureOrigin;
        return place - new Vector3(origin.X, origin.Y, origin.Z) * placed.Kind.CellSize;
    }

    /// <summary>The turn that takes the x axis to <paramref name="axis"/>.</summary>
    private static Quaternion Along(Vector3 axis)
    {
        Vector3 about = Vector3.Cross(Vector3.UnitX, axis);
        return about.LengthSquared() < 1e-8f
            ? axis.X > 0 ? Quaternion.Identity : Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI)
            : Quaternion.CreateFromAxisAngle(Vector3.Normalize(about), MathF.Acos(Math.Clamp(axis.X, -1, 1)));
    }

    /// <summary>The piece a lamp shines from, which has at least half of the lamp's cubes; none for one that is broken.</summary>
    private CubeObject.Piece? LampOf(CubeObject placed, int lamp)
    {
        VoxelBodyModelLamp drawn = placed.Kind.Lamps[lamp];
        CubeObject.Piece[] pieces = [.. placed.Pieces.Values.Where(piece => piece.Part == drawn.Part)];
        if (pieces is [{ Whole: true } only] && !IsAltered(only)) return only;
        HashSet<VoxelBodyCellValue> shine = [.. placed.Kind.LampCells.Where(cell => cell.Lamp == lamp).Select(cell => cell.Shines)];
        return pieces.FirstOrDefault(piece => Cells(piece, placed.Kind.CellSize).Count(cell => shine.Contains(cell.Value)) * 2 >= drawn.CellCount);
    }

    private void PutOut(CubeObject placed, int lamp)
    {
        placed.Shines[lamp] = false;
        placed.Lights[lamp]?.Light.Dispose();
        placed.Lights[lamp] = null;
        if (Array.TrueForAll(placed.Lights, light => light is null)) _lamps.Remove(placed);
        Dictionary<VoxelBodyCellValue, VoxelBodyCellValue> spent = [];
        foreach (VoxelBodyModelLampCell cell in placed.Kind.LampCells)
            if (cell.Lamp == lamp && cell.Shines != cell.Spent) spent[cell.Shines] = cell.Spent;
        if (spent.Count == 0) return;
        foreach (CubeObject.Piece piece in placed.Pieces.Values.Where(piece => piece.Part == placed.Kind.Lamps[lamp].Part))
        {
            VoxelBodyCell size = _engine.VoxelBodies.Read(piece.Body.Body).Size;
            VoxelBodyCellValue[] cells = _engine.VoxelBodies.ReadCells(piece.Body.Body).ToArray();
            List<VoxelBodyCellEdit> edits = [];
            for (uint at = 0; at < cells.Length; at++)
                if (spent.TryGetValue(cells[at], out VoxelBodyCellValue dark))
                    edits.Add(new(new(at % size.X, at / size.X % size.Y, at / (size.X * size.Y)), dark.MaterialSlot, dark.State));
            if (edits.Count > 0) _engine.VoxelBodies.Edit(new VoxelBodyEditRequest(piece.Body.Body, edits.ToArray()) with { Split = false });
        }
    }

    private LightRequest Lamp(CubeObject placed, int lamp, CubeObject.Piece on, ulong number)
    {
        VoxelBodyModelLamp drawn = placed.Kind.Lamps[lamp];
        Transform stands = _engine.VoxelBodies.Read(on.Body.Body).Transform;
        Vector3 at = stands.Translation + Vector3.Transform(Within(placed, on, drawn.Position), stands.Rotation), aim = Vector3.Transform(drawn.Aim, stands.Rotation);
        return new(number, false, 0, new(drawn.Aimed ? LightKind.Spot : LightKind.Point, drawn.Color, drawn.Candela, true, at,
            drawn.Aimed ? aim : -Vector3.UnitY, true, drawn.Reach, 2, drawn.Aimed ? drawn.Angle / 2 : 0, drawn.Aimed ? 0.4f : 0,
            ShadowsOfLamps ? LightShadowIntent.Requested : LightShadowIntent.Disabled));
    }

    private CubeObjectSave Save(CubeObject placed)
    {
        // What is put there anew lies still, by all that holds it. All else is told in full.
        bool stands = !placed.Loose && placed.Pieces.Count == placed.Kind.Parts.Count;
        List<CubeBodySave> bodies = [];
        foreach (CubeObject.Piece piece in placed.Pieces.Values)
        {
            VoxelBodyReadout read = _engine.VoxelBodies.Read(piece.Body.Body);
            DynamicsReadout moves = _engine.Dynamics.Read(new DynamicsReadRequest(piece.Body.Moving));
            VoxelBodyModelPart part = placed.Kind.Parts[(int)piece.Part];
            // A wall may have gone from behind some of the cells that held it.
            uint held = read.State.SupportCount;
            bool whole = piece.Whole && read.State.OccupancyRevision == piece.Occupancy && read.State.MaterialRevision == piece.Material
                && (held == 0 || held == part.SupportCount);
            Vector3 put = placed.Position + Vector3.Transform(part.Corner, placed.Turn);
            stands = stands && whole && held == part.SupportCount && moves.Sleeping && Vector3.Distance(put, read.Transform.Translation) < Stays
                && MathF.Abs(Quaternion.Dot(Quaternion.Normalize(placed.Turn), read.Transform.Rotation)) > 1 - Stays * Stays;
            bodies.Add(new(piece.Part, read.Transform.Translation, read.Transform.Rotation, moves.Sleeping, moves.LinearVelocity, moves.AngularVelocity,
                _engine.VoxelBodies.ReadSupport(piece.Body.Body).ToArray(), read.Size, read.TextureOrigin, whole ? null : Pack(_engine.VoxelBodies.ReadCells(piece.Body.Body))));
        }
        return new(placed.Kind.Name, placed.Id, placed.Position, placed.Turn, placed.Loose, stands ? null : [.. bodies], [.. placed.Shines],
            placed.Chosen.Count > 0 ? new(placed.Chosen) : null);
    }

    private static uint[] Pack(ReadOnlyMemory<VoxelBodyCellValue> cells)
    {
        List<uint> runs = [];
        foreach (VoxelBodyCellValue cell in cells.Span)
        {
            uint value = cell.MaterialSlot | cell.State << 16;
            if (runs.Count > 0 && runs[^1] == value) runs[^2]++;
            else runs.AddRange([1, value]);
        }
        return [.. runs];
    }

    private static VoxelBodyCellValue[] Unpack(uint[] runs)
    {
        List<VoxelBodyCellValue> cells = [];
        for (int run = 0; run < runs.Length; run += 2)
            for (uint count = 0; count < runs[run]; count++) cells.Add(new(runs[run + 1] & ushort.MaxValue, runs[run + 1] >> 16));
        return [.. cells];
    }
}
