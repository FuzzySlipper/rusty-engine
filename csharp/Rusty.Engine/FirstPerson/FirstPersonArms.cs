using System.Buffers;
using System.Numerics;

namespace Rusty.Engine.FirstPerson;

/// <summary>
/// First-person arms drawn by one rig profile (<see cref="ArmRig"/>): its model on the viewmodel layer, placed so its
/// right upper arm sits at the arms' shoulder, whose hands reach their weapons' grips by the Engine's two-bone IK each
/// update over the rig's clip, each hand turned with its weapon's look by the hold (its forearm's twist joints sharing
/// the roll, its wrist bending only as far as the rig's <see cref="ArmRig.Wrist"/> range) and its digits shaped and closed
/// as the look and motion say. Only the weapons move by authored motion; the
/// arms follow, elbows bending toward their poles, the left mirroring the right. Nothing names a rig's frames: each hand's frame and digit axes are measured from
/// the drawn model once, so any rig with two arms and five digits a hand can hold.
/// </summary>
/// <remarks>
/// Each update: set <see cref="Lean"/> and <see cref="Carry"/>, call <see cref="Aim"/> with both hands' aims, publish
/// <see cref="Fact"/> in the snapshot, then call <see cref="Reach"/> with the same aims once that snapshot is published.
/// Arms can instead be clip-led, by baked arm clips with the look riding the hand: call <see cref="Lead"/> and
/// <see cref="Ride"/> first (see <see cref="Lead"/>).
/// <para>
/// The arms go on while their object is not in the published scene: through a scene switch or a loading screen, or put
/// away. Every call may still be made, or none. <see cref="Ride"/>, <see cref="Held"/> and <see cref="Camera"/> read the
/// clip from the model and answer as they would for arms that are shown. <see cref="Fact"/> is what to publish to bring
/// the arms back. <see cref="Reach"/> sets the pose they are then drawn in, and what it reports of the drawn arms
/// (<see cref="Shortfall"/>, <see cref="ArmLength"/>, <see cref="Knuckles"/>) stays as it last was. Arms the update before
/// did not draw have nothing to fade from, so their fades end as they are ridden: the clip, or the weapon-led pose, is whole.
/// </para>
/// </remarks>
public sealed class FirstPersonArms : IDisposable
{
    // A reach never quite straightens the arm, and the body leans at most this far (metres).
    private const float Slack = .01f, MostReaching = .3f;
    private const float Radians = MathF.PI / 180;
    // A clamped hand's wrist is settled once a pass moves it less than this (metres), within at most so many passes.
    private const float Settled = 1e-5f;
    private const int MostSettling = 8;
    // A pose reaches at most this often (the main hand once, the off hand from its clip and then for its grip), and turns
    // about this many joints (two hands and their digits).
    private const int MostChains = 3, Turns = 40;

    private readonly IAnimationService animation;
    private readonly HeldArms arms;
    private readonly ArmRig rig;
    private readonly RenderResource model;
    private readonly RenderResource[] packs;
    private readonly string[] clips;
    private readonly ClipLead lead = new();
    private readonly AnimationLayerSet layers = new();
    private bool layered;
    // The main hand as the clip draws it this update, once ridden: the aim it reaches by, and its wrist turned back into
    // range (model space) when the clip bends it past; on a rig whose clips hold the weapon, how the hand sits on it.
    private (HandAim Aim, (Vector3 Wrist, Vector3 Pole, Quaternion Canonical)? Clamped, (Quaternion Hold, Vector3 Palm)? Seat)? ride;
    // The clips' pose this update, once ridden: the shoulders where the clip puts them, for the reach's wrist range.
    private JointPose[]? sampled;
    // The same pose when the camera's motion was read before the ride.
    private JointPose[]? early;
    // The arms as the Engine last drew them, once read for the clips' pose this update: the reach needs them too.
    private AnimationJointPoseResult? drawn;
    private readonly Appearance appearance;
    private readonly Side main, off;
    private readonly uint? camera;
    private readonly HandRig mainRig, offRig;
    private AnimationInstance? instance;
    // Where each upper arm was last drawn (model space); the right one places the model so it sits at the shoulder.
    private Vector3? upperArm, offUpperArm;
    private Vector3 reaching;
    private JointPose[]? drawnJoints;
    // Which hand each two-bone chain of the last pose reached (off or not), and how far the arms were clip-led then.
    private readonly List<bool> reachedBy = new(MostChains);
    private float drawnLed;
    // What the Engine answers and is sent each update, kept so that an update makes no garbage: the clips' pose, the
    // drawn one and its reaches, and the pose to set. The twists never change.
    private readonly JointPose[] clipRoom, drawnRoom;
    private readonly IkChainReach[] reachRoom = new IkChainReach[MostChains];
    private readonly ArrayBufferWriter<TwoBoneIk> chains = new(MostChains);
    private readonly ArrayBufferWriter<JointOverride> overrides = new(Turns);
    private readonly JointTwist[] twists;

    /// <summary>
    /// Opens the rig's model and names its joints. Throws <see cref="InvalidOperationException"/> naming the field when
    /// the model lacks the rig's clip or a joint it names (and the Engine's own error when the model does not open).
    /// </summary>
    /// <param name="objectId">The published object the arms are drawn on; an object keeps one animation instance, so a new rig takes a new object.</param>
    public FirstPersonArms(IAnimationService animation, IContentService contentService, HeldArms arms, ArmRig rig, ulong objectId)
        : this(animation, contentService, arms, rig, objectId, contentService.OpenReference(new(rig.Model)), null, owned: true) { }

    /// <summary>
    /// Draws the rig with a model the product has already opened, such as one from a <see cref="ProductContentBundle"/>
    /// it loaded beside its own content; <see cref="ArmRig.Model"/> then only names the model in errors. The reference
    /// is read here and stays the caller's to dispose.
    /// </summary>
    /// <param name="objectId">The published object the arms are drawn on; an object keeps one animation instance, so a new rig takes a new object.</param>
    /// <param name="content">The arms model's content.</param>
    /// <param name="packs">The content of the rig's <see cref="ArmRig.Packs"/>, in order, when they are opened by the caller too; read here and the caller's to dispose.</param>
    public FirstPersonArms(IAnimationService animation, IContentService contentService, HeldArms arms, ArmRig rig, ulong objectId, ContentReference content, IReadOnlyList<ContentReference>? packs = null)
        : this(animation, contentService, arms, rig, objectId, content, packs, owned: false) { }

