using System.Numerics;
using System.Text.Json;
using System.Text.Json.Nodes;
using Rusty.Engine;
using Rusty.Engine.FirstPerson;
using Rusty.Engine.Testing;
using static Checks;

// The standard rigs' descriptions against the contracts they restate, then both rigs posed by the Engine's own services
// on skeletons made here.
Skeleton body = new("humanoid-v2.json"), view = new("first-person-v1.json");
DescriptionsAreTheContracts();
RolledLimbsTurnTheirTwistsBack();
ClipsPlayFromTheEyeWithTheWeaponOnItsJoint();
TheOffHandLeavesItsClipForAGrip();
WeaponsAndModesFadeWithoutAPop();
ArmsWithoutTheNewJointsAreDrawnAsBefore();
AnUpdateOfTheArmsMakesNoGarbage();
ArmsOutOfTheSceneCarryOn();
Console.WriteLine("standard rigs exercises passed");

void DescriptionsAreTheContracts()
{
    Require(Ue5HumanoidRig.Joints.SequenceEqual(body.Names), "the full-body rig's joints are not the contract's");
    Require(Ue5FirstPersonRig.Joints.SequenceEqual(view.Names), "the first-person rig's joints are not the contract's");
    Require(Ue5HumanoidRig.FaceMorphs.SequenceEqual(body.Contract.GetProperty("faceMorphTargets").EnumerateArray().Select(m => m.GetString())), "the face's morph targets are not the contract's");
    Require(Ue5HumanoidRig.Twists.ToHashSet().SetEquals(Chains(body)), "the full-body rig's twists are not the contract's");
    Require(Ue5FirstPersonRig.Twists.Count == 8 && Ue5FirstPersonRig.Twists.ToHashSet().SetEquals(Chains(view)), "the first-person rig's twists are not the contract's");
    ArmRig arms = Ue5FirstPersonRig.Arms("arms.glb", "idle");
    Require(!arms.Problems().Any(), $"the arms' profile has problems: {string.Join(", ", arms.Problems())}");
    IEnumerable<RigTwist> armTwists = new[] { arms.Main, arms.Off }.SelectMany(arm =>
        arm.UpperTwist.Select(t => new RigTwist(t.Joint, arm.Upper, arm.Lower, t.Share, JointTwistKind.Counter))
            .Concat(arm.Twist.Select(t => new RigTwist(t.Joint, arm.Lower, arm.Hand, t.Share, JointTwistKind.Follow))));
    Require(armTwists.ToHashSet().SetEquals(Chains(view)), "the first-person arms' twists are not the contract's");
    foreach (RigHand hand in new[] { Ue5HumanoidRig.LeftHand, Ue5HumanoidRig.RightHand })
        Require(hand.Fingers.SelectMany(f => f).Concat(hand.Thumb).Concat(hand.Palm).All(body.Names.Contains), "a hand names a joint the contract lacks");
}

static IEnumerable<RigTwist> Chains(Skeleton skeleton) => skeleton.Contract.GetProperty("twistChains").EnumerateArray().SelectMany(chain =>
{
    string limb = chain.GetProperty("limb").GetString()!, driver = chain.GetProperty("driver").GetString()!;
    bool counter = chain.GetProperty("mode").GetString() == "proximal_counter";
    // A counter chain's line runs to the limb's next joint, which the contract leaves to its name.
    string to = counter ? limb.Replace("upperarm", "lowerarm").Replace("thigh", "calf") : driver;
    return chain.GetProperty("outputs").EnumerateArray().Select(output => new RigTwist(output.GetProperty("bone").GetString()!, limb, to,
        output.GetProperty("share").GetSingle(), counter ? JointTwistKind.Counter : JointTwistKind.Follow));
});

