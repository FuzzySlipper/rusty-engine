using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Linq;
using System.Numerics;
using System.Runtime.CompilerServices;

namespace Rusty.Engine;

/// <summary>What holds a session's voxels up, and what becomes of those that nothing holds: change the defaults with <c>with</c>.</summary>
public sealed record VoxelUpkeepRules
{
    /// <summary>Voxels in these regions stand by themselves, and so does what reaches them. With no ground named here or in <see cref="GroundSlots"/>, nothing falls.</summary>
    public ReadOnlyMemory<VoxelBodySceneRegion> Ground { get; init; }

    /// <summary>Materials that stand by themselves, wherever they are.</summary>
    public ReadOnlyMemory<uint> GroundSlots { get; init; }

    internal bool HasGround => !Ground.IsEmpty || !GroundSlots.IsEmpty;

    /// <summary>What neither holds nor falls, such as water or a front that is not to break.</summary>
    public ReadOnlyMemory<VoxelBodySceneRegion> IgnoredRegions { get; init; }
    public ReadOnlyMemory<uint> IgnoredSlots { get; init; }

    /// <summary>A piece of more voxels than this stays up as part of the building, which also ends the search for it. 0 is no limit.</summary>
    public uint MostVoxels { get; init; } = 60_000;

    /// <summary>What comes loose in pieces of fewer voxels than this is gone, from the session and from bodies alike.</summary>
    public uint SmallestBody { get; init; } = 10;

    /// <summary>
    /// Returns these rules with <see cref="MostVoxels"/> and <see cref="SmallestBody"/> derived from
    /// physical cubic-metre volumes for <paramref name="voxelSize"/> (in metres), so fine 3–4 cm
    /// voxels neither leave large detached wall pieces frozen nor spawn pebble swarms.
    /// </summary>
    public VoxelUpkeepRules ScaledForVoxelSize(
        double voxelSize,
        double mostCubicMetres = 15.0,
        double smallestCubicMetres = 0.008)
    {
        if (!double.IsFinite(voxelSize) || voxelSize <= 0)
            throw new ArgumentOutOfRangeException(nameof(voxelSize), "Voxel size must be positive and finite.");
        double cellVolume = voxelSize * voxelSize * voxelSize;
        uint most = mostCubicMetres <= 0
            ? 0u
            : (uint)Math.Clamp(Math.Round(mostCubicMetres / cellVolume), 1.0, uint.MaxValue);
        uint smallest = smallestCubicMetres <= 0
            ? 0u
            : (uint)Math.Clamp(Math.Round(smallestCubicMetres / cellVolume), 1.0, uint.MaxValue);
        return this with { MostVoxels = most, SmallestBody = smallest };
    }

    /// <summary>
    /// Has what goes fly off as the cubes it was, up to so many in a change: what a shot or a dig took, what a blast or the
    /// water broke, what a knock bit off, what cracked or burnt, and crumbs. <c>new(400)</c> is a good deal of it. As it is by default, it is gone.
    /// </summary>
    public VoxelDebris Debris { get; init; }

    /// <summary>How each material flies, bounces and breaks further. <see cref="MatterTable.Debris"/> has them.</summary>
    public ReadOnlyMemory<VoxelDebrisMatter> DebrisMatters { get; init; }

    /// <summary>How what falls slides and bounces, and what it weighs where its material has none of <see cref="Weights"/>.</summary>
    public VoxelBodyProperties Body { get; init; } = new(Density: 500);

    /// <summary>
    /// What each material weighs, so that a wall falls harder than its door and a beam with bricks on it tips to them.
    /// <see cref="MatterTable.Weights"/> has them.
    /// </summary>
    public ReadOnlyMemory<VoxelBodyWeight> Weights { get; init; }

    /// <summary>
    /// What knocks do to the bodies: a vase that falls comes apart in shards, a crate loses a corner, and what is glued comes
    /// off where its glue gives way. <see cref="MatterTable.Knocks"/> has them. With none here no body breaks by itself. What is
    /// only put down, leant on or walked into does not either, nor what <see cref="VoxelUpkeep.Spare"/> names. A material that is
    /// not among them goes with what breaks beside it.
    /// </summary>
    public ReadOnlyMemory<KnockMatter> Knocks { get; init; }

    /// <summary>
    /// The grids of the walking map, by their ids, on which what lies still of the bodies is in the way as a shut door is: each
    /// as the box round it. On none by default.
    /// </summary>
    public ReadOnlyMemory<ulong> Obstructs { get; init; }

    /// <summary>What is no higher than this, in metres, is in nobody's way there.</summary>
    public float StepsOver { get; init; } = 0.3f;

    /// <summary>
    /// A body whose place is below this height, in metres, has fallen out of the world and is gone, within a second or so. Set it
    /// some way under the lowest ground, where nobody sees it go. Without it a piece that goes over an edge falls for ever, and
    /// every step pays for it.
    /// </summary>
    public float LostBelow { get; init; } = -1_000;

    /// <summary>
    /// The product's own say in what comes loose, for a beam that carries only so far or a wall that leans: given the edits
    /// since it was last asked, some of which may still be about to be made, the voxels of each piece that falls once they
    /// are, in any order. The rules above it that say what holds are left out then.
    /// </summary>
    public Func<IReadOnlyList<VoxelEdit>, IEnumerable<ReadOnlyMemory<VoxelAddress>>>? Loosens { get; init; }
}