    private FirstPersonArms(IAnimationService animation, IContentService contentService, HeldArms arms, ArmRig rig, ulong objectId, ContentReference content, IReadOnlyList<ContentReference>? packContent, bool owned)
    {
        this.animation = animation;
        this.arms = arms;
        this.rig = rig;
        Object = objectId;
        if (packContent is { } given && given.Count != rig.Packs.Length)
            throw new InvalidOperationException($"packs: the rig names {rig.Packs.Length} clip packs and {given.Count} were given.");
        try { model = animation.OpenAnimatedMeshFromContent(new(content)); }
        finally { if (owned) content.Dispose(); }
        List<RenderResource> opened = [];
        try
        {
            // Packs are associated before the appearance is made, so its clips are the model's own and then each pack's.
            for (int i = 0; i < rig.Packs.Length; i++)
            {
                ArmClipPack pack = rig.Packs[i];
                if (packContent is { } open) opened.Add(animation.OpenAnimationClipPackFromContent(new(open[i])));
                else
                {
                    using ContentReference source = contentService.OpenReference(new(pack.Path));
                    opened.Add(animation.OpenAnimationClipPackFromContent(new(source)));
                }
                animation.AssociateAnimationClipPack(new(model, opened[^1], pack.Producer, pack.License));
            }
            packs = [.. opened];
            AnimationJointInfo[] joints = animation.ReadJoints(model).ToArray();
            (clipRoom, drawnRoom) = (new JointPose[joints.Length], new JointPose[joints.Length]);
            clips = [.. animation.ReadClips(model).ToArray().Select(c => c.Id)];
            if (!clips.Contains(rig.Clip))
                throw new InvalidOperationException($"clip: the arms model '{rig.Model}' has no clip '{rig.Clip}'. Its clips: {string.Join(", ", clips)}.");
            uint Joint(string name, string field)
            {
                int at = Array.FindIndex(joints, j => j.Id == name);
                return at >= 0 ? (uint)at : throw new InvalidOperationException($"{field}: the arms model '{rig.Model}' has no joint '{name}'.");
            }
            bool Descends(uint joint, uint from)
            {
                for (uint at = joints[joint].Parent; at < joints.Length; at = joints[at].Parent)
                    if (at == from) return true;
                return false;
            }
            Side Arm(ArmJoints chain, string field, bool left)
            {
                uint upper = Joint(chain.Upper, $"{field}.upper"), lower = Joint(chain.Lower, $"{field}.lower"), hand = Joint(chain.Hand, $"{field}.hand");
                JointTwist[] forearm = [.. chain.Twist.Select((t, i) =>
                {
                    uint joint = Joint(t.Joint, $"{field}.twist[{i}]");
                    // A twist joint turns about the forearm with its descendants; under the hand it would turn the hand's own.
                    if (!Descends(joint, upper) || joint == hand || Descends(joint, hand))
                        throw new InvalidOperationException($"{field}.twist[{i}]: '{t.Joint}' in the arms model '{rig.Model}' does not lie on the arm below '{chain.Upper}' and above '{chain.Hand}'.");
                    return new JointTwist(joint, lower, hand, t.Share);
                })];
                JointTwist[] upperArm = [.. chain.UpperTwist.Select((t, i) =>
                {
                    uint joint = Joint(t.Joint, $"{field}.upperTwist[{i}]");
                    if (!Descends(joint, upper) || joint == lower || Descends(joint, lower))
                        throw new InvalidOperationException($"{field}.upperTwist[{i}]: '{t.Joint}' in the arms model '{rig.Model}' does not lie on the arm below '{chain.Upper}' and above '{chain.Lower}'.");
                    return new JointTwist(joint, upper, lower, t.Share, JointTwistKind.Counter);
                })];
                return new(left, upper, lower, hand,
                    [.. chain.Fingers.Select((f, i) => f.Select(n => Joint(n, $"{field}.fingers[{i}]")).ToArray())],
                    [.. chain.Thumb.Select(n => Joint(n, $"{field}.thumb"))], [.. forearm, .. upperArm], chain.Weapon is { } weapon ? Joint(weapon, $"{field}.weapon") : null);
            }
            main = Arm(rig.Main, "main", false);
            off = Arm(rig.Off, "off", true);
            // The forearms' twist joints share the hands' roll about them, as the Engine draws it after the reach.
            twists = [.. main.Twists, .. off.Twists];
            camera = rig.Camera is { } seen ? Joint(seen, "camera") : null;
            // Each hand's joints named once for the Engine's hand landmarks.
            HandRig Hand(ArmJoints chain, HandSide side) => HandRig.FromJoints(joints, objectId, side, chain.Hand, chain.Thumb,
                chain.Fingers[0], chain.Fingers[1], chain.Fingers[2], chain.Fingers[3]);
            mainRig = Hand(rig.Main, HandSide.Right);
            offRig = Hand(rig.Off, HandSide.Left);
            appearance = animation.CreateAnimatedMeshAppearance(new(model));
        }
        catch
        {
            foreach (RenderResource pack in opened) pack.Dispose();
            model.Dispose();
            throw;
        }
    }

    /// <summary>The published object these arms are drawn on.</summary>
    public ulong Object { get; }

    /// <summary>The profile drawing these arms.</summary>
    public ArmRig Rig => rig;

    /// <summary>Each hand's measured turn from its canonical frame to its joint's (degrees about X, Y, Z), once measured; null before.</summary>
    public (Vector3 Main, Vector3 Off)? HandFrames => main.Measured ? (HeldFrames.Degrees(main.Frame), HeldFrames.Degrees(off.Frame)) : null;

    /// <summary>
    /// A hand's knuckle angles (<see cref="HandKnuckles"/>): on the rig's clip alone, as first drawn, and as last drawn
    /// (with the rig's grip, the look's shape and the closure); null before the hands are measured.
    /// </summary>
    public (HandShape Clip, HandShape Drawn)? Knuckles(bool offHand) =>
        (offHand ? off : main) is { Clip: { } clip } side && drawnJoints is { } joints ? (clip, side.Knuckles(joints)) : null;

    /// <summary>A hand's rig joints for the Engine's hand landmarks: the main (right) hand or the off (left).</summary>
    public HandRig Hand(bool offHand) => offHand ? offRig : mainRig;

    /// <summary>How far the motion leans the body: the shoulders' move from where the arms place them (camera space).</summary>
    public Vector3 Lean { get; set; }

    /// <summary>
    /// How procedural layers move the arms and what they hold: head bob, sway, landing and settle, and
    /// <see cref="HeldLayers"/> punches (camera space metres), turning them by <see cref="CarryTurn"/> about the shoulder.
    /// Clip-led arms carry their ridden look with them; weapon-led hands keep their grips, so give a weapon-led look the
    /// same offset as today and the two modes move alike.
    /// </summary>
    public Vector3 Carry { get; set; }