// A body whose upper arms, thighs, hands and feet are rolled over its clip: the Engine turns all sixteen twist joints by
// their shares of what was added, and no limb moves for it.
void RolledLimbsTurnTheirTwistsBack()
{
    const float Roll = 80, EndRoll = 50;
    Dictionary<string, Func<float, Skeleton.Pose>> clips = new() { ["stand"] = _ => body.Rest() };
    using EngineTestHost host = EngineTestHost.Create(new() { Content = new Dictionary<string, ReadOnlyMemory<byte>> { ["body.glb"] = body.Model("hand_r", clips) } });
    host.Call(engine =>
    {
        using RenderResource model = engine.Animation.OpenAnimatedMesh(new("body.glb"));
        AnimationJointInfo[] joints = engine.Animation.ReadJoints(model).ToArray();
        using Appearance appearance = engine.Animation.CreateAnimatedMeshAppearance(new(model));
        using AnimationInstance instance = engine.Animation.CreateInstance(new(appearance, 1));
        uint At(string name) => AnimationJoints.IndexOf(joints, name);
        RigLimb[] limbs = [Ue5HumanoidRig.LeftArm, Ue5HumanoidRig.RightArm, Ue5HumanoidRig.LeftLeg, Ue5HumanoidRig.RightLeg];
        JointPose[] Sample() => engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfClip(instance, "stand", 0, Unplaced)).ToArray();
        JointPose[] rest = Sample();
        List<JointOverride> turns = [];
        foreach (RigLimb limb in limbs)
        {
            turns.Add(JointOverride.AddLocalRotation(At(limb.Upper), Quaternion.CreateFromAxisAngle(Line(rest, At(limb.Upper), At(limb.Lower)), Radians(Roll))));
            Quaternion end = Local(rest, At(limb.Lower), At(limb.End));
            turns.Add(JointOverride.LocalRotation(At(limb.End), Quaternion.CreateFromAxisAngle(Line(rest, At(limb.Lower), At(limb.End)), Radians(EndRoll)) * end));
        }
        engine.Animation.SetPose(new(instance, ReadOnlyMemory<TwoBoneIk>.Empty, turns.ToArray()));
        JointPose[] without = Sample();
        engine.Animation.SetPose(new(instance, ReadOnlyMemory<TwoBoneIk>.Empty, turns.ToArray(), RigTwist.Resolve(joints, Ue5HumanoidRig.Twists)));
        JointPose[] posed = Sample();
        foreach (RigTwist twist in Ue5HumanoidRig.Twists)
        {
            float roll = twist.Share * (twist.Kind == JointTwistKind.Counter ? Roll : EndRoll);
            Quaternion expected = Quaternion.CreateFromAxisAngle(Line(rest, At(twist.From), At(twist.To)), Radians(roll)) * Local(rest, At(twist.From), At(twist.Joint));
            float off = Apart(Local(posed, At(twist.From), At(twist.Joint)), expected);
            Require(off < 0.1f, $"{twist.Joint} is {off} degrees from its share of the roll");
        }
        foreach (string name in limbs.SelectMany(limb => new[] { limb.Upper, limb.Lower, limb.End }))
            Require(Apart(posed[At(name)].Model.Rotation, without[At(name)].Model.Rotation) < 0.05f
                && Vector3.Distance(posed[At(name)].Model.Translation, without[At(name)].Model.Translation) < 1e-4f, $"{name} moved for the twists");
    });
}

// Clips made for the arms: the right arm swings, its shoulder slides, and the weapon joint and the left hand's go with
// their hands as a solved clip has them; the camera nods.
Dictionary<string, Func<float, Skeleton.Pose>> Clips(float swing) => new()
{
    [swing > 0 ? "slash" : "idle"] = t =>
    {
        Skeleton.Pose pose = view.Rest();
        pose.Turn("upperarm_r", Quaternion.CreateFromYawPitchRoll(0.3f + swing * t, 0.2f, 0.4f * t));
        pose.Turn("lowerarm_r", Quaternion.CreateFromAxisAngle(Vector3.UnitZ, 0.9f + 0.3f * t));
        pose.Turn("hand_r", Quaternion.CreateFromAxisAngle(Vector3.UnitX, 0.5f * t));
        pose.Turn("lowerarm_l", Quaternion.CreateFromAxisAngle(Vector3.UnitZ, 0.7f));
        (Quaternion turn, Vector3 at) = pose["upperarm_r"];
        pose["upperarm_r"] = (turn, at + new Vector3(0.02f, -0.01f, 0.03f) * (1 + t));
        foreach (string side in new[] { "r", "l" })
        {
            (Quaternion hand, Vector3 wrist) = pose.World($"hand_{side}");
            pose[$"weapon_{side}"] = (Quaternion.Normalize(hand * HandToWeapon()), wrist + Vector3.Transform(GripInHand(), hand));
        }
        pose["camera"] = (Quaternion.CreateFromAxisAngle(Vector3.UnitX, 0.1f * t), new Vector3(0, 0.02f * t, 0));
        return pose;
    },
};

