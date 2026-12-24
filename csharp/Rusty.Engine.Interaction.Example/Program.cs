using System.Numerics;
using Rusty.Engine.Interaction;

static void Check(bool condition, string message) { if (!condition) throw new Exception(message); }
InteractionCandidate A = new(new(1, 1), "left", new(-.05f, 0, -2), 3, InteractionVisibility.Visible, InteractionAvailability.Available);
InteractionCandidate B = A with { Target = new(2, 1), Label = "right", Point = new(.05f, 0, -2) };
InteractionQuery query = new(Vector3.Zero, -Vector3.UnitZ, .1f, .2f, 8, 9);
InteractionFocus focus = new();
Check(focus.Update([B,A], query).Selected == A.Target, "Stable ID tie ignores enumeration order");
Check(focus.Update([A,B], query with { Direction = new(.04f,0,-1) }).Selected == A.Target, "Sticky focus survives a better-ranked neighbour");
Check(focus.Update([A,B], query, 1).Selected == B.Target, "Explicit cycling");
Check(focus.Observe([A], query).Selected is null, "Observation does not report stale selection");
Check(focus.Selected == B.Target, "Observation does not mutate focus");
// Preview answers what Update would select without moving focus.
Check(focus.Preview([A,B], query).Selected == B.Target && new InteractionFocus().Preview([A,B], query).Selected == A.Target, "Preview retains the sticky target over a better-ranked one");
Check(focus.Preview([A], query).Selected == A.Target && focus.Selected == B.Target, "Preview acquires an eligible alternate without moving focus");
Check(focus.Preview([], query).Reason == InteractionReason.NoCandidate, "Preview of an empty scene");
Check(focus.Preview([A, B with { Target = new(2,2) }], query).Selected == A.Target, "Preview drops a stale incarnation");
Check(focus.Preview([B with { Visibility = InteractionVisibility.Occluded }], query).Selected is null, "Preview drops an occluded target");
Check(focus.Preview([B with { ReachDistance = 1 }], query).Selected is null, "Preview drops an out-of-reach target");
Check(focus.Preview([A,B], query, 1).Selected == A.Target && focus.Selected == B.Target, "Preview of explicit cycling leaves focus");
Check(focus.Update([A,B], query with { Direction = Vector3.UnitX }).Selected is null, "Release cone clears focus");
Check(focus.Observe([], query).Reason == InteractionReason.NoCandidate, "No candidate");
foreach (var (candidate, expected) in new[] {
 (A with { ReachDistance = 1 }, InteractionReason.OutOfReach),
 (A with { Visibility = InteractionVisibility.Occluded }, InteractionReason.Occluded),
 (A with { Visibility = InteractionVisibility.Unknown }, InteractionReason.VisibilityUnknown),
 (A with { Availability = InteractionAvailability.Locked }, InteractionReason.Locked),
 (A with { Availability = InteractionAvailability.Unavailable }, InteractionReason.Unavailable) })
{
 Check(focus.Update([candidate], query).Selected is null, $"No focus on {expected}");
 Check(InteractionFocus.Revalidate(A.Target, [candidate], query) == expected, $"Use rejects {expected}");
}
Check(InteractionFocus.Revalidate(A.Target, [A with { Target = new(1,2) }], query) == InteractionReason.StaleTarget, "Reused ID invalidates old query");
Check(InteractionFocus.Revalidate(A.Target, [], query) == InteractionReason.InvalidTarget, "Removed target cannot activate");
Check(focus.Update([A],query).Candidates[0].Candidate.Route == InteractionRoute.Unknown, "Visibility does not invent navigation evidence");
// Candidates and queries are product facts used as given: equal ranks fall back to ID then
// revision whatever the enumeration order, and degenerate facts select nothing.
var older = A with { Target = new(1, 0) };
Check(new InteractionFocus().Update([A, older], query).Selected == older.Target
    && new InteractionFocus().Update([older, A], query).Selected == older.Target, "Revision breaks an ID tie deterministically");
Check(new InteractionFocus().Update([A with { ReachDistance = float.NaN }], query).Reason == InteractionReason.OutOfReach, "Non-finite reach is never within reach");
Check(new InteractionFocus().Update([A with { Point = new(float.NaN, 0, 0) }], query).Selected is null, "Non-finite point is never selected");
Check(new InteractionFocus().Update([A], query with { Direction = Vector3.Zero }).Selected is null, "Degenerate ray selects nothing");