/// <summary>A voxel body that moves by itself, and its body in the Dynamics world. Disposing the first takes away both.</summary>
public sealed record LooseVoxelBody(VoxelBody Body, DynamicsBody Moving)
{
    /// <summary>The body it came off, which may be gone; the default for one that came of the session or that the product made.</summary>
    public VoxelBodyReference From { get; init; }
}

/// <summary>What <see cref="VoxelUpkeep"/> spent on each part of a change.</summary>
/// <param name="Bodies">Burning and breaking the bodies there were.</param>
/// <param name="Loosen">Finding what hangs on nothing.</param>
/// <param name="Edit">The session's voxels, with their meshes and collision.</param>
/// <param name="Fall">Making bodies of what falls.</param>
/// <param name="Follow">Giving the Dynamics world and the drawn scene what changed.</param>
public readonly record struct VoxelUpkeepTimes(TimeSpan Bodies, TimeSpan Loosen, TimeSpan Edit, TimeSpan Fall, TimeSpan Follow);

/// <summary>What <see cref="VoxelUpkeep"/> did in one call.</summary>
public sealed class VoxelUpkeepResult
{
    internal static readonly VoxelUpkeepResult Nothing = new();

    /// <summary>What the fire told: voxels, bodies, ground, and solids of places.</summary>
    public ReadOnlyMemory<FireChange> Burnt { get; internal init; }

    /// <summary>What the blast and the place's water broke, with how each piece leaves: for splinters and dust.</summary>
    public ReadOnlyMemory<BlastBreak> Broken { get; internal init; }

    /// <summary>The knocks that broke bodies, or came near to, and what <see cref="VoxelUpkeep.Strike"/> dealt since the last call: for dust and a cry.</summary>
    public ReadOnlyMemory<VoxelBodyBlow> Knocked { get; internal init; }

    /// <summary>What of <see cref="Broken"/> gave way under the water, with no bang to hear it by: for <see cref="MatterTable.Crack(IImpactsService, ReadOnlyMemory{BlastBreak})"/>.</summary>
    public ReadOnlyMemory<BlastBreak> Pressed { get; internal init; }

    /// <summary>The solids of the place that burnt through or broke, by their ids. They are out of it now: a door comes back when it is set again.</summary>
    public IReadOnlyList<ulong> Solids { get; internal set; } = [];

    /// <summary>
    /// Every voxel of the session that is another now, for a product that keeps a copy of them: what was edited, the crumbs
    /// that went with it, and what fell, which is a body now.
    /// </summary>
    public ReadOnlyMemory<VoxelEdit> Edits { get; internal set; }

    /// <summary>Whether the session's voxels changed, for what a product makes of them: its ways, a map.</summary>
    public bool Changed { get; internal set; }

    /// <summary>The box in which they did.</summary>
    public VoxelBodySceneRegion Region { get; internal set; }

    /// <summary>The bodies that are new: what fell, and what came off another body.</summary>
    public IReadOnlyList<LooseVoxelBody> Came { get; internal set; } = [];

    /// <summary>The bodies of which nothing is left, and those that fell below <see cref="VoxelUpkeepRules.LostBelow"/>.</summary>
    public IReadOnlyList<VoxelBodyReference> Went { get; internal set; } = [];

    /// <summary>How many voxels went as crumbs.</summary>
    public int Crumbs { get; internal set; }

    /// <summary>How many pieces stayed up only for being larger than <see cref="VoxelUpkeepRules.MostVoxels"/>.</summary>
    public uint TooLarge { get; internal set; }

    public VoxelUpkeepTimes Times { get; internal set; }
}

/// <summary>
/// Keeps a session's voxels, what is drawn of them and what collides with them in step with a fire, with blasts, with the
/// weight of a place's water and with the product's own edits. What burnt or broke goes, what then hangs on nothing falls as a <see cref="VoxelBody"/>, crumbs go with
/// it, and bodies burn, break and fall to pieces in the same way. Call <see cref="Follow"/> once an update, before the
/// Dynamics world's step, and make the product's own changes with <see cref="Edit"/>.
/// <code>
/// house = new VoxelUpkeep(engine, session, world)
/// {
///     Scene = scene, Drawn = debris, Place = place, Fire = fire, Blast = blast,
///     Rules = new() { Ground = new[] { VoxelBodySceneRegion.Below(floor) } },
/// };
/// </code>
/// It keeps the bodies, and disposes them with itself. The rest stays the product's, which may leave out or change any of it.
/// </summary>
public sealed class VoxelUpkeep : IDisposable
{
    private readonly IEngineContext _engine;
    private readonly SpatialSession _session;
    private readonly DynamicsWorld _world;
    private readonly Dictionary<VoxelBodyReference, LooseVoxelBody> _loose = [];
    private readonly List<VoxelEdit> _edits = [];
    /// <summary>Edits that were made, and not yet looked at for what they left loose.</summary>
    private readonly List<VoxelEdit> _made = [];
    /// <summary>Edits for the next update, since something fell in this one. What they leave loose was looked for already.</summary>
    private readonly List<VoxelEdit> _late = [];
    private readonly List<LooseVoxelBody> _came = [];
    private readonly List<VoxelBodyReference> _went = [];
    private readonly List<ReadOnlyMemory<VoxelAddress>> _falls = [], _crumbs = [];
    private readonly HashSet<VoxelAddress> _cut = [];
    /// <summary>How the voxels that go fly off, where that is not as the rest: until their edits are made.</summary>
    private readonly Dictionary<VoxelAddress, VoxelDebrisHit> _hits = [];
    private readonly HashSet<VoxelBodyReference> _spared = [];
    /// <summary>Those whose height is yet to be looked at, before it begins with all of them again.</summary>
    private readonly Queue<VoxelBodyReference> _unseen = [];
    private readonly List<VoxelBodyReference> _lost = [];
    private readonly VoxelObstacles _obstacles;
    private VoxelUpkeepRules _rules = new();
    private VoxelBodyResistance[] _resists = [];
    private VoxelBodyShatter[] _shatters = [];