static Quaternion HandToWeapon() => Quaternion.CreateFromYawPitchRoll(0.4f, -0.7f, 1.2f);
static Vector3 GripInHand() => new(-0.08f, 0.02f, 0.03f);

static JsonObject Extras(string joint, Vector3 at, Quaternion turn, float scale) => new()
{
    ["firstPerson"] = new JsonObject
    {
        ["weapon"] = new JsonObject
        {
            ["joint"] = joint,
            ["mount"] = new JsonObject { ["position"] = new JsonArray(at.X, at.Y, at.Z), ["quaternion"] = new JsonArray(turn.X, turn.Y, turn.Z, turn.W), ["scale"] = scale },
        },
    },
};

(EngineTestHost Host, ArmRig Rig, WeaponMount[] Mounts) Armed()
{
    WeaponMount[] mounts = [new("weapon_r", new(0.01f, 0.02f, -0.3f), new(0, -1, 0, 0), 1), new("weapon_r", new(0, 0.1f, 0.05f), Quaternion.CreateFromYawPitchRoll(0, 1.1f, 0), 1.4f)];
    Dictionary<string, ReadOnlyMemory<byte>> content = new()
    {
        ["arms.glb"] = view.Model("hand_r"),
        ["rifle.glb"] = view.Pack(Clips(0), Extras("weapon_r", mounts[0].Position, mounts[0].Turn, mounts[0].Scale)),
        ["sword.glb"] = view.Pack(Clips(0.8f), Extras("weapon_r", mounts[1].Position, mounts[1].Turn, mounts[1].Scale)),
    };
    return (EngineTestHost.Create(new() { Content = content }), Ue5FirstPersonRig.Arms("arms.glb", "idle", new ArmClipPack("rifle.glb", "fixture", "CC0"), new("sword.glb", "fixture", "CC0")), mounts);
}

// Where the rig's own space lies in the camera's: turned half round about +Y at the eye.
static Vector3 Seen(Vector3 rig) => new(-rig.X, rig.Y, -rig.Z);