// An aim margin puts aim first: a chest on the line of view, and a guard of higher priority beside it.
InteractionCandidate chest = A with { Target = new(10, 1), Label = "chest", Point = new(0, 0, -2) };
InteractionCandidate guard = A with { Target = new(11, 1), Label = "guard", Point = new(.12f, 0, -2), Priority = 5 };
InteractionQuery narrow = query with { AimMargin = .03f }, wide = query with { AimMargin = .07f };
InteractionFocus Held(InteractionCandidate held) { InteractionFocus on = new(); on.Update([held], query); return on; }
Check(new InteractionFocus().Update([guard, chest], query).Selected == guard.Target, "Without a margin priority comes before aim");
Check(new InteractionFocus().Update([guard, chest], narrow).Selected == chest.Target, "Aim comes before priority outside the margin");
Check(new InteractionFocus().Update([chest, guard], wide).Selected == guard.Target, "Priority decides within the margin");
Check(Held(guard).Update([guard, chest], narrow).Selected == chest.Target, "Aim comes before the selected target outside the margin");
Check(Held(chest).Update([guard, chest], wide).Selected == chest.Target, "The selected target holds within the margin, over a higher priority");
Check(Held(guard).Update([guard with { Point = new(.3f, 0, -2) }, chest], narrow).Selected == chest.Target
    && Held(guard).Update([guard with { Point = new(.3f, 0, -2) }], narrow).Selected == guard.Target, "With nothing else to select the selected target holds inside the release bounds");
Check(Held(guard).Update([guard with { Point = new(.3f, 0, -2) }, chest with { Availability = InteractionAvailability.Locked }], narrow).Selected == guard.Target, "What cannot be used does not take the selection away either");
Check(new InteractionFocus().Update([guard, chest with { Availability = InteractionAvailability.Locked }], narrow).Selected == guard.Target, "What cannot be used does not compete");
Check(new InteractionFocus().Update([guard with { ReachDistance = 1 }, chest with { Availability = InteractionAvailability.Locked }], narrow).Reason == InteractionReason.Locked,
    "With nothing to select the reason is that of what is aimed at best");
InteractionCandidate second = chest with { Target = new(12, 1), Point = new(.02f, 0, -2) };
InteractionFocus cycled = Held(chest);
Check(cycled.Update([guard, chest, second], narrow, 1).Selected == second.Target && cycled.Update([guard, chest, second], narrow).Selected == second.Target
    && cycled.Update([guard, chest, second], narrow, 1).Selected == chest.Target, "Cycling goes round what is within the margin and stays there");

// The calls that fill a kept list say what the others do, and allocate nothing once it is large enough.
InteractionCandidate[] many = [.. Enumerable.Range(0, 50).Select(i => A with { Target = new((ulong)(100 + i * 7 % 50), 1), Point = new((i * 13 % 50 - 25) * .012f, 0, -2), Priority = i % 3 })];
List<InteractionObservation> kept = [];
foreach (InteractionQuery asked in new[] { query, narrow, wide })
    foreach (int cycle in new[] { 0, 1, -1 })
    {
        InteractionFocus whole = Held(many[20]), filling = Held(many[20]);
        InteractionReadout said = whole.Preview(many, asked, cycle);
        Check(filling.Preview(many, asked, kept, cycle) == new InteractionPick(said.Selected, said.Reason) && kept.SequenceEqual(said.Candidates) && filling.Selected == many[20].Target, "Preview fills a kept list with the same answer");
        said = whole.Update(many, asked, cycle);
        Check(filling.Update(many, asked, kept, cycle) == new InteractionPick(said.Selected, said.Reason) && kept.SequenceEqual(said.Candidates) && filling.Selected == whole.Selected, "Update fills a kept list with the same answer");
        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 1000; i++)
        {
            filling.Preview(many, asked, kept, cycle);
            filling.Update(many, asked, kept, cycle);
        }
        Check(GC.GetAllocatedBytesForCurrentThread() == before, "Filling a kept list allocates nothing");
    }
Console.WriteLine("Interaction selection, hysteresis, cycling, query and use-time invalidation checks passed.");

focus.Clear();
var releaseOnly = A with { Point = new(.3f,0,-2) };
Check(focus.Update([releaseOnly],query).Reason == InteractionReason.OutsideQuery, "Unacquired release-only target is not Ready");
var offsetCursor = query with { Origin = new(-.05f,0,-1.99f), DistanceOrigin = new(0,0,8) };
Check(InteractionFocus.Revalidate(A.Target,[A],offsetCursor) == InteractionReason.OutsideQuery, "Offset cursor ray does not shorten player distance");