    /// <summary>How procedural layers turn the arms about the shoulder (camera space), with <see cref="Carry"/>.</summary>
    public Quaternion CarryTurn { get; set; } = Quaternion.Identity;

    /// <summary>The clips the arms can play when clip-led: the model's own, then each of the rig's packs'.</summary>
    public IReadOnlyList<string> Clips => clips;

    /// <summary>What clip-led arms are sampling: the clip, its time and phase, any clip fading out under it, and how far the arms are clip-led.</summary>
    public ArmClipReading Clip => lead.Reading;

    /// <summary>
    /// After <see cref="Lead"/>: the clip's motion of the camera over the player's view (camera space), by the rig's
    /// <see cref="ArmRig.Camera"/> joint, as far as the arms are clip-led; none on a rig without one. A product that turns
    /// its view by it gives the arms the inverse as <see cref="Carry"/> and <see cref="CarryTurn"/>, since they are drawn in
    /// the turned view and the clip holds them in the steady one.
    /// </summary>
    public (Vector3 Move, Quaternion Turn) Camera
    {
        get
        {
            if (camera is not { } joint || (early ??= Sampled()) is not { } posed) return (Vector3.Zero, Quaternion.Identity);
            Quaternion turn = HeldFrames.Turn(rig.Turn);
            Transform at = posed[joint].Model;
            return (Vector3.Transform(at.Translation * rig.Scale, turn) * lead.Led,
                Quaternion.Slerp(Quaternion.Identity, Quaternion.Normalize(turn * at.Rotation * Quaternion.Inverse(turn)), lead.Led));
        }
    }

    /// <summary>
    /// After <see cref="Ride"/>: where the clip holds a hand's weapon joint (<see cref="ArmJoints.Weapon"/>; camera space),
    /// its grip and its turn as a look's: a second weapon in the left hand, say. Null weapon-led and on a rig without one.
    /// </summary>
    public (Vector3 Grip, Quaternion Look)? Held(bool offHand) =>
        sampled is { } posed && (offHand ? off : main).Weapon is { } joint ? OnJoint(posed[joint].Model) : null;

    /// <summary>
    /// How the weapon a clip was made for hangs on its joint, as the clip's own file says: one of the rig's packs', or the
    /// model's. Null when that file says nothing. It reads the file's extras, so read it once per weapon, not each update.
    /// </summary>
    public WeaponMount? Mount(string clip)
    {
        RenderResource file = packs.FirstOrDefault(pack => animation.ReadClips(pack).ToArray().Any(c => c.Id == clip)) ?? model;
        return WeaponMount.Read(animation.ReadAssetExtras(file));
    }

    /// <summary>How far the body leans in on its own so a hand reaches a grip past its arm's length (camera space).</summary>
    public Vector3 Reaching => reaching;

    /// <summary>
    /// How far each wrist was drawn from its target, as the Engine's solve reports it (metres): more than a centimetre or
    /// so is a grip out of the arm's reach.
    /// </summary>
    public (float Main, float Off) Shortfall { get; private set; }

    /// <summary>
    /// How each wrist was asked to bend from its forearm and how far its hand was turned back to keep it in the rig's
    /// <see cref="ArmRig.Wrist"/> range on the last reach: a look whose hold asks past the range shows here.
    /// </summary>
    public (WristBend Main, WristBend Off) WristClamp => (main.Bend, off.Bend);

    /// <summary>Each arm's length from the upper arm joint through the elbow to the hand joint as last drawn (metres), once measured.</summary>
    public (float Main, float Off) ArmLength { get; private set; }

    /// <summary>
    /// Before the arms are published: leans the body in, beyond the motion's own <see cref="Lean"/>, when a grip lies
    /// further from its shoulder than the arm reaches, so both hands stay on their grips whatever the rig's arm length.
    /// The arm furthest short sets the lean; the other arm's IK takes up the move.
    /// </summary>
    public void Aim(HandAim mainHand, HandAim offHand)
    {
        reaching = Vector3.Zero;
        if (upperArm is not { } right || offUpperArm is not { } left || ArmLength.Main <= 0) return;
        Transform placed = Placement();
        Vector3 Shoulder(Vector3 joint) => placed.Translation + Vector3.Transform(joint * rig.Scale, placed.Rotation);
        Vector3 best = Vector3.Zero;
        void Short(Vector3 shoulder, in HandAim hand, float length, bool leftArm)
        {
            Vector3 toward = Wrist(hand, leftArm).Wrist - shoulder;
            float beyond = toward.Length() - (length - Slack);
            if (beyond > best.Length()) best = Vector3.Normalize(toward) * beyond;
        }
        Short(Shoulder(right), mainHand, ArmLength.Main, false);
        Short(Shoulder(left), offHand, ArmLength.Off, true);
        reaching = best.Length() > MostReaching ? Vector3.Normalize(best) * MostReaching : best;
    }

    /// <summary>
    /// First each update: whether the arms are led by a clip, and which clip at what time (<see cref="ArmClip.At"/> fits an
    /// action's), or by their weapons (null), as they are until called. Clip-led arms play the clip on both arms with
    /// no reach, the look rides the main hand (<see cref="Ride"/>), and the off hand reaches its grip by its aim's
    /// <see cref="HandAim.Reach"/>. A new clip fades in over the one before by its frame's fade, and the arms fade
    /// between clip-led and weapon-led over the same seconds; <paramref name="delta"/> is the seconds since the last
    /// update, on the clock the action's time is on. Then call <see cref="Ride"/>, <see cref="Fact"/> and
    /// <see cref="Reach"/> (clip-led arms skip <see cref="Aim"/>). Throws <see cref="InvalidOperationException"/> for a
    /// clip the arms do not have (<see cref="Clips"/>).
    /// </summary>
    public void Lead(ArmClipFrame? frame, float delta)
    {
        if (frame is { } f && !clips.Contains(f.Clip))
            throw new InvalidOperationException($"clip: the arms model '{rig.Model}' and its packs have no clip '{f.Clip}'. Its clips: {string.Join(", ", clips)}.");
        // Arms whose clips hold the weapon, led from the start, have no weapon-led pose to fade from.
        lead.Advance(instance is null && main.Weapon is not null && frame is { } first ? first with { Fade = 0 } : frame, delta);
        (ride, sampled, early, drawn) = (null, null, null, null);
        if (lead.Led > 0) reaching = Vector3.Zero;
        Layer();
    }