    /// <summary>Of how many bodies an update looks at the height: what is lost has time.</summary>
    private const int SeenAtOnce = 16;

    /// <summary>How deep the middle of a bite is, by its radius.</summary>
    private const float BiteDepth = 0.3f;

    /// <summary>
    /// How far a joint feels a blow, by how far the blow breaks what it lands on: a table that falls on its foot feels it at the
    /// top of the leg.
    /// </summary>
    private const float JoltReach = 40;

    /// <summary>How much of a blow's speed what comes off leaves with. The rest of its fall the ground has taken already.</summary>
    private const float Rebound = 0.25f;

    /// <summary>What meets faster than this, in metres a second, breaks no more for it. The Engine's own blows end here too.</summary>
    private const float MostSpeed = 12;

    /// <summary>How many of the edits the session has.</summary>
    private int _applied;

    /// <summary>The blows of the product's own that <see cref="Follow"/> has yet to tell of.</summary>
    private readonly List<VoxelBodyBlow> _dealt = [];

    public VoxelUpkeep(IEngineContext engine, SpatialSession session, DynamicsWorld world)
    {
        (_engine, _session, _world) = (engine, session, world);
        _obstacles = new(engine, session, world);
        Rehearse();
    }

    /// <summary>What draws the session. A new one draws it as it is.</summary>
    public VoxelScenePresentation? Scene { get; set; }

    /// <summary>What draws the bodies, wherever they come from.</summary>
    public VoxelBodyPresentation? Drawn { get; set; }

    /// <summary>
    /// The place whose water breaks what it presses on too hard, and whose solids, such as doors, break and burn through. Those
    /// are taken out of it.
    /// </summary>
    public VoxelPlace? Place { get; set; }

    public Fire? Fire { get; set; }
    public Blast? Blast { get; set; }

    public VoxelUpkeepRules Rules
    {
        get => _rules;
        set
        {
            bool same = _rules.Knocks.Span.SequenceEqual(value.Knocks.Span);
            _rules = value;
            if (!same) Listen();
        }
    }

    /// <summary>The bodies it keeps: what fell, what came off, and what <see cref="Keep(VoxelBody, bool)"/> added.</summary>
    public IReadOnlyCollection<LooseVoxelBody> Bodies => _loose.Values;

    /// <summary>One of them, if it is there still.</summary>
    public LooseVoxelBody? Find(VoxelBodyReference body) => _loose.GetValueOrDefault(body);

    /// <summary>
    /// Makes the voxels and bodies what the fire, the blast and the place's water say they are, and gives what they told since
    /// the last call. What comes loose of it falls in the next call, which leaves the session's other edits to the one after: no
    /// update has both to pay for.
    /// </summary>
    public VoxelUpkeepResult Follow()
    {
        _obstacles.Follow(_rules.Obstructs.Span, _rules.StepsOver, _loose);
        ReadOnlyMemory<FireChange> burnt = Fire is null ? default : _engine.Fire.ReadChanges(Fire);
        ReadOnlyMemory<BlastBreak> blown = Blast is null ? default : _engine.Blast.ReadBreaks(Blast);
        ReadOnlyMemory<BlastBreak> pressed = Place is null ? default : _engine.PlaceWater.ReadBreaks(Place);
        ReadOnlyMemory<BlastBreak> broken = pressed.IsEmpty ? blown : blown.IsEmpty ? pressed : (BlastBreak[])[.. blown.Span, .. pressed.Span];
        // What the blast and the fire do to a body goes first: the knocks land on what is left of it.
        ReadOnlyMemory<VoxelBodyBlow> knocked = _rules.Knocks.IsEmpty ? default : _engine.VoxelBodies.ReadBlows(_world).ToArray();
        ReadOnlyMemory<VoxelBodyBlow> dealt = _dealt.Count == 0 ? knocked : (VoxelBodyBlow[])[.. _dealt, .. knocked.Span];
        _dealt.Clear();
        LookBelow();
        if (burnt.IsEmpty && broken.IsEmpty && dealt.IsEmpty && _lost.Count == 0 && _made.Count == 0 && _late.Count == 0) return VoxelUpkeepResult.Nothing;
        Begin();
        VoxelUpkeepResult done = new() { Burnt = burnt, Broken = broken, Pressed = pressed, Knocked = dealt };
        long began = Stopwatch.GetTimestamp();
        broken.BreakBodies(_engine.VoxelBodies, burnt, Break, Rules.SmallestBody, _shatters, Rules.Debris, Rules.DebrisMatters);
        if (!knocked.IsEmpty) Knock(knocked);
        foreach (VoxelBodyReference body in _lost)
        {
            // A knock may have been the end of it already.
            if (!_loose.ContainsKey(body)) continue;
            _obstacles.Alter(body, present: false);
            Altered?.Invoke(body, false);
            Lose(body);
        }
        TimeSpan bodies = Lap(ref began);
        if (Place is not null)
        {
            HashSet<ulong> solids = [];
            foreach (FireChange change in burnt.Span)
                if (change.Panel.Place == Place.Handle.Value && !change.Solid) solids.Add(change.Panel.Id);
            foreach (BlastBreak solid in broken.Span)
                if (solid.Kind == BlastBreakKind.Solid) solids.Add(solid.Id);
            foreach (ulong solid in solids) _engine.VoxelPlace.RemoveSolid(Place, solid);
            done.Solids = [.. solids];
        }
        List<VoxelEdit> told = [];
        burnt.AddEdits(told);
        broken.AddEdits(told);
        if (Rules.Debris.Most > 0) Fly(burnt.Span, broken.Span);
        _late.AddRange(told);
        bool falls = _made.Count > 0;
        if (falls || Rules.Loosens is not null || (Rules.HasGround && told.Exists(edit => edit.Kind == VoxelEditKind.Clear))) _made.AddRange(told);
        if (falls)
        {
            Loosen(done, null);
        }
        else
        {
            MakeLate();
            Apply(done);
            done.Times = new(default, default, Lap(ref began), default, default);
        }
        done.Times = done.Times with { Bodies = bodies };
        End(done);
        return done;
    }