// What the game writes: Lead, Ride, Fact and the weapon at its mount, then Reach. The weapon is drawn at the clip's joint
// by the mount its clip file gives, the joints where the clip puts them with their slides, and the hand on the weapon.
void ClipsPlayFromTheEyeWithTheWeaponOnItsJoint()
{
    (EngineTestHost host, ArmRig rig, WeaponMount[] mounts) = Armed();
    using (host)
    {
        FirstPersonArms? arms = null;
        Watched watched = new();
        try
        {
            host.Call(engine =>
            {
                arms = new(watched.Over(engine.Animation), engine.Content, HeldArms.Clips, rig, 1);
                Require(arms.Mount("idle") is { } rifle && Same(rifle, mounts[0]), $"the rifle's mount reads {arms.Mount("idle")}");
                Require(arms.Mount("slash") is { } sword && Same(sword, mounts[1]), $"the sword's mount reads {arms.Mount("slash")}");
            });
            foreach ((string clip, float swing) in new[] { ("idle", 0f), ("slash", 0.8f) })
                for (int key = 0; key < Skeleton.Keys; key += 6)
                {
                    float t = key / (float)(Skeleton.Keys - 1);
                    Skeleton.Pose made = Clips(swing)[clip](t);
                    (Quaternion turn, Vector3 at) = made.World("weapon_r");
                    WeaponMount mount = mounts[swing > 0 ? 1 : 0];
                    (Vector3 Grip, Quaternion Look) held = default;
                    host.Update(1, (engine, _) =>
                    {
                        // The first frame has a clip's usual fade in, but nothing to fade from: the weapon starts where the clip has it.
                        arms!.Lead(new(clip, t, Fade: swing == 0 && key == 0 ? 0.15f : 0), 1 / 60f);
                        (Vector3 move, Quaternion nod) = arms.Camera;
                        (Quaternion camera, Vector3 eye) = made.World("camera");
                        Require(Vector3.Distance(move, Seen(eye)) < 1e-4f && MathF.Abs(Apart(nod, Quaternion.Identity) - Apart(camera, Quaternion.Identity)) < 0.05f
                            && Vector3.Distance(Vector3.Transform(-Vector3.UnitZ, nod), Seen(Vector3.Transform(Vector3.UnitZ, camera))) < 1e-3f, $"{clip} at {t}: the camera moves by {move}, {nod}");
                        held = arms.Ride(HandAim.Clip);
                        Transform weapon = mount.Place(held);
                        Vector3 tip = new(0.1f, 0.2f, 0.7f);
                        Vector3 expected = Seen(at + Vector3.Transform(mount.Position + Vector3.Transform(tip * mount.Scale, mount.Turn), turn));
                        Vector3 drawn = weapon.Translation + Vector3.Transform(tip * weapon.Scale, weapon.Rotation);
                        Require(Vector3.Distance(drawn, expected) < 1e-3f, $"{clip} at {t}: the weapon's tip is at {drawn}, the clip has it at {expected}");
                        Require(arms.Held(offHand: true) is { } left && Vector3.Distance(left.Grip, Seen(made.World("weapon_l").At)) < 1e-4f, $"{clip} at {t}: the left weapon is not at its joint");
                        engine.Graphics.PublishSnapshot(new AppearanceFact[] { arms.Fact(true) });
                        arms.Reach(HandAim.Clip, HandAim.Clip);
                    });
                    host.Update(0, (engine, _) =>
                    {
                        JointPose[] drawn = Drawn(engine, watched);
                        AnimationJointInfo[] joints = Joints(engine);
                        foreach (string name in new[] { "upperarm_r", "upperarm_twist_01_r", "lowerarm_r", "hand_r", "index_03_r", "hand_l", "weapon_r", "ball_l" })
                        {
                            Transform joint = drawn[AnimationJoints.IndexOf(joints, name)].World;
                            (Quaternion made_, Vector3 place) = made.World(name);
                            Require(Vector3.Distance(joint.Translation, Seen(place)) < 1e-3f, $"{clip} at {t}: {name} is drawn at {joint.Translation}, the clip has it at {Seen(place)}");
                            Require(Apart(joint.Rotation, HalfTurn * made_) < 0.1f, $"{clip} at {t}: {name} is drawn turned {Apart(joint.Rotation, HalfTurn * made_)} degrees from the clip");
                        }
                    });
                }
            // Moved as a whole, the weapon goes with the arms.
            host.Update(1, (engine, _) =>
            {
                arms!.Lead(new("idle", 0, Fade: 0), 0.1f);
                Vector3 still = arms.Ride(HandAim.Clip).Grip;
                arms.Carry = new(0.03f, -0.02f, 0.01f);
                arms.CarryTurn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.2f);
                arms.Lead(new("idle", 0, Fade: 0), 0);
                Vector3 carried = arms.Ride(HandAim.Clip).Grip;
                Require(Vector3.Distance(carried, Vector3.Transform(still, arms.CarryTurn) + arms.Carry) < 1e-4f, "a carry does not move the weapon about the eye");
                engine.Graphics.PublishSnapshot(ReadOnlySpan<AppearanceFact>.Empty);
            });
        }
        finally
        {
            host.Call(_ => arms?.Dispose());
        }
    }
}