    /// <summary>
    /// After <see cref="Lead"/>, before the arms are published: where the look is held this update (camera space), its
    /// grip point and turn. On clip-led arms it rides the main hand as the clip draws it, held by the aim's solved grip,
    /// hold and the rig's palm as a weapon-led hand holds its look, the wrist kept within the rig's range; publish the
    /// look there, and place a look held in both hands' off grip from it. Weapon-led, it is the aim's own grip and look;
    /// fading between the two, it blends them. On a rig whose clips hold the weapon at a joint of its own
    /// (<see cref="ArmJoints.Weapon"/>) it rides that joint instead. Give <see cref="Reach"/> the same main aim.
    /// </summary>
    public (Vector3 Grip, Quaternion Look) Ride(HandAim mainHand)
    {
        (ride, sampled) = (null, null);
        JointPose[]? clip = early ?? Sampled();
        early = null;
        if (clip is not { } posed) return (mainHand.Grip, mainHand.Look);
        Prepare();
        Transform placed = Placement();
        if (main.Weapon is { } joint) return RideJoint(mainHand, posed, joint, placed);
        (Vector3 wrist, Vector3 pole, Quaternion kept, WristBend bend) = ClipHand(main, posed, mainHand.Pole);
        main.Bend = bend;
        Vector3 Out(Vector3 point) => placed.Translation + Vector3.Transform(point * rig.Scale, placed.Rotation);
        Quaternion turn = Quaternion.Normalize(placed.Rotation * kept);
        (Quaternion hold, Vector3 palm) = Grasp(mainHand, false);
        Vector3 grip = Out(wrist) + Vector3.Transform(palm, turn);
        Quaternion look = Quaternion.Normalize(turn * Quaternion.Inverse(hold));
        float led = lead.Led;
        HandAim aim = mainHand with
        {
            Grip = Vector3.Lerp(mainHand.Grip, grip, led),
            Look = Quaternion.Slerp(mainHand.Look, look, led),
            Pole = Vector3.Lerp(mainHand.Pole, Out(pole), led),
        };
        ride = (aim, bend.Clamped > 0 ? (wrist, pole, kept) : null, null);
        sampled = posed;
        return (aim.Grip, aim.Look);
    }

    // The clips' pose this update; null for arms led by their weapons. The instance plays the clips as Lead laid them,
    // however many are fading. Before it exists, and while it is not drawn, the model samples what it will be drawn
    // playing: the rig's clip at its start with the playing clip laid over it as Layer lays it, so the update that publishes
    // the arms rides the pose they are then drawn in. (Clips fading under the playing one before the first Reach, which
    // only a second Lead without a Reach between makes, are left out.)
    private JointPose[]? Sampled()
    {
        if (lead.Led <= 0) return null;
        if (instance is not null)
        {
            drawn = animation.ReadJointPose(instance, drawnRoom, reachRoom);
            if (drawn is { Reported: true })
                return Kept(animation.SampleJointPose(AnimationPoseSampleRequest.OfCurrentPlayback(instance, Unplaced, false), clipRoom), clipRoom);
            // The Engine has no pose of an object that is not in the scene, and nothing of it to fade from.
            lead.Settle();
            Layer();
        }
        return lead.Playing is { } playing
            ? Kept(animation.SampleModelJointPose(new(model, rig.Clip, 0, playing.Clip, playing.Time, lead.Led * lead.Blend, true, Unplaced), clipRoom), clipRoom)
            : null;
    }

    // An answer in the room it was asked into. A product's own service may answer without using the room.
    private static JointPose[] Kept(ReadOnlyMemory<JointPose> answer, JointPose[] room)
    {
        answer.CopyTo(room);
        return room;
    }

    // The look on the clip's weapon joint. The hand is the clip's own, so what a hand reaching for the look while the
    // arms fade holds it by goes from the aim's hold to where the clip has the weapon in the hand.
    private (Vector3 Grip, Quaternion Look) RideJoint(HandAim mainHand, JointPose[] posed, uint joint, Transform placed)
    {
        main.Bend = default;
        (Vector3 grip, Quaternion look) = OnJoint(posed[joint].Model);
        Transform hand = posed[main.Hand].Model;
        Vector3 Out(Vector3 point) => placed.Translation + Vector3.Transform(point * rig.Scale, placed.Rotation);
        Quaternion turn = Quaternion.Normalize(placed.Rotation * hand.Rotation * Quaternion.Inverse(main.Frame));
        (Quaternion hold, Vector3 palm) = Grasp(mainHand, false);
        float led = lead.Led;
        HandAim aim = mainHand with
        {
            Grip = Vector3.Lerp(mainHand.Grip, grip, led),
            Look = Quaternion.Slerp(mainHand.Look, look, led),
            Pole = Vector3.Lerp(mainHand.Pole, Out(posed[main.Lower].Model.Translation), led),
        };
        ride = (aim, null, (Quaternion.Normalize(Quaternion.Slerp(hold, Quaternion.Normalize(Quaternion.Inverse(look) * turn), led)),
            Vector3.Lerp(palm, Vector3.Transform(grip - Out(hand.Translation), Quaternion.Inverse(turn)), led)));
        sampled = posed;
        return (aim.Grip, aim.Look);
    }

    // A weapon joint (model space) as a look's grip and turn (camera space).
    private (Vector3 Grip, Quaternion Look) OnJoint(Transform joint)
    {
        Transform placed = Placement();
        return (placed.Translation + Vector3.Transform(joint.Translation * rig.Scale, placed.Rotation),
            Quaternion.Normalize(placed.Rotation * joint.Rotation * HeldFrames.HalfTurn));
    }

    // A hand as the clip draws it (model space), kept within the wrist's range: its wrist, the pole its elbow bends
    // toward, its canonical frame turned back into range, and how far it was turned. The clip's elbow is the pole,
    // unless the clip holds the arm straight: then the aim's pole (camera space).
    private (Vector3 Wrist, Vector3 Pole, Quaternion Kept, WristBend Bend) ClipHand(Side side, JointPose[] posed, Vector3 aimPole)
    {
        Vector3 shoulder = posed[side.Upper].Model.Translation, wrist = posed[side.Hand].Model.Translation, elbow = posed[side.Lower].Model.Translation;
        Vector3 line = Vector3.Normalize(wrist - shoulder), bent = elbow - shoulder - line * Vector3.Dot(elbow - shoulder, line);
        if (bent.Length() < 1e-3f * Vector3.Distance(shoulder, wrist))
        {
            Transform placed = Placement();
            elbow = Vector3.Transform(aimPole - placed.Translation, Quaternion.Inverse(placed.Rotation)) / rig.Scale;
        }
        Quaternion canonical = Quaternion.Normalize(posed[side.Hand].Model.Rotation * Quaternion.Inverse(side.Frame));
        (Quaternion kept, Vector3 pole, WristBend bend) = side.Limit(posed, rig.Wrist, wrist, elbow, canonical);
        return (wrist, pole, kept, bend);
    }