    /// <summary>
    /// Makes the product's own edits: a hole that is shot or dug, or a wall that is built. What they leave loose falls at once,
    /// so that it can be pushed; what hangs on something that they set stays. Only a voxel that is cleared lets go of what hung
    /// on it: where one is set to what holds nothing, such as water, say so with <see cref="Changed"/>. What is cleared flies
    /// off where the rules have <see cref="VoxelUpkeepRules.Debris"/>, as <paramref name="hit"/> says: with the push of a shot,
    /// or not at all.
    /// </summary>
    public VoxelUpkeepResult Edit(IEnumerable<VoxelEdit> edits, VoxelDebrisHit? hit = null)
    {
        Begin();
        MakeLate();
        VoxelEdit[] own = [.. edits];
        if (hit is { } flies && Rules.Debris.Most > 0)
            foreach (VoxelEdit edit in own)
                if (edit.Kind == VoxelEditKind.Clear) _hits[edit.Address] = flies;
        _edits.AddRange(own);
        _made.AddRange(own);
        VoxelUpkeepResult done = new();
        Loosen(done, null);
        End(done);
        return done;
    }

    /// <summary>
    /// Follows a change that was made to the session in another way: by a density edit or a brush, by a body that settled, or by
    /// chunks that came or went. What it left loose in or beside <paramref name="changed"/> falls.
    /// </summary>
    public VoxelUpkeepResult Changed(VoxelBodySceneRegion changed)
    {
        Begin();
        MakeLate();
        VoxelUpkeepResult done = new() { Changed = true, Region = changed };
        Loosen(done, changed);
        End(done);
        return done;
    }

    /// <summary>
    /// Keeps a body of the product's with the others: a table, a cart, a tree that was felled. It is drawn, falls by
    /// <see cref="VoxelUpkeepRules.Body"/> and <see cref="VoxelUpkeepRules.Weights"/>, and breaks. With <paramref name="burns"/> it is in the fire too, if there is one,
    /// which takes bodies whose cells are no larger than the session's voxels.
    /// </summary>
    public LooseVoxelBody Keep(VoxelBody body, bool burns = true) =>
        Keep(body, Bind(body), burns);

    /// <summary>As <see cref="Keep(VoxelBody, bool)"/>, for a body that is in the Dynamics world already.</summary>
    public LooseVoxelBody Keep(VoxelBody body, DynamicsBody moving, bool burns = true)
    {
        if (burns && Fire is not null) _engine.Fire.SetBodies(Fire, body);
        return Add(body, moving);
    }

    /// <summary>Gives a body back to the product, which disposes it from then on: one that has settled into the scene, say. Nothing else changes for it.</summary>
    public LooseVoxelBody? Release(VoxelBodyReference body)
    {
        _obstacles.Alter(body, present: false);
        return _loose.Remove(body, out LooseVoxelBody? released) ? released : null;
    }

    /// <summary>
    /// Takes over what an edit of the product's made of a body, as when a shot hits one: its pieces are kept with the others,
    /// and it is disposed if nothing is left of it. Gives the pieces.
    /// </summary>
    public IReadOnlyList<LooseVoxelBody> Take(VoxelBodyEditResult edited)
    {
        Begin();
        Break(edited);
        return _came.ToArray();
    }