// An off hand sent to a grip leaves its clip for it, its arm's twists with it, while the main hand plays its clip.
void TheOffHandLeavesItsClipForAGrip()
{
    (EngineTestHost host, ArmRig rig, _) = Armed();
    using (host)
    {
        FirstPersonArms? arms = null;
        Watched watched = new();
        try
        {
            host.Call(engine => arms = new(watched.Over(engine.Animation), engine.Content, HeldArms.Clips, rig, 1));
            HandAim reach = new(new(-0.1f, -0.25f, -0.3f), Quaternion.CreateFromYawPitchRoll(0.3f, 0.2f, 1f), Vector3.Zero, 0, new(-0.9f, -0.1f, -0.1f));
            for (int i = 0; i < 3; i++)
                host.Update(1, (engine, _) =>
                {
                    arms!.Lead(new("idle", 0, Fade: 0), 0.1f);
                    arms.Ride(HandAim.Clip);
                    engine.Graphics.PublishSnapshot(new AppearanceFact[] { arms.Fact(true) });
                    arms.Reach(HandAim.Clip, reach);
                });
            host.Update(0, (engine, _) =>
            {
                JointPose[] drawn = Drawn(engine, watched);
                AnimationJointInfo[] joints = Joints(engine);
                uint At(string name) => AnimationJoints.IndexOf(joints, name);
                using RenderResource model = engine.Animation.OpenAnimatedMesh(new("arms.glb"));
                JointPose[] clip = engine.Animation.SampleModelJointPose(AnimationModelPoseSampleRequest.OfClip(model, "idle", 0, Unplaced)).ToArray();
                Require(watched.Pose.Twists.ToArray().ToHashSet().SetEquals(RigTwist.Resolve(joints, [.. Chains(view)])), "the arms do not send the rig's twists");
                // A reach swings the upper arm and the hand is rolled with its look, so the forearm's twists are what turn.
                Vector3 line = Line(clip, At("lowerarm_l"), At("hand_l"));
                Quaternion change = Local(drawn, At("lowerarm_l"), At("hand_l")) * Quaternion.Inverse(Local(clip, At("lowerarm_l"), At("hand_l")));
                float roll = 2 * MathF.Atan2(Vector3.Dot(new(change.X, change.Y, change.Z), line), change.W);
                roll -= MathF.Tau * MathF.Round(roll / MathF.Tau);
                Require(MathF.Abs(roll) > Radians(10), $"the reach rolled the hand by only {roll} radians");
                Quaternion twist = Quaternion.CreateFromAxisAngle(line, 0.8f * roll) * Local(clip, At("lowerarm_l"), At("lowerarm_twist_01_l"));
                Require(Apart(Local(drawn, At("lowerarm_l"), At("lowerarm_twist_01_l")), twist) < 0.1f, "the forearm's twist does not take its share of the hand's roll");
                Require(Apart(drawn[At("hand_r")].Model.Rotation, clip[At("hand_r")].Model.Rotation) < 0.05f, "the main hand left its clip");
                Require(Vector3.Distance(drawn[At("hand_l")].World.Translation, reach.Grip) < 0.005f, $"the off hand is {Vector3.Distance(drawn[At("hand_l")].World.Translation, reach.Grip)} m from its grip");
                engine.Graphics.PublishSnapshot(ReadOnlySpan<AppearanceFact>.Empty);
            });
        }
        finally
        {
            host.Call(_ => arms?.Dispose());
        }
    }
}

// Clip to clip and clip to a weapon held without one and back: no step moves the weapon or the hand more than the fade
// itself would.
void WeaponsAndModesFadeWithoutAPop()
{
    const float Step = 1 / 60f, Most = 0.06f, MostTurn = 45;
    (EngineTestHost host, ArmRig rig, _) = Armed();
    using (host)
    {
        FirstPersonArms? arms = null;
        Watched watched = new();
        try
        {
            host.Call(engine => arms = new(watched.Over(engine.Animation), engine.Content, HeldArms.Clips, rig, 1));
            HandAim aim = new(new(0.25f, -0.7f, 0.1f), Quaternion.Identity, Vector3.Zero, 0, new(0.6f, -0.9f, 0), Reach: 0);
            Vector3? lastGrip = null, lastHand = null;
            (Quaternion Turn, float Led)? last = null;
            for (int i = 0; i < 90; i++)
            {
                ArmClipFrame? frame = i < 20 ? new("idle", 0.2f) : i < 40 ? new("slash", 0.5f) : i < 65 ? null : new ArmClipFrame("idle", 0.2f);
                Vector3 grip = default;
                host.Update(1, (engine, _) =>
                {
                    arms!.Lead(frame, Step);
                    (grip, Quaternion look) = arms.Ride(aim);
                    engine.Graphics.PublishSnapshot(new AppearanceFact[] { arms.Fact(true) });
                    arms.Reach(aim, aim with { Grip = HeldFrames.Mirror(aim.Grip), Pole = HeldFrames.Mirror(aim.Pole) });
                });
                (Vector3 hand, Quaternion turn, _) = host.Update(0, (engine, _) => Drawn(engine, watched)[AnimationJoints.IndexOf(Joints(engine), "hand_r")].World);
                if (lastGrip is { } was) Require(Vector3.Distance(was, grip) < Most, $"the weapon jumps {Vector3.Distance(was, grip)} m at update {i}");
                if (lastHand is { } before) Require(Vector3.Distance(before, hand) < Most, $"the hand jumps {Vector3.Distance(before, hand)} m at update {i}");
                // Where a fade leaves the clip or comes to it, the hand is turned as the clip has it on the weapon.
                float led = arms!.Clip.Led;
                if (last is { } one && one.Led == 1 != (led == 1)) Require(Apart(one.Turn, turn) < MostTurn, $"the hand turns {Apart(one.Turn, turn)} degrees as it leaves or meets its clip, at update {i}");
                (lastGrip, lastHand, last) = (grip, hand, (turn, led));
            }
            host.Call(engine => engine.Graphics.PublishSnapshot(ReadOnlySpan<AppearanceFact>.Empty));
        }
        finally
        {
            host.Call(_ => arms?.Dispose());
        }
    }
}