    /// <summary>The arms' fact for the snapshot: the model placed so its right upper arm sits at the shoulder, facing -Z, on the viewmodel layer.</summary>
    public AppearanceFact Fact(bool shown) => new(Object, false, 0, Placement(), appearance, shown, RenderLayer.Viewmodel);

    /// <summary>
    /// Once the arms are in the published snapshot, reaches each hand for its grip with the hand turned with its look,
    /// its digits shaped as the look says and closed as given. The off hand's grip and turn are already mirrored.
    /// Clip-led arms play their clip: the main hand rides it (turned back into the wrist's range where the clip bends it
    /// past), and the off hand plays it, held in range the same way, or leaves it for its grip by its aim's <see cref="HandAim.Reach"/>.
    /// </summary>
    public void Reach(HandAim mainHand, HandAim offHand)
    {
        if (instance is null)
        {
            instance = animation.CreateInstance(new(appearance, Object));
            animation.SetPlayback(new(instance, AnimationPlaybackKind.Play, rig.Clip, AnimationLoopMode.Repeat, 1, 1, true, 0, true, 0));
            Layer();
        }
        AnimationJointPoseResult last = drawn ?? animation.ReadJointPose(instance, drawnRoom, reachRoom);
        drawn = null;
        if (last.Reported)
        {
            JointPose[] joints = Kept(last.Joints, drawnRoom);
            drawnJoints = joints;
            // A clip moves the shoulders as it acts, so the arms stay placed where they last were weapon-led.
            if (drawnLed <= 0 || upperArm is null)
            {
                upperArm = joints[main.Upper].Model.Translation;
                offUpperArm = joints[off.Upper].Model.Translation;
            }
            if (!main.Measured) main.Measure(joints, rig.Digits);
            if (!off.Measured) off.Measure(joints, rig.Digits);
            ArmLength = (main.Length(joints) * rig.Scale, off.Length(joints) * rig.Scale);
            ReadOnlyMemory<IkChainReach> reached = last.IkChains;
            float Fell(bool offHand) => reachedBy.IndexOf(offHand) is var at && at >= 0 && at < reached.Length ? reached.Span[at].Shortfall * rig.Scale : 0;
            Shortfall = (Fell(false), Fell(true));
        }
        drawnLed = lead.Led;
        Transform placed = Placement();
        Quaternion unturn = Quaternion.Inverse(placed.Rotation);
        // Camera space into the model's own space, where the IK targets and hand turns are given.
        Vector3 Into(Vector3 point) => Vector3.Transform(point - placed.Translation, unturn) / rig.Scale;
        chains.ResetWrittenCount();
        overrides.ResetWrittenCount();
        reachedBy.Clear();
        float led = lead.Led;
        for (int i = 0; i < 2; i++)
        {
            (Side side, HandAim hand) = i == 0 ? (main, mainHand) : (off, offHand);
            (Quaternion Hold, Vector3 Palm)? seat = null;
            // How far the hand leaves its clip for its aim, and its digits their clip for the look's shape.
            float weight = 1;
            if (led > 0 && side == main && ride is { } riding)
            {
                if (led >= 1)
                {
                    // Fully clip-led, the hand is the clip's, unless the clip bends its wrist past the range.
                    if (riding.Clamped is { } clamped && side.Measured)
                    {
                        chains.Write([new(side.Upper, side.Lower, side.Hand, PoseSpace.Model, clamped.Wrist, clamped.Pole, 1)]);
                        reachedBy.Add(false);
                        overrides.Write([JointOverride.Orient(side.Hand, PoseSpace.Model, Quaternion.Normalize(clamped.Canonical * side.Frame))]);
                    }
                    // Its digits too, unless the aim shapes them over the clip as a weapon-led hand's.
                    if (riding.Aim.ShapeClip && side.Measured)
                        side.Close(overrides, rig, arms.Hands, riding.Aim.Shape ?? riding.Aim.Solved?.Shape, riding.Aim.Closure);
                    continue;
                }
                (hand, seat) = (riding.Aim, riding.Seat);
            }
            else if (led > 0 && side == off)
            {
                weight = 1 + (Math.Clamp(hand.Reach, 0, 1) - 1) * led;
                // A hand that plays its clip bends its wrist as the clip does, turned back into the wrist's range where
                // the clip bends it past; its reach for its grip goes on from there by its weight.
                WristBend played = default;
                if (side.Weapon is null && sampled is { } clipped && side.Measured)
                {
                    (Vector3 wrist, Vector3 swung, Quaternion kept, played) = ClipHand(side, clipped, hand.Pole);
                    if (played.Clamped > 0)
                    {
                        chains.Write([new(side.Upper, side.Lower, side.Hand, PoseSpace.Model, wrist, swung, 1)]);
                        reachedBy.Add(false);
                        overrides.Write([JointOverride.Orient(side.Hand, PoseSpace.Model, Quaternion.Normalize(kept * side.Frame))]);
                    }
                }
                if (weight <= 0)
                {
                    side.Bend = played;
                    continue;
                }
            }
            float shaping = side == main ? (hand.ShapeClip ? 1 : 1 - led) : weight;
            (Quaternion hold, Vector3 palm) = seat ?? Grasp(hand, side.Left);
            Quaternion turn = Quaternion.Normalize(hand.Look * hold);
            Vector3 grip = Into(hand.Grip), pole = Into(hand.Pole);
            palm /= rig.Scale;
            // The hand's canonical frame in the model's space, kept within the wrist's range of the forearm the reach
            // draws. A hand turned back keeps its palm on the grip, so its wrist moves and the forearm with it: the range
            // is taken again from the forearm that reaches there until the wrist settles, and the reach is solved to
            // the wrist the range was last taken at.
            Quaternion canonical = Quaternion.Normalize(unturn * turn);
            Vector3 target = grip - Vector3.Transform(palm, canonical);
            if (side.Measured && (sampled ?? drawnJoints) is { } posed)
            {
                (Quaternion kept, Vector3 swung, WristBend bend) = side.Limit(posed, rig.Wrist, target, pole, canonical);
                WristBend asked = bend;
                for (int pass = 0; pass < MostSettling && bend.Clamped > 0; pass++)
                {
                    Vector3 next = grip - Vector3.Transform(palm, kept);
                    if (Vector3.Distance(next, target) * rig.Scale < Settled) break;
                    target = next;
                    (kept, swung, bend) = side.Limit(posed, rig.Wrist, target, pole, canonical);
                }
                // A hand fading to a clip that holds the weapon goes to the clip's own hand, which no range is put on.
                float clip = side == main && side.Weapon is not null ? led : 0;
                if (clip > 0)
                {
                    (kept, swung) = (Quaternion.Slerp(kept, canonical, clip), Vector3.Lerp(swung, pole, clip));
                    target = grip - Vector3.Transform(palm, kept);
                }
                (canonical, pole, side.Bend) = (kept, swung, bend with { Flexion = asked.Flexion, Ulnar = asked.Ulnar, Roll = asked.Roll });
            }
            chains.Write([new(side.Upper, side.Lower, side.Hand, PoseSpace.Model, target, pole, weight)]);
            reachedBy.Add(side == off);
            if (!side.Measured) continue;
            overrides.Write([JointOverride.Orient(side.Hand, PoseSpace.Model, Quaternion.Normalize(canonical * side.Frame), weight)]);
            if (shaping > 0)
                side.Close(overrides, rig, arms.Hands, hand.Shape ?? hand.Solved?.Shape, hand.Closure, shaping);
        }
        animation.SetPose(new(instance, chains.WrittenMemory, overrides.WrittenMemory, twists));
    }