    /// <summary>
    /// A blow of the product's own, such as a shot, an axe or a kick, on the body that a ray of the Dynamics world met. It breaks
    /// what a knock of that <paramref name="energy"/>, in joules, would by <see cref="VoxelUpkeepRules.Knocks"/>, and pushes what
    /// is left. Glue gives way by how fast the <paramref name="impulse"/>, in newton seconds, sets the body moving: a ball goes
    /// through a chair that a boot takes to pieces. Gives the pieces that came off; the next <see cref="Follow"/> tells of the blow
    /// with the others.
    /// </summary>
    public IReadOnlyList<LooseVoxelBody> Strike(DynamicsRayHit hit, Vector3 impulse, float energy)
    {
        if (!_loose.TryGetValue(hit.VoxelBody, out LooseVoxelBody? struck)) return [];
        Begin();
        VoxelBodyImpulse[] push = [new(hit.Point, impulse)];
        uint slot = _engine.VoxelBodies.ReadCell(hit.VoxelBody, hit.Cell).MaterialSlot;
        float hard = impulse.Length(), speed = hard > 0 ? MathF.Min(2 * energy / hard, MostSpeed) : MostSpeed;
        float moves = MathF.Min(hard / _engine.Dynamics.Read(new DynamicsReadRequest(struck.Moving)).MassProperties.Mass, MostSpeed);
        Vector3 along = hard > 0 ? impulse / hard : -hit.Normal;
        VoxelBodyBlow blow = new(hit.VoxelBody, hit.Cell, slot, hit.Point, along, speed, Knocks(slot).Stands, energy);
        _dealt.Add(blow);
        if (_spared.Contains(hit.VoxelBody)) Break(_engine.VoxelBodies.Edit(new VoxelBodyEditRequest(hit.VoxelBody, ReadOnlyMemory<VoxelBodyBrush>.Empty) with { Impulses = push }));
        else Knock(hit.VoxelBody, [blow], moves, push);
        return _came.ToArray();
    }

    /// <summary>Has no knock break a body, nor what comes off it: a chest that a quest needs. It burns and is blown up as before.</summary>
    public void Spare(VoxelBodyReference body, bool spared = true)
    {
        if (spared) _spared.Add(body);
        else _spared.Remove(body);
    }

    public void Dispose()
    {
        // The world and the walking map may outlive it.
        _obstacles.Clear();
        if (!_rules.Knocks.IsEmpty) _engine.VoxelBodies.ListenForBlows(new(_world, default));
        foreach (LooseVoxelBody loose in _loose.Values) loose.Body.Dispose();
        _loose.Clear();
    }

    private void Begin()
    {
        _edits.Clear();
        _applied = 0;
        _came.Clear();
        _went.Clear();
    }

    private void Break(VoxelBodyEditResult edited)
    {
        foreach (VoxelBodyPiece piece in edited.Pieces.Span)
        {
            // It burns, is drawn and moves as its parent does, except that nothing holds it up any more.
            VoxelBody body = _engine.VoxelBodies.Take(piece.Body);
            DynamicsBody moving = piece.DynamicsBody.Value != 0 ? _engine.VoxelBodies.TakeDynamicsBody(piece.Body)
                : Bind(body);
            _came.Add(_loose[body] = new(body, moving) { From = edited.Body });
            if (_spared.Contains(edited.Body)) _spared.Add(body);
            Parted?.Invoke(edited.Body, _loose[body]);
        }
        if (edited.Changed)
        {
            _obstacles.Alter(edited.Body, edited.After.Present);
            Altered?.Invoke(edited.Body, edited.After.Present);
        }
        if (!edited.After.Present) Lose(edited.Body);
    }

    private void Lose(VoxelBodyReference body)
    {
        _went.Add(body);
        _spared.Remove(body);
        if (_loose.Remove(body, out LooseVoxelBody? gone)) gone.Body.Dispose();
    }

    /// <summary>Finds what has fallen out of the world among the next few bodies.</summary>
    private void LookBelow()
    {
        _lost.Clear();
        if (_unseen.Count == 0)
            foreach (VoxelBodyReference body in _loose.Keys) _unseen.Enqueue(body);
        for (int at = 0; at < SeenAtOnce && _unseen.TryDequeue(out VoxelBodyReference body); at++)
            if (_loose.ContainsKey(body) && _engine.VoxelBodies.Read(body).Transform.Translation.Y < _rules.LostBelow) _lost.Add(body);
    }

    /// <summary>Told of each piece that comes off a body, and then of the body: whether anything is left of it.</summary>
    internal event Action<VoxelBodyReference, LooseVoxelBody>? Parted;
    internal event Action<VoxelBodyReference, bool>? Altered;

    /// <summary>Told of the box in which the session's voxels changed.</summary>
    internal event Action<VoxelBodySceneRegion>? Rebuilt;

    private void Listen()
    {
        ReadOnlySpan<KnockMatter> knocks = _rules.Knocks.Span;
        List<VoxelBodyStand> stands = [];
        List<VoxelBodyShatter> shatters = [];
        _resists = new VoxelBodyResistance[knocks.Length];
        for (int at = 0; at < knocks.Length; at++)
        {
            KnockMatter knock = knocks[at];
            // What is brittle is not bitten into but cracks.
            _resists[at] = new(knock.MaterialSlot, knock.Breaks && knock.Shard <= 0 ? knock.Stands : float.MaxValue);
            if (!knock.Breaks) continue;
            stands.Add(new(knock.MaterialSlot, knock.Stands));
            if (knock.Shard > 0) shatters.Add(new(knock.MaterialSlot, knock.Shard, knock.Shard));
        }
        _shatters = shatters.ToArray();
        _engine.VoxelBodies.ListenForBlows(new(_world, stands.ToArray()));
    }