// A profile that names none of the new joints, as the older arms' do, sends the pose it always has.
void ArmsWithoutTheNewJointsAreDrawnAsBefore()
{
    ArmRig rig = Ue5FirstPersonRig.Arms("arms.glb", "idle");
    ArmJoints old = new(rig.Main.Upper, rig.Main.Lower, rig.Main.Hand, rig.Main.Fingers, rig.Main.Thumb);
    Require(old.UpperTwist.Length == 0 && old.Weapon is null, "a new arm names twists or a weapon joint of its own");
    Require(new ArmRig("arms.glb", "idle", default, old, old, DigitFrames.Native, default, new(HandShape.None)) is { FromEye: false, Camera: null }, "a new profile hangs from the eye");
    Require(new JointTwist(1, 2, 3, 0.5f).Kind == JointTwistKind.Follow, "a twist of four values follows no longer");
    Require(!rig.SameDrawing(rig with { FromEye = false }) && !rig.Main.Same(rig.Main with { Weapon = null }), "profiles that draw otherwise count as the same");
}

// Arms that hold by more than their clips: a shoulder, a hold past what a wrist bends, and digits that close and open.
static HeldArms Holding() => new(new(0.2f, -0.25f, 0), new(0.6f, -0.9f, 0), new(10, 20, 120),
    new(new([40, 50, 30], [[10, 5], [20, 0], [15, 0]]), new([-20, -10, -5], [[-5, 0], [0, 0], [0, 0]]), HandShape.None));