    // The clips over the rig's: those fading out at their held times and shares, bottom first, then the playing one over
    // them, as far as the arms are clip-led. Lead lays them for the update, so Ride samples what is drawn. Weapon-led
    // arms lay none.
    private void Layer()
    {
        if (instance is null || (lead.Led <= 0 && !layered)) return;
        layers.Clear();
        if (lead.Led > 0 && lead.Playing is { } playing)
        {
            foreach ((string clip, float time, float weight) in lead.Under) layers.Override((uint)Array.IndexOf(clips, clip), time, lead.Led * weight);
            layers.Override((uint)Array.IndexOf(clips, playing.Clip), playing.Time, lead.Led * lead.Blend);
        }
        animation.SetLayers(layers.ToRequest(instance));
        layered = layers.Count > 0;
    }

    /// <summary>
    /// Where a hand's wrist goes to hold its grip (camera space), and how the hand's canonical frame turns: with the look,
    /// by its solved grip, else the look's own hold or else the arms', with the palm, not the wrist, on the grip. The
    /// left hand holds as the right does, mirrored. This is the hand as asked, before the wrist's range.
    /// </summary>
    public (Vector3 Wrist, Quaternion Turn) Wrist(HandAim hand, bool left)
    {
        (Quaternion turn, Vector3 palm) = Holding(hand, left);
        return (hand.Grip - Vector3.Transform(palm, turn), turn);
    }

    // How a hand's canonical frame turns to hold its grip (camera space), and the grip's offset from its hand joint in
    // that frame (metres).
    private (Quaternion Turn, Vector3 Palm) Holding(HandAim hand, bool left)
    {
        (Quaternion hold, Vector3 palm) = Grasp(hand, left);
        return (Quaternion.Normalize(hand.Look * hold), palm);
    }

    // How a hand's canonical frame turns from its look's, and the grip's offset from its hand joint in that frame (metres).
    private (Quaternion Hold, Vector3 Palm) Grasp(HandAim hand, bool left)
    {
        Quaternion hold = hand.Solved?.Hold ?? HeldFrames.Turn(hand.Hold ?? arms.Hold);
        Vector3 palm = hand.Solved?.Palm ?? rig.Palm;
        // The left hand's frame mirrors the right's, so its palm offset is the right's mirrored; its hold is the right
        // hand's mirrored too when it holds its own (mirrored) look, but given as is on a look held in both hands.
        if (left) palm = HeldFrames.Mirror(palm);
        if (left && hand.HoldMirrored) hold = HeldFrames.Mirror(hold);
        return (hold, palm);
    }

    private static Transform Unplaced => new(Vector3.Zero, Quaternion.Identity, Vector3.One);

    // Clip-led arms ride a hand before any pose is drawn: the hands are measured, and the upper arm placed, from the
    // rig's clip at its start, as a first weapon-led reach would measure them.
    private void Prepare()
    {
        if (main.Measured && off.Measured && upperArm is not null) return;
        JointPose[] joints = animation.SampleModelJointPose(AnimationModelPoseSampleRequest.OfClip(model, rig.Clip, 0, Unplaced)).ToArray();
        upperArm ??= joints[main.Upper].Model.Translation;
        offUpperArm ??= joints[off.Upper].Model.Translation;
        if (!main.Measured) main.Measure(joints, rig.Digits);
        if (!off.Measured) off.Measure(joints, rig.Digits);
    }

    public void Dispose()
    {
        instance?.Dispose();
        appearance.Dispose();
        model.Dispose();
        foreach (RenderResource pack in packs) pack.Dispose();
    }

    // The model turned and scaled into camera space, its right upper arm (as last drawn weapon-led) at the arms'
    // shoulder, or its origin at the eye, carried and turned about it by the procedural layers.
    private Transform Placement()
    {
        Quaternion turn = Quaternion.Normalize(CarryTurn * HeldFrames.Turn(rig.Turn));
        Vector3 at = rig.FromEye ? Lean + reaching + Carry
            : arms.Shoulder + Lean + reaching + Carry - Vector3.Transform((upperArm ?? Vector3.Zero) * rig.Scale, turn);
        return new(at, turn, new Vector3(rig.Scale));
    }

    // One arm: its IK chain, its digit joints (index, middle, ring and little fingers, then the thumb), its forearm and
    // upper arm twist joints and their shares, the joint its clips hold a weapon at, and what is measured from the drawn model: the turn from the hand's canonical
    // frame to its joint's, each finger joint's curl axis in its own frame, and each thumb joint's turn in the hand's
    // canonical frame and its bone in its own frame.
    private sealed class Side(bool left, uint upper, uint lower, uint hand, uint[][] fingers, uint[] thumb, JointTwist[] twists, uint? weapon)
    {
        private readonly Dictionary<uint, Vector3> curls = [];
        private readonly (Quaternion Turn, Vector3 Bone)[] thumbs = new (Quaternion, Vector3)[3];

        internal bool Left => left;
        internal uint Upper => upper;
        internal uint Lower => lower;
        internal uint Hand => hand;
        internal JointTwist[] Twists => twists;
        internal uint? Weapon => weapon;
        internal bool Measured { get; private set; }
        internal Quaternion Frame { get; private set; } = Quaternion.Identity;
        internal HandShape? Clip { get; private set; }
        internal WristBend Bend { get; set; }

        internal float Length(JointPose[] joints) =>
            Vector3.Distance(joints[upper].Model.Translation, joints[lower].Model.Translation)
            + Vector3.Distance(joints[lower].Model.Translation, joints[hand].Model.Translation);