    /// <summary>What the knocks since the last call broke, in one edit for each body.</summary>
    private void Knock(ReadOnlyMemory<VoxelBodyBlow> knocked)
    {
        Dictionary<VoxelBodyReference, List<VoxelBodyBlow>> bodies = [];
        foreach (VoxelBodyBlow blow in knocked.Span)
        {
            if (!_loose.ContainsKey(blow.Body) || _spared.Contains(blow.Body)) continue;
            if (!bodies.TryGetValue(blow.Body, out List<VoxelBodyBlow>? blows)) bodies[blow.Body] = blows = [];
            blows.Add(blow);
        }
        foreach ((VoxelBodyReference body, List<VoxelBodyBlow> blows) in bodies) Knock(body, blows, null, default);
    }

    /// <param name="moves">How fast the blows set the body moving, for its glue; none where that is how fast they met.</param>
    private void Knock(VoxelBodyReference body, List<VoxelBodyBlow> blows, float? moves, ReadOnlyMemory<VoxelBodyImpulse> push)
    {
        VoxelBodyBrush[] brushes = new VoxelBodyBrush[blows.Count];
        VoxelBodyJolt[] jolts = new VoxelBodyJolt[blows.Count];
        VoxelDebrisHit[] flies = new VoxelDebrisHit[blows.Count];
        VoxelBodyShatter[] shatters = _shatters.ToArray();
        for (int each = 0; each < shatters.Length; each++) shatters[each] = shatters[each] with { Reach = 0 };
        float fastest = 0;
        for (int at = 0; at < blows.Count; at++)
        {
            VoxelBodyBlow blow = blows[at];
            KnockMatter struck = Knocks(blow.MaterialSlot);
            bool breaks = struck.Breaks;
            // An iron band passes a blow on to the staves as if it were one of them.
            if (!breaks) struck = KnockMatters.Timber(blow.MaterialSlot);
            float reach = struck.Reach(blow.Energy), bite = breaks && struck.Shard <= 0 && blow.Speed > struck.Stands ? reach : 0;
            brushes[at] = VoxelBodyBrush.Sphere(blow.Point + blow.Direction * (bite * BiteDepth), bite, bite > 0 ? blow.Speed : -1);
            flies[at] = new(blow.Direction * (blow.Speed * Rebound), 1, blow.Speed / MostSpeed);
            jolts[at] = new(blow.Point, (moves ?? blow.Speed) / struck.Stands, reach * JoltReach);
            for (int each = 0; each < shatters.Length; each++)
            {
                KnockMatter brittle = Knocks(shatters[each].MaterialSlot);
                float cracks = brittle.Reach(blow.Energy);
                if (blow.Speed > brittle.Stands && 2 * cracks > brittle.Shard)
                    shatters[each] = shatters[each] with { Reach = MathF.Max(shatters[each].Reach, cracks - bite) };
            }
            fastest = MathF.Max(fastest, blow.Speed);
        }
        VoxelBodyEditResult edited = _engine.VoxelBodies.Edit(new VoxelBodyEditRequest(body, brushes) with
        {
            Resistances = _resists, Shatters = Array.FindAll(shatters, static shatter => shatter.Reach > 0), Jolts = jolts,
            Burst = fastest * Rebound, Impulses = push, RubbleBelow = Rules.SmallestBody,
            Debris = Rules.Debris, DebrisMatters = Rules.DebrisMatters, DebrisHits = flies,
        });
        if (edited.Before.Present) Break(edited);
    }

    private KnockMatter Knocks(uint slot)
    {
        foreach (KnockMatter knock in _rules.Knocks.Span)
            if (knock.MaterialSlot == slot) return knock;
        return default;
    }

    private DynamicsBody Bind(VoxelBody body) =>
        _engine.VoxelBodies.Bind(new VoxelBodyBindRequest(body, _world, Rules.Body) with { Weights = Rules.Weights });

    private LooseVoxelBody Add(VoxelBody body, DynamicsBody moving)
    {
        if (Drawn is not null) _engine.VoxelBodies.Show(new(Drawn, body));
        // It may have come to rest before it was kept, which is told once.
        _obstacles.Alter(body, present: true);
        return _loose[body] = new(body, moving);
    }

    private void MakeLate()
    {
        _edits.AddRange(_late);
        _late.Clear();
    }