// Once warm, the calls of an update make no memory, however the arms are led: clips that come round, clips that cut each
// other short, hands that reach and close, and the fades between.
void AnUpdateOfTheArmsMakesNoGarbage()
{
    const float Step = 1 / 60f;
    const int Warm = 120, Counted = 240;
    (EngineTestHost host, ArmRig rig, _) = Armed();
    using (host)
    {
        FirstPersonArms? arms = null;
        try
        {
            host.Call(engine => arms = new(engine.Animation, engine.Content, Holding(), rig, 1));
            HandShape shape = new([[5, 10, 5], [5, 10, 5], [5, 10, 5], [5, 10, 5]], [[3, 2], [4, 0], [5, 0]]);
            SolvedGrip solved = new(shape, new(new(new(0.01f, 0.08f, -0.03f), [0.9f, 0.1f, 0.4f, 0.1f])));
            HandAim right = new(new(0.2f, -0.3f, -0.4f), Quaternion.CreateFromYawPitchRoll(0.2f, 0.3f, 0.1f), null, 0.4f, new(0.6f, -0.9f, 0), Shape: shape, ShapeClip: true);
            HandAim left = new(new(-0.2f, -0.3f, -1.4f), Quaternion.CreateFromYawPitchRoll(0.3f, 0.2f, 1f), null, -0.3f, new(-0.9f, -0.1f, -0.1f), Solved: solved);
            bool turnedBack = false;
            (string Led, Func<int, ArmClipFrame?> Frame, HandAim Right, HandAim Left)[] ways =
            [
                ("by a clip", i => new("idle", i % 40 / 40f), HandAim.Clip, HandAim.Clip),
                ("by clips that cut each other short", i => new(i / 3 % 2 == 0 ? "idle" : "slash", i % 3 / 3f), HandAim.Clip, HandAim.Clip),
                ("by a clip, the off hand at a grip", i => new("slash", i % 40 / 40f), right, left),
                ("by their weapons", _ => null, right, left),
                ("by clips and weapons in turn", i => i / 14 % 2 == 0 ? null : new("slash", 0.5f), right, left),
            ];
            AppearanceFact[] facts = new AppearanceFact[1];
            foreach ((string led, Func<int, ArmClipFrame?> frame, HandAim main, HandAim off) in ways)
            {
                Dictionary<string, long> made = [];
                for (int i = 0; i < Warm + Counted; i++)
                    host.Update(1, (engine, _) =>
                    {
                        ArmClipFrame? at = frame(i);
                        long start = GC.GetAllocatedBytesForCurrentThread();
                        arms!.Lead(at, Step);
                        long lead = GC.GetAllocatedBytesForCurrentThread();
                        Vector3 moved = arms.Camera.Move;
                        long camera = GC.GetAllocatedBytesForCurrentThread();
                        arms.Ride(main);
                        long ride = GC.GetAllocatedBytesForCurrentThread();
                        arms.Held(offHand: true);
                        long held = GC.GetAllocatedBytesForCurrentThread();
                        arms.Aim(main, off);
                        long aim = GC.GetAllocatedBytesForCurrentThread();
                        facts[0] = arms.Fact(true);
                        long fact = GC.GetAllocatedBytesForCurrentThread();
                        engine.Graphics.PublishSnapshot(facts);
                        long published = GC.GetAllocatedBytesForCurrentThread();
                        arms.Reach(main, off);
                        long reach = GC.GetAllocatedBytesForCurrentThread();
                        turnedBack |= arms.WristClamp.Main.Clamped > 0;
                        if (i < Warm) return;
                        foreach ((string call, long bytes) in new[] { ("Lead", lead - start), ("Camera", camera - lead), ("Ride", ride - camera), ("Held", held - ride),
                            ("Aim", aim - held), ("Fact", fact - aim), ("Reach", reach - published) })
                            made[call] = made.GetValueOrDefault(call) + bytes;
                    });
                Require(made.Values.All(bytes => bytes == 0), $"arms led {led} make garbage in {Counted} updates: {string.Join(", ", made.Select(call => $"{call.Key} {call.Value} bytes"))}");
            }
            Require(turnedBack, "no hand was turned back into its wrist's range");
            host.Call(engine => engine.Graphics.PublishSnapshot(ReadOnlySpan<AppearanceFact>.Empty));
        }
        finally
        {
            host.Call(_ => arms?.Dispose());
        }
    }
}