        // The knuckles are fixed to the hand, so where they sit in its frame gives the canonical frame whatever the
        // hand's turn; each finger's curl axis is taken in the joint's own frame, so it holds however the finger has
        // turned. A thumb's bones are taken as HandKnuckles reads them, so it can be aimed where a shape reads.
        internal void Measure(JointPose[] joints, DigitFrames frames)
        {
            Transform wrist = joints[hand].Model;
            Quaternion unturn = Quaternion.Inverse(wrist.Rotation);
            Vector3 Local(uint joint) => Vector3.Transform(joints[joint].Model.Translation - wrist.Translation, unturn);
            Frame = HandFrame.Measure(Local(fingers[0][0]), Local(fingers[1][0]), Local(fingers[3][0]), left);
            Quaternion canonical = Quaternion.Normalize(wrist.Rotation * Quaternion.Inverse(Frame));
            Vector3 x = Vector3.Transform(Vector3.UnitX, canonical);
            foreach (uint[] finger in fingers)
                foreach (uint joint in finger)
                    curls[joint] = frames == DigitFrames.Native ? Vector3.UnitX : Vector3.Transform(x, Quaternion.Inverse(joints[joint].Model.Rotation));
            Quaternion uncanonical = Quaternion.Inverse(canonical);
            for (int i = 0; i < 3; i++)
            {
                // The last joint's bone runs as the one before it does in that joint's own frame.
                (uint from, uint to) = i < 2 ? (thumb[i], thumb[i + 1]) : (thumb[1], thumb[2]);
                Vector3 bone = Vector3.Transform(joints[to].Model.Translation - joints[from].Model.Translation, Quaternion.Inverse(joints[from].Model.Rotation));
                thumbs[i] = (Quaternion.Normalize(uncanonical * joints[thumb[i]].Model.Rotation), Vector3.Normalize(bone));
            }
            Clip = Knuckles(joints);
            Measured = true;
        }

        // The hand's canonical frame (model space) kept within the wrist's range of the forearm the Engine's two-bone
        // solve will draw for this target and pole, and the pole to solve with. The forearm's line and the elbow's bend
        // follow from the shoulder, the bone lengths, the target and the pole as the solve finds them. The hand bends from
        // the forearm in its own frame; it rolls about the forearm from its neutral turn, the thumb toward the inside of
        // the elbow (away from its pole) and the back of the hand outward. A hand past the range first has its elbow
        // swing about the line from the shoulder to the target, up to the range's elbow, to bring the forearm under it;
        // then the bend is clamped to the range's edge and the roll back within it.
        internal (Quaternion Canonical, Vector3 Pole, WristBend Bend) Limit(JointPose[] joints, WristRange range, Vector3 target, Vector3 pole, Quaternion canonical)
        {
            const float Degenerate = 1e-6f, Margin = 1e-4f;
            Vector3 a = joints[upper].Model.Translation, elbow = joints[lower].Model.Translation;
            float l1 = Vector3.Distance(a, elbow), l2 = Vector3.Distance(elbow, joints[hand].Model.Translation), reach = Vector3.Distance(a, target);
            if (l1 < Degenerate || l2 < Degenerate || reach < Degenerate) return (canonical, pole, default);
            Vector3 along = (target - a) / reach;
            float span = l1 + l2, distance = Math.Clamp(reach, MathF.Abs(l1 - l2) + span * Margin, span * (1 - Margin));
            float cos = Math.Clamp((l1 * l1 + distance * distance - l2 * l2) / (2 * l1 * distance), -1, 1), sin = MathF.Sqrt(MathF.Max(0, 1 - cos * cos));
            Vector3 OffAxis(Vector3 point) => point - a - along * Vector3.Dot(point - a, along);
            Vector3 bend = OffAxis(pole) is var p && p.Length() > Degenerate ? Vector3.Normalize(p)
                : OffAxis(elbow) is var e && e.Length() > Degenerate ? Vector3.Normalize(e) : Vector3.Normalize(Vector3.Cross(along, MathF.Abs(along.X) < .9f ? Vector3.UnitX : Vector3.UnitY));
            Vector3 end = a + along * distance;
            // The elbow's bend toward the pole once swung, and the forearm's line from the elbow to the wrist.
            (Vector3 Bend, Vector3 Forearm) Arm(float swing)
            {
                Vector3 b = Vector3.Transform(bend, Quaternion.CreateFromAxisAngle(along, swing * Radians));
                return (b, Vector3.Normalize(end - (a + (along * cos + b * sin) * l1)));
            }
            // The forearm's line in the hand's frame lies along +Y with the wrist straight, toward the back (+Z) when the
            // hand flexes and toward the little finger's side when it bends toward the thumb. The roll is the thumb's turn
            // about the forearm from the inside of the elbow, toward the back of the hand (supination on either hand).
            float sideways = left ? -1 : 1;
            Vector3 thumb = new(-sideways, 0, 0);
            (float Flexion, float Ulnar, float Roll) Angles(Quaternion hand, (Vector3 Bend, Vector3 Forearm) arm)
            {
                Vector3 f = Vector3.Transform(arm.Forearm, Quaternion.Inverse(hand));
                Vector3 inside = -arm.Bend - arm.Forearm * Vector3.Dot(-arm.Bend, arm.Forearm), toward = Vector3.Transform(thumb, hand);
                toward -= arm.Forearm * Vector3.Dot(toward, arm.Forearm);
                float roll = inside.Length() > Degenerate && toward.Length() > Degenerate
                    ? MathF.Atan2(Vector3.Dot(Vector3.Cross(inside, toward), arm.Forearm) * sideways, Vector3.Dot(inside, toward)) / Radians : 0;
                return (MathF.Atan2(f.Z, f.Y) / Radians, -MathF.Asin(Math.Clamp(f.X * sideways, -1, 1)) / Radians, roll);
            }
            float Past((float Flexion, float Ulnar, float Roll) bent) =>
                new Vector3(MathF.Max(0, bent.Flexion - range.Flexion) + MathF.Max(0, -bent.Flexion - range.Extension),
                    MathF.Max(0, bent.Ulnar - range.Ulnar) + MathF.Max(0, -bent.Ulnar - range.Radial), MathF.Max(0, MathF.Abs(bent.Roll) - range.Roll)).Length();
            float PastAt(float swing) => Past(Angles(canonical, Arm(swing)));
            (float Flexion, float Ulnar, float Roll) asked = Angles(canonical, Arm(0));
            float swung = 0;
            if (Past(asked) > 0 && range.Elbow > 0)
            {
                // The least swing either way that brings the hand into range, refined between steps so the elbow moves
                // smoothly as the hand does; else the swing that leaves it least past, when that gains a worthwhile turn.
                const int Steps = 12;
                const float Worthwhile = .5f;
                float least = Past(asked);
                for (int i = 1; i <= Steps && least > 0; i++)
                    for (float sign = 1; sign >= -1; sign -= 2)
                    {
                        float at = sign * range.Elbow * i / Steps, past = PastAt(at);
                        if (past <= 0)
                        {
                            float inside = at, outside = sign * range.Elbow * (i - 1) / Steps;
                            for (int r = 0; r < 8; r++)
                            {
                                float mid = (inside + outside) / 2;
                                if (PastAt(mid) <= 0) inside = mid; else outside = mid;
                            }
                            (swung, least) = (inside, 0);
                            break;
                        }
                        if (past < least - (swung == 0 ? Worthwhile : 0)) (swung, least) = (at, past);
                    }
            }
            var arm = Arm(swung);
            // The bend clamped in the hand's frame: the hand turned the least that brings the forearm's line there.
            (float flexion, float ulnar, _) = Angles(canonical, arm);
            float keptFlexion = Math.Clamp(flexion, -range.Extension, range.Flexion), keptUlnar = Math.Clamp(ulnar, -range.Radial, range.Ulnar);
            Quaternion kept = canonical;
            if (keptFlexion != flexion || keptUlnar != ulnar)
            {
                float x = -MathF.Sin(keptUlnar * Radians) * sideways, rest = MathF.Cos(keptUlnar * Radians);
                Vector3 inRange = new(x, rest * MathF.Cos(keptFlexion * Radians), rest * MathF.Sin(keptFlexion * Radians));
                kept = Quaternion.Normalize(canonical * Arc(inRange, Vector3.Normalize(Vector3.Transform(arm.Forearm, Quaternion.Inverse(canonical)))));
            }
            // Then the roll, about the forearm, which leaves the bend as it is.
            float roll = Angles(kept, arm).Roll, keptRoll = Math.Clamp(roll, -range.Roll, range.Roll);
            if (keptRoll != roll) kept = Quaternion.Normalize(Quaternion.CreateFromAxisAngle(arm.Forearm, (keptRoll - roll) * sideways * Radians) * kept);
            float dot = MathF.Min(1, MathF.Abs(Quaternion.Dot(kept, canonical)));
            return (kept, swung != 0 ? a + arm.Bend : pole, new(asked.Flexion, asked.Ulnar, asked.Roll, 2 * MathF.Acos(dot) / Radians, swung));
        }