    /// <summary>
    /// Makes the edits, and bodies of what they and those before them leave loose. Late ones stay so, except to what falls,
    /// which takes them along.
    /// </summary>
    private void Loosen(VoxelUpkeepResult done, VoxelBodySceneRegion? changed)
    {
        long began = Stopwatch.GetTimestamp();
        TimeSpan edit = default;
        if (changed is not null || Builds())
        {
            // What is set may hold what the rest leaves loose, so that the search has to find it there.
            Apply(done);
            edit = Lap(ref began);
        }
        // Where edits only take away, it is told of them, so that crumbs go in the same edit and nothing is meshed twice.
        // All of this is plain loops: the generics of a query are compiled for each struct they are first used with, which takes
        // milliseconds of that update.
        Search(done, changed);
        _made.Clear();
        if (_late.Count > 0 && _falls.Count + _crumbs.Count > 0) TakeAlong();
        foreach (ReadOnlyMemory<VoxelAddress> piece in _crumbs)
        {
            done.Crumbs += piece.Length;
            if (Rules.Debris.Most > 0)
                foreach (VoxelAddress at in piece.Span) _hits.TryAdd(at, VoxelDebrisHit.Drops);
            Clear(piece);
        }
        TimeSpan loosen = Lap(ref began);
        Apply(done);
        edit += Lap(ref began);
        foreach (ReadOnlyMemory<VoxelAddress> piece in _falls)
        {
            VoxelBodyDetachReceipt left = _engine.VoxelBodies.Detach(new(_session, piece));
            Widen(done, left.Scene);
            Clear(piece);
            VoxelBody body = _engine.VoxelBodies.Take(left.Body);
            _came.Add(Add(body, Bind(body)));
        }
        if (_falls.Count > 0) done.Edits = _edits.ToArray();
        _falls.Clear();
        _crumbs.Clear();
        done.Times = new(default, loosen, edit, Lap(ref began), default);
    }

    /// <summary>
    /// Goes once over what an update does as something comes loose, with nothing in it. The runtime compiles that at its first
    /// use, which takes longer than any search, and so does it while the product loads and not as the first voxel burns through.
    /// </summary>
    private void Rehearse()
    {
        VoxelAddress[] none = [default];
        Builds();
        Search(new(), null);
        _late.Add(new(VoxelEditKind.Clear, default, 0));
        AddCut(_late, null);
        _cut.CopyTo(none);
        Sort(none);
        TakeAlong();
        Clear(none);
        Fly(default, default);
        _hits.TryAdd(default, VoxelDebrisHit.Drops);
        Hits(new VoxelEdit[1]);
        _engine.Voxel.FindLoose(new(_session, default, default, default, default, default, default, 0));
        _cut.Clear();
        _falls.Clear();
        _crumbs.Clear();
        _edits.Clear();
    }

    /// <summary>
    /// Late edits of what falls are made with it. A bang leaves thousands, and may be the first to: this is compiled for speed at
    /// once, which the runtime otherwise does only after some use.
    /// </summary>
    [MethodImpl(MethodImplOptions.AggressiveOptimization)]
    private void TakeAlong()
    {
        int kept = 0;
        for (int at = 0; at < _late.Count; at++)
        {
            VoxelEdit edit = _late[at];
            if (IsAmong(_falls, edit.Address) || IsAmong(_crumbs, edit.Address)) _edits.Add(edit);
            else _late[kept++] = edit;
        }
        _late.RemoveRange(kept, _late.Count - kept);
    }

    /// <summary>Whether a voxel is one of these pieces', which are in order.</summary>
    [MethodImpl(MethodImplOptions.AggressiveOptimization)]
    private static bool IsAmong(List<ReadOnlyMemory<VoxelAddress>> pieces, VoxelAddress voxel)
    {
        for (int each = 0; each < pieces.Count; each++)
        {
            ReadOnlySpan<VoxelAddress> piece = pieces[each].Span;
            if (voxel.Z < piece[0].Z || voxel.Z > piece[^1].Z) continue;
            int low = 0, high = piece.Length - 1;
            while (low <= high)
            {
                int middle = (low + high) / 2;
                VoxelAddress at = piece[middle];
                long after = at.Z != voxel.Z ? at.Z - voxel.Z : at.Y != voxel.Y ? at.Y - voxel.Y : at.X - voxel.X;
                if (after == 0) return true;
                if (after < 0) low = middle + 1;
                else high = middle - 1;
            }
        }
        return false;
    }

    private void Clear(ReadOnlyMemory<VoxelAddress> piece)
    {
        _edits.EnsureCapacity(_edits.Count + piece.Length);
        foreach (VoxelAddress at in piece.Span) _edits.Add(new(VoxelEditKind.Clear, at, 0));
    }

    private void Apply(VoxelUpkeepResult done)
    {
        if (_applied == _edits.Count) return;
        done.Edits = _edits.ToArray();
        ReadOnlyMemory<VoxelEdit> edits = done.Edits[_applied..];
        VoxelEditReceipt receipt = _engine.Voxel.ApplyEdits(new VoxelEditTransaction(_session, edits) with
        {
            Debris = Rules.Debris, DebrisMatters = Rules.DebrisMatters, DebrisHits = Hits(edits.Span),
        });
        _applied = _edits.Count;
        if (receipt.Status == VoxelEditStatus.Accepted) Widen(done, receipt);
    }

    /// <summary>What a blast or water broke flies as it was pushed, what cracked drops, and little is left of what burnt.</summary>
    [MethodImpl(MethodImplOptions.AggressiveOptimization)]
    private void Fly(ReadOnlySpan<FireChange> burnt, ReadOnlySpan<BlastBreak> broken)
    {
        foreach (FireChange change in burnt)
            if (!change.Solid && FireConvenience.IsOfSession(change)) _hits[change.Address] = FireConvenience.Debris(change.Event);
        foreach (BlastBreak voxel in broken)
            if (voxel.Kind == BlastBreakKind.Voxel) _hits[voxel.Address] = new(voxel.Velocity);
    }