// Target-ID interaction skips only fiddly reticle acquisition, then uses the same action.
var scene = new TestInteractionScene(A with { Point = new(2,0,0) }, query);
var world = new WorldInteraction(scene);
Check(world.Update().Selected is null, "Off-reticle object is not automatically focused");
Check(world.Inspect().Focus.Candidates.Count == 1, "Discovery retains off-reticle targets");
scene.Candidate = A;
Check(world.Preview().Selected == A.Target && world.Focus.Selected is null, "World preview leaves focus and scene unchanged");
scene.Candidate = A with { Point = new(2,0,0) };
Check(world.UseTarget(A.Target).Performed && scene.Uses == 1, "Explicit target assistance invokes product use");
scene.Candidate = scene.Candidate with { Availability = InteractionAvailability.Locked };
Check(world.UseTarget(A.Target).Reason == InteractionReason.Locked && scene.Uses == 1, "Fresh lock rejects old inspected target");
scene.Candidate = scene.Candidate with { Availability = InteractionAvailability.Available, Visibility = InteractionVisibility.Occluded };
Check(world.UseTarget(A.Target).Reason == InteractionReason.Occluded && scene.Uses == 1, "Target ID does not bypass occlusion");
scene.Candidate = A with { Point = new(0,0,-5) };
Check(world.UseTarget(A.Target).Reason == InteractionReason.OutOfReach, "Target ID does not bypass reach");
scene.Candidate = A with { Target = new(1,2) };
Check(world.UseTarget(A.Target).Reason == InteractionReason.StaleTarget, "Fresh incarnation rejects stale ID/revision");
scene.Candidate = A;
world.Update();
Check(world.UseFocused().Performed && scene.Uses == 2, "Human focus uses the identical product handler");
Check(!new WorldInteraction(scene, targetedUseEnabled: false).UseTarget(A.Target).Performed, "Product can disable targeted use");
var debug = new Rusty.Engine.Debugging.InteractionDebugModule(world);
using (var json = System.Text.Json.JsonDocument.Parse(debug.Inspect().Message))
{
 Check(json.RootElement.GetProperty("candidates")[0].GetProperty("useCommand").GetString() == "interaction.use 1 1", "Inspection gives exact action command");
}
scene.Candidate = A with { Point = new(1, 1, -1) };
using (var json = System.Text.Json.JsonDocument.Parse(debug.Inspect().Message))
{
 var candidate = json.RootElement.GetProperty("candidates")[0];
 Check(Math.Abs(candidate.GetProperty("yawDeltaDegrees").GetDouble() - 45) < .001,
     "Look guidance turns right toward positive X");
 Check(Math.Abs(candidate.GetProperty("pitchDeltaDegrees").GetDouble() - 35.2643897) < .001,
     "Look guidance raises view toward elevated point");
}
scene.Candidate = A with { Availability = InteractionAvailability.Locked };
using (var json = System.Text.Json.JsonDocument.Parse(debug.Use(1,1).Message))
 Check(!json.RootElement.GetProperty("performed").GetBoolean(), "Command receipt reports domain rejection");

var jumpTuning = default(Rusty.Engine.CharacterControllerConfig);
jumpTuning = jumpTuning with {
 Ground = jumpTuning.Ground with { ForwardSpeed = 5 },
 Vertical = jumpTuning.Vertical with { Gravity = 10, JumpSpeed = 5 }
};
var jumpPlan = Rusty.Engine.Debugging.PlaytestTraversal.JumpToward(Vector3.Zero, -Vector3.UnitZ,
 new Vector3(2, 0, 0), jumpTuning, true, "Space", "KeyW");
Check(jumpPlan.Available && Math.Abs(jumpPlan.YawDeltaDegrees - 90) < .001 &&
 jumpPlan.Action?.Hold == false && jumpPlan.Action.HeldKeys?.Single() == "KeyW",
 "Jump guidance combines a pulse with forward movement from current tuning");
Check(!Rusty.Engine.Debugging.PlaytestTraversal.JumpToward(Vector3.Zero, -Vector3.UnitZ,
 new Vector3(2, 0, 0), jumpTuning, false, "Space", "KeyW").Available,
 "Airborne player cannot start grounded jump guidance");
