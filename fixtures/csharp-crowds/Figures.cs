using System.Numerics;
using Rusty.Engine;

namespace CsharpCrowds;

/// <summary>Draws the crowd: a figure and a clip for each body, by how it goes.</summary>
internal sealed class Figures : IDisposable
{
    public static readonly string[] Townspeople = ["farmer", "maid", "monk", "merchant", "weaver"];
    private static readonly string[] Names = [.. Townspeople, "guard", "soldier", "captain"];
    private const ulong FirstPerson = 500_000;
    private const string Producer = "generate-people.py", Licence = "CC0-1.0";
    /// <summary>What a clip covers in its own time, in metres a second.</summary>
    private const float WalkPace = 1.28f, RunPace = 3.4f, MarchPace = 1.3f;
    private const float Moving = 0.15f, Runs = 2.2f, Fade = 0.22f, Smooth = 8;

    private sealed class Figure
    {
        public required AnimationInstance Instance;
        public required Appearance Look;
        public string Clip = "";
        public float Rate, Pace;
    }

    private readonly IEngineContext engine;
    private readonly RenderResource clips;
    private readonly RenderResource[] bodies;
    private readonly Appearance[] looks;
    private readonly Dictionary<ulong, Figure> here = [];

    public Figures(IEngineContext engine)
    {
        this.engine = engine;
        clips = engine.Animation.OpenAnimationClipPack(new("clips.glb"));
        bodies = Array.ConvertAll(Names, name => engine.Animation.OpenAnimatedMesh(new(name + ".glb")));
        looks = Array.ConvertAll(bodies, body =>
        {
            engine.Animation.AssociateAnimationClipPackByJointNames(new(body, clips, Producer, Licence));
            return engine.Animation.CreateAnimatedMeshAppearance(new(body));
        });
    }

    public int Count => here.Count;

    /// <summary>Shows everybody where the crowd has them; who is not in it any more goes.</summary>
    public void Show(ReadOnlySpan<CrowdWalker> walkers, IReadOnlyDictionary<ulong, Role> roles, float seconds)
    {
        List<AppearanceFact> facts = new(walkers.Length);
        List<ulong> came = [];
        HashSet<ulong> seen = [];
        foreach (CrowdWalker walker in walkers)
        {
            if (!roles.TryGetValue(walker.Id, out Role? role) || role.Look is not string name) continue;
            seen.Add(walker.Id);
            Appearance look = here.TryGetValue(walker.Id, out Figure? figure) ? figure.Look : looks[Array.IndexOf(Names, name)];
            // The figures face +z; a yaw of 0 looks along -z. In a press they turn a shoulder ahead.
            float turn = MathF.PI - walker.YawRadians - walker.Sideways * MathF.PI / 3;
            facts.Add(new(FirstPerson + walker.Id, false, 0, new Transform(walker.Position, Quaternion.CreateFromAxisAngle(Vector3.UnitY, turn), new(role.Size)), look, true, RenderLayer.Scene));
            if (figure is null) came.Add(walker.Id);
        }
        List<ulong> gone = [];
        foreach ((ulong id, Figure figure) in here)
        {
            if (seen.Contains(id)) continue;
            figure.Instance.Dispose();
            gone.Add(id);
        }
        foreach (ulong id in gone) here.Remove(id);
        engine.Graphics.PublishChanges(new(facts.ToArray(), gone.Select(id => FirstPerson + id).ToArray(), ReadOnlyMemory<MeshJointAttachment>.Empty));
        foreach (ulong id in came)
        {
            Appearance look = looks[Array.IndexOf(Names, roles[id].Look)];
            here[id] = new() { Look = look, Instance = engine.Animation.CreateInstance(new(look, FirstPerson + id)) };
        }
        foreach (CrowdWalker walker in walkers)
            if (here.TryGetValue(walker.Id, out Figure? figure)) Move(figure, walker, roles[walker.Id], seconds);
    }

    public void Dispose()
    {
        foreach (Figure figure in here.Values) figure.Instance.Dispose();
        foreach (Appearance look in looks) look.Dispose();
        foreach (RenderResource body in bodies) body.Dispose();
        clips.Dispose();
    }

    private void Move(Figure figure, CrowdWalker walker, Role role, float seconds)
    {
        figure.Pace += (new Vector2(walker.Velocity.X, walker.Velocity.Z).Length() - figure.Pace) * Math.Min(1, Smooth * seconds);
        float edge = figure.Rate > 0 ? Moving * 0.6f : Moving;
        (string clip, float pace) = figure.Pace switch
        {
            _ when walker.State == CrowdState.Leaps => ("fall", 0f),
            float still when still < edge => (role.Stands, 0f),
            > Runs => ("run", RunPace),
            _ => role.Marches ? ("march", MarchPace) : ("walk", WalkPace),
        };
        float rate = pace == 0 ? 1 : Math.Clamp(figure.Pace / (pace * role.Size), 0.4f, 1.8f);
        bool other = clip != figure.Clip;
        if (!other && MathF.Abs(rate - (figure.Rate > 0 ? figure.Rate : 1)) < 0.08f) return;
        bool first = figure.Clip.Length == 0;
        engine.Animation.SetPlayback(new(figure.Instance, AnimationPlaybackKind.Play, clip, AnimationLoopMode.Repeat, rate, 1, other, Fade, other && !first, role.Marches ? 0 : walker.Id * 0.37f % 1));
        (figure.Clip, figure.Rate) = (clip, pace == 0 ? 0 : rate);
    }
}

/// <summary>Who somebody is: what they look like and what they do standing.</summary>
internal sealed record Role(string? Look, float Size, bool Marches = false)
{
    public string Stands { get; set; } = "stand";
}