    /// <summary>How each of the edits' voxels flies, and nothing where all do alike.</summary>
    [MethodImpl(MethodImplOptions.AggressiveOptimization)]
    private ReadOnlyMemory<VoxelDebrisHit> Hits(ReadOnlySpan<VoxelEdit> edits)
    {
        if (_hits.Count == 0) return default;
        VoxelDebrisHit[] hits = new VoxelDebrisHit[edits.Length];
        VoxelDebrisHit rest = new(default(Vector3));
        for (int at = 0; at < hits.Length; at++) hits[at] = _hits.Remove(edits[at].Address, out VoxelDebrisHit hit) ? hit : rest;
        return hits;
    }

    private void End(VoxelUpkeepResult done)
    {
        long began = Stopwatch.GetTimestamp();
        if (done.Changed)
        {
            _engine.Dynamics.BindWorldCollision(new(_world, _session));
            Rebuilt?.Invoke(done.Region);
            if (Scene is not null) _engine.VoxelScenePresentation.RefreshScene(Scene);
        }
        if (_came.Count > 0) done.Came = _came.ToArray();
        if (_went.Count > 0) done.Went = _went.ToArray();
        done.Times = done.Times with { Follow = Lap(ref began) };
    }

    /// <summary>Finds the pieces that hang on nothing once the edits are made: those that fall, and crumbs.</summary>
    private void Search(VoxelUpkeepResult done, VoxelBodySceneRegion? changed)
    {
        VoxelUpkeepRules rules = Rules;
        if (rules.Loosens is { } own)
        {
            if (_made.Count == 0 && changed is null) return;
            foreach (ReadOnlyMemory<VoxelAddress> piece in own(_made))
                if (!piece.IsEmpty) Sort(_late.Count > 0 ? InOrder(piece) : piece);
            return;
        }
        _cut.Clear();
        AddCut(_made, changed);
        AddCut(_edits, changed);
        if (!rules.HasGround || (_cut.Count == 0 && changed is null)) return;
        VoxelAddress[] cut = new VoxelAddress[_cut.Count];
        _cut.CopyTo(cut);
        VoxelLooseResult loose = _engine.Voxel.FindLoose(new(_session, cut, changed is { } region ? new[] { region } : default,
            rules.Ground, rules.GroundSlots, rules.IgnoredRegions, rules.IgnoredSlots, rules.MostVoxels));
        done.TooLarge = loose.TooLargeCount;
        foreach (VoxelLoosePiece piece in loose.Pieces.Span) Sort(loose.VoxelsOf(piece));
    }

    /// <summary>A product's own piece, which may come in any order, as <see cref="IsAmong"/> looks through it.</summary>
    private static ReadOnlyMemory<VoxelAddress> InOrder(ReadOnlyMemory<VoxelAddress> piece)
    {
        VoxelAddress[] voxels = piece.ToArray();
        Array.Sort(voxels, static (one, other) => (one.Z, one.Y, one.X).CompareTo((other.Z, other.Y, other.X)));
        return voxels;
    }

    private void Sort(ReadOnlyMemory<VoxelAddress> piece) => (piece.Length >= Rules.SmallestBody ? _falls : _crumbs).Add(piece);

    /// <summary>Whether an edit that is yet to be made sets a voxel.</summary>
    private bool Builds()
    {
        foreach (VoxelEdit edit in _edits)
            if (edit.Kind != VoxelEditKind.Clear) return true;
        return false;
    }

    /// <summary>
    /// The voxels that are gone once the edits are made, which are empty to the search whatever is there: not those that are
    /// set after, and not those in the box that changed, where it goes by what it finds.
    /// </summary>
    private void AddCut(List<VoxelEdit> edits, VoxelBodySceneRegion? changed)
    {
        foreach (VoxelEdit edit in edits)
        {
            if (edit.Kind == VoxelEditKind.Clear && !(changed is { } region && Holds(region, edit.Address))) _cut.Add(edit.Address);
            else _cut.Remove(edit.Address);
        }
    }

    private static bool Holds(VoxelBodySceneRegion region, VoxelAddress at) =>
        at.X >= region.Min.X && at.X < region.Max.X && at.Y >= region.Min.Y && at.Y < region.Max.Y && at.Z >= region.Min.Z && at.Z < region.Max.Z;

    private static void Widen(VoxelUpkeepResult done, VoxelEditReceipt receipt)
    {
        VoxelBodySceneRegion more = VoxelBodySceneRegion.Between(receipt.ChangedMin, receipt.ChangedMaxInclusive);
        VoxelBodySceneRegion had = done.Changed ? done.Region : more;
        done.Changed = true;
        done.Region = new(
            new(Math.Min(had.Min.X, more.Min.X), Math.Min(had.Min.Y, more.Min.Y), Math.Min(had.Min.Z, more.Min.Z)),
            new(Math.Max(had.Max.X, more.Max.X), Math.Max(had.Max.Y, more.Max.Y), Math.Max(had.Max.Z, more.Max.Z)));
    }

    private static TimeSpan Lap(ref long began)
    {
        long now = Stopwatch.GetTimestamp();
        TimeSpan took = Stopwatch.GetElapsedTime(began, now);
        began = now;
        return took;
    }
}