Check(!Rusty.Engine.Debugging.PlaytestTraversal.JumpToward(Vector3.Zero, -Vector3.UnitZ,
 new Vector3(2, 2, 0), jumpTuning, true, "Space", "KeyW").Available,
 "Jump guidance refuses target above current jump height");

var assist = new AimAssist();
var config = new AimAssistConfig(.2f, .3f, .5f, .15f, .1f);
var target = A with { Point = new(.2f,0,-2) };
var aimQuery = query with { AcquireAngleRadians = .2f, ReleaseAngleRadians = .3f };
var tracked = assist.Update([target], aimQuery, new(.02f,0), .016f, config, active:true);
Check(tracked.Focus.Selected == target.Target && tracked.SlowdownScale < 1, "Acquisition slows stick near target");
Check(tracked.CorrectionRadians.Length() <= .00801f && tracked.CorrectionRadians.X > 0, "Tracking bounded by admitted simulation time");
var away = assist.Update([target], aimQuery, new(-.02f,0), .016f, config, active:true);
Check(away.LookDeltaRadians == new Vector2(-.02f,0) && away.CorrectionRadians == Vector2.Zero, "Deliberate away input remains free");
var mixedTarget = target with { Point = new(.1f,.1f,-2) };
var mixed = assist.Update([mixedTarget], aimQuery, new(.02f,-.001f), .016f, config, active:true);
Check(mixed.LookDeltaRadians.Y == -.001f && mixed.CorrectionRadians.Y == 0 && mixed.AppliedLookScale.Y == 1,
 "Toward yaw does not permit assistance to reverse deliberate away pitch");
var centered = assist.Update([target with { Point = new(0,0,-2) }], aimQuery, new(.001f,-.002f), .016f, config, active:true);
Check(centered.LookDeltaRadians == new Vector2(.001f,-.002f), "Centered target cannot pin deliberate look input");
var orthogonal = assist.Update([target], aimQuery, new(.02f,.001f), .016f, config, active:true);
Check(orthogonal.LookDeltaRadians.Y == .001f && orthogonal.CorrectionRadians.Y == 0, "Orthogonal pitch input stays free");
var corrected = assist.CorrectShot(-Vector3.UnitZ, [target], aimQuery, config, active:true);
Check(corrected.Assisted && corrected.Direction.X > 0 && corrected.CorrectionRadians <= .1f, "Shot correction bounded toward selected target");
Check(!assist.CorrectShot(-Vector3.UnitZ, [target with { Visibility = InteractionVisibility.Occluded }], aimQuery, config, active:true).Assisted, "Fresh shot occlusion disables magnetism");
Check(!assist.CorrectShot(-Vector3.UnitZ, [target with { Target = new(1,2) }], aimQuery, config, active:true).Assisted, "Reincarnated target cannot attract shot");
Check(assist.Update([target], aimQuery, Vector2.Zero, .016f, config, active:false).Focus.Selected is null, "Disabling controller assistance clears target");
// Configuration is checked when an instance is first seen; a changed copy is a new instance.
static bool Rejects(Action action) { try { action(); return false; } catch (ArgumentException) { return true; } }
Check(Rejects(() => new AimAssist().Update([target], aimQuery, Vector2.Zero, .016f, config with { MinimumLookScale = 2 }, active:true)), "Invalid aim configuration is refused");
Check(Rejects(() => assist.Update([target], aimQuery, Vector2.Zero, .016f, config with { TrackingRadiansPerSecond = -1 }, active:true)), "A changed copy of an admitted configuration is checked again");
Check(Rejects(() => assist.CorrectShot(-Vector3.UnitZ, [target], aimQuery, config with { MaximumShotCorrectionRadians = 1 }, active:true)), "Shot correction checks a new configuration");
Check(assist.Update([target], aimQuery, Vector2.Zero, .016f, config, active:true).Focus.Selected == target.Target, "The admitted configuration still applies");
Console.WriteLine("World interaction discovery/shared use and bounded controller aim assistance checks passed.");

sealed class TestInteractionScene(InteractionCandidate candidate, InteractionQuery query) : IWorldInteractionScene
{
 public InteractionCandidate Candidate = candidate;
 public int Uses;
 public InteractionSceneSnapshot ReadInteraction() => new(query, new[]{Candidate}, "test", "open container");
 public InteractionActionResult UseInteraction(InteractionTarget target) { Uses++; return new(true,"Container opened"); }
}