        internal HandShape Knuckles(JointPose[] joints) =>
            HandKnuckles.Read(joints, Quaternion.Normalize(joints[hand].Model.Rotation * Quaternion.Inverse(Frame)), fingers, thumb, left);

        // Each digit joint's turn over the clip, by its share: the rig's grip (to the canonical holding pose), the look's shape, then
        // the closure toward the arms' close at 1 or open at -1. Opening blends the shape toward the open bend, so a
        // shaped finger never bends back past it; squeezing adds to the shape. Curls are negative turns about the curl
        // axis (toward the palm). Each thumb bone is aimed where its clip's [curl, swing] plus the added ones put it in
        // the hand's canonical frame (swing mirrored on the left), so the drawn thumb reads as asked whatever its
        // joints' own frames.
        internal void Close(ArrayBufferWriter<JointOverride> into, ArmRig rig, ArmDigits digits, HandShape? shape, float closure, float share = 1)
        {
            DigitBend bend = closure > 0 ? digits.Close : digits.Open;
            HandShape grip = left ? rig.Grip.Off ?? rig.Grip.Main : rig.Grip.Main;
            float weight = MathF.Abs(closure), side = left ? -1 : 1;
            float Bend(float shaped, float target) => closure < 0 ? shaped * (1 - weight) + target * weight : shaped + target * weight;
            for (int f = 0; f < fingers.Length; f++)
                for (int i = 0; i < 3; i++)
                {
                    float curl = grip.Fingers[f][i] + Bend(shape?.Fingers[f][i] ?? 0, bend.Fingers[i]);
                    if (curl != 0) into.Write([JointOverride.AddLocalRotation(fingers[f][i], Quaternion.CreateFromAxisAngle(curls[fingers[f][i]], -curl * Radians), share)]);
                }
            Span<Vector2> added = stackalloc Vector2[3];
            for (int i = 0; i < 3; i++)
                added[i] = new(grip.Thumb[i][0] + Bend(shape?.Thumb[i][0] ?? 0, bend.Thumb[i][0]), grip.Thumb[i][1] + Bend(shape?.Thumb[i][1] ?? 0, bend.Thumb[i][1]));
            if (Clip is not { } clip || added.IndexOfAnyExcept(Vector2.Zero) < 0) return;
            // A joint's angles are its bone's from the bone before, so each bone's rise and swing in the canonical
            // frame are the sums down the thumb; `moved` is how far the joints above have turned it (canonical frame).
            float rise = 0, swing = 0;
            Quaternion moved = Quaternion.Identity;
            for (int i = 0; i < 3; i++)
            {
                rise += (clip.Thumb[i][0] + added[i].X) * Radians;
                swing += (clip.Thumb[i][1] + added[i].Y) * Radians * side;
                Vector3 aim = new(-MathF.Cos(rise) * MathF.Sin(swing), MathF.Cos(rise) * MathF.Cos(swing), -MathF.Sin(rise));
                Quaternion placed = Quaternion.Normalize(moved * thumbs[i].Turn);
                Quaternion arc = Arc(Vector3.Transform(thumbs[i].Bone, placed), aim);
                moved = Quaternion.Normalize(arc * moved);
                into.Write([JointOverride.AddLocalRotation(thumb[i], Quaternion.Normalize(Quaternion.Inverse(placed) * arc * placed), share)]);
            }
        }

        // The shortest turn from one unit direction to another.
        private static Quaternion Arc(Vector3 from, Vector3 to)
        {
            float dot = Vector3.Dot(from, to);
            if (dot < -0.9999f)
            {
                Vector3 across = Vector3.Cross(from, MathF.Abs(from.X) < 0.9f ? Vector3.UnitX : Vector3.UnitY);
                return Quaternion.CreateFromAxisAngle(Vector3.Normalize(across), MathF.PI);
            }
            return Quaternion.Normalize(new Quaternion(Vector3.Cross(from, to), 1 + dot));
        }
    }
}

/// <summary>
/// How a wrist was asked to bend from its forearm on a reach (degrees), with the elbow at its pole: toward the palm
/// (<see cref="Flexion"/>, negative toward the back of the hand), toward the little finger (<see cref="Ulnar"/>, negative
/// toward the thumb) and rolled about the forearm from its neutral turn, the thumb toward the inside of the elbow
/// (<see cref="Roll"/>, positive turning the palm up: supination); how far the hand was turned back to stay in range
/// (<see cref="Clamped"/>, 0 for a hand in range) and how far the elbow swung from its pole toward it
/// (<see cref="Elbow"/>).
/// </summary>
public readonly record struct WristBend(float Flexion, float Ulnar, float Roll, float Clamped, float Elbow);