// Arms taken from the published scene, or only hidden, answer every call as if they were shown, and in the update that
// puts them back the weapon is on the joint they are drawn with, in the pose they had before.
void ArmsOutOfTheSceneCarryOn()
{
    const float Step = 1 / 60f, Close = 1e-4f, Turned = 0.1f;
    (EngineTestHost host, ArmRig rig, _) = Armed();
    using (host)
    {
        FirstPersonArms? arms = null;
        Watched watched = new();
        try
        {
            host.Call(engine => arms = new(watched.Over(engine.Animation), engine.Content, Holding(), rig, 1));
            HandAim aim = new(new(0.25f, -0.4f, -0.3f), Quaternion.Identity, Vector3.Zero, 0.5f, new(0.6f, -0.9f, 0), Reach: 0);
            ((Vector3 Grip, Quaternion Look) Ridden, Vector3 Left, Vector3 Camera) Update(ArmClipFrame? frame, bool? shown)
            {
                ((Vector3, Quaternion), Vector3, Vector3) told = default;
                host.Update(1, (engine, _) =>
                {
                    arms!.Lead(frame, Step);
                    Vector3 camera = arms.Camera.Move;
                    (Vector3, Quaternion) ridden = arms.Ride(aim);
                    told = (ridden, arms.Held(offHand: true)?.Grip ?? default, camera);
                    HandAim off = aim with { Grip = HeldFrames.Mirror(aim.Grip), Pole = HeldFrames.Mirror(aim.Pole) };
                    arms.Aim(aim, off);
                    AppearanceFact fact = arms.Fact(shown ?? false);
                    engine.Graphics.PublishSnapshot(shown is null ? [] : new[] { fact });
                    arms.Reach(aim, off);
                });
                return told;
            }
            JointPose[] Seen() => host.Update(0, (engine, _) => Drawn(engine, watched));
            AnimationJointInfo[] joints = host.Call(Joints);
            uint weapon = AnimationJoints.IndexOf(joints, "weapon_r");
            ArmClipFrame?[] leads = [new("slash", 0.5f), null];
            foreach (ArmClipFrame? lead in leads)
                foreach (bool? away in new bool?[] { null, false })
                    foreach (bool called in new[] { true, false })
                    {
                        string when = $"arms led by {lead?.Clip ?? "their weapons"}, {(away is null ? "out of the scene" : "hidden")}{(called ? "" : " and not called")}";
                        for (int i = 0; i < 20; i++) Update(lead, true);
                        var before = Update(lead, true);
                        JointPose[] drawn = Seen();
                        // Away in the middle of a fade to another clip.
                        Update(new("idle", 0.2f), true);
                        for (int i = 0; i < 5; i++)
                            if (called) Update(new("idle", 0.2f), away);
                            else host.Update(1, (engine, _) => engine.Graphics.PublishSnapshot(away is null ? [] : new[] { arms!.Fact(false) }));
                        // Hidden arms are still posed, so they fade; those out of the scene are at once as led.
                        for (int i = 0; i < (away is null ? 1 : 20); i++)
                            if (called || away is not null) Near(Update(lead, away), before, i == 19 || away is null, $"{when}: while away");
                        // Back, straight out of another clip played while away.
                        if (away is null && called) Update(new("idle", 0.2f), away);
                        var back = Update(lead, true);
                        Near(back, before, true, $"{when}: once back");
                        JointPose[] again = Seen();
                        for (int joint = 0; joint < drawn.Length; joint++)
                        {
                            (Transform was, Transform now) = (drawn[joint].World, again[joint].World);
                            // The clip under weapon-led arms plays on, and only where their hands are is held.
                            if (lead is null && joints[joint].Id is not ("hand_r" or "hand_l")) continue;
                            Require(Vector3.Distance(was.Translation, now.Translation) < Close && (lead is null || Apart(was.Rotation, now.Rotation) < Turned),
                                $"{when}: {joints[joint].Id} is drawn {Vector3.Distance(was.Translation, now.Translation)} m and {Apart(was.Rotation, now.Rotation)} degrees from where it was");
                        }
                        if (lead is not null) Require(Vector3.Distance(back.Ridden.Grip, again[weapon].World.Translation) < Close, $"{when}: the weapon is not on the joint the arms are drawn with");
                    }
            // Taken from the scene between two calls of one update.
            host.Update(1, (engine, _) =>
            {
                arms!.Lead(new("slash", 0.5f), Step);
                engine.Graphics.PublishSnapshot(ReadOnlySpan<AppearanceFact>.Empty);
                arms.Ride(aim);
                arms.Reach(aim, aim);
            });
        }
        finally
        {
            host.Call(_ => arms?.Dispose());
        }
    }

    static void Near(((Vector3 Grip, Quaternion Look) Ridden, Vector3 Left, Vector3 Camera) now, ((Vector3 Grip, Quaternion Look) Ridden, Vector3 Left, Vector3 Camera) was, bool settled, string when)
    {
        if (settled) Require(Vector3.Distance(now.Ridden.Grip, was.Ridden.Grip) < Close && Apart(now.Ridden.Look, was.Ridden.Look) < 0.05f && Vector3.Distance(now.Left, was.Left) < Close
            && Vector3.Distance(now.Camera, was.Camera) < Close, $"{when}, the arms answer {now}, and {was} before");
    }
}

static bool Same(WeaponMount a, WeaponMount b) => a.Joint == b.Joint && Vector3.Distance(a.Position, b.Position) < 1e-5f && Apart(a.Turn, b.Turn) < 0.01f && MathF.Abs(a.Scale - b.Scale) < 1e-5f;

// The arms as the Engine drew them for the update before.
static JointPose[] Drawn(IEngineContext engine, Watched watched) => engine.Animation.ReadJointPose(watched.Instance!).Joints.ToArray();

static AnimationJointInfo[] Joints(IEngineContext engine)
{
    using RenderResource model = engine.Animation.OpenAnimatedMesh(new("arms.glb"));
    return engine.Animation.ReadJoints(model).ToArray();
}
