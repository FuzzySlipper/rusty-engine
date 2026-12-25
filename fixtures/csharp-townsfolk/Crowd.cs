using System.Numerics;
using CsharpCity;
using Rusty.Engine;

namespace CsharpTownsfolk;

/// <summary>How the people are finished on the screen.</summary>
internal readonly record struct Finish(uint Grid, bool Lit, SplatShadowCaster Shadow);

/// <summary>
/// The people of the town: six figures shared by all of them, walking their streets or talking in the market. Only
/// those near the eye exist; the others are let go, and come again. Rusty Dagger's shape
/// (DaggerfallSplatPeopleTuning and DaggerfallSourcePopulation, 8ef34a09): up to 64 of them within 120 m, a splat body
/// over its mesh on a grid of 2 pixels, lit, casting as its mesh.
/// </summary>
internal sealed class Crowd : IDisposable
{
    public const int Most = 256;
    private const ulong FirstPerson = 500_000;
    private const string Producer = "generate-people.py", Licence = "CC0-1.0";
    private const float Near = 120, Gone = 126;
    private const float Pace = 1.28f, PaceSpread = 0.09f, TurnMetres = 0.8f;
    private const float SurfaceBias = 0.03f, CloseNear = 1.2f, CloseFar = 3, CloseBias = 0.08f, Wrap = 0.6f, Floor = 0.05f, Coverage = 0.5f;
    private const int Together = 4;
    private static readonly string[] Names = ["farmer", "maid", "monk", "guard", "merchant", "weaver"];

    private readonly record struct Person(int Look, bool Walks, Vector2 From, Vector2 To, float Phase, float Speed, float Size, string Clip);

    private readonly IEngineContext engine;
    private readonly RenderResource clips;
    private readonly RenderResource[] bodies;
    private readonly Appearance[] looks;
    private readonly Person[] people = new Person[Most];
    private readonly AnimationInstance?[] here = new AnimationInstance?[Most];
    private Finish finish = new(2, true, SplatShadowCaster.None);

    public Crowd(IEngineContext engine, bool deferred)
    {
        this.engine = engine;
        // From a reference, which opens at any time: the town is left and entered again.
        clips = Open("clips.glb", file => engine.Animation.OpenAnimationClipPackFromContent(new(file)));
        bodies = Array.ConvertAll(Names, name => Open(name + ".glb", file => engine.Animation.OpenAnimatedMeshFromContent(new(file, deferred))));
        looks = Array.ConvertAll(bodies, body =>
        {
            engine.Animation.AssociateAnimationClipPackByJointNames(new(body, clips, Producer, Licence));
            return engine.Animation.CreateAnimatedMeshAppearance(new(body));
        });
        Look(finish);
        for (int index = 0; index < Most; index++) people[index] = Someone(index);
    }

    public int Count { get; private set; } = 64;

    public int Here => here.Count(person => person is not null);

    public long Arrived { get; private set; }

    public Finish Finish => finish;

    public void Look(Finish next)
    {
        finish = next;
        foreach (Appearance look in looks)
            engine.Animation.SetSplatAppearance(default(SplatAppearanceRequest) with
            {
                Appearance = look, Multiplier = Vector3.One, PixelGrid = next.Grid, PixelCoverage = Coverage,
                Lighting = next.Lit ? SplatLighting.Lit : SplatLighting.Unlit, LightFloor = Floor, ShadowCaster = next.Shadow, DiffuseWrap = Wrap, Material = next.Lit,
                SurfaceBias = SurfaceBias, CloseNear = CloseNear, CloseFar = CloseFar, CloseBias = CloseBias,
            });
    }

    public void Resize(int count) => Count = Math.Clamp(count, 0, Most);

    /// <summary>Where everyone near the eye is at this second, and who came or went. A row before the eye instead, for a close look.</summary>
    public void Follow(double seconds, Vector3 eye, bool row, List<AppearanceFact> facts, List<ulong> gone)
    {
        List<int> came = [];
        for (int index = 0; index < Most; index++)
        {
            Person person = people[index];
            (Vector2 at, float heading) = row ? (Row(index), 0) : Place(person, seconds);
            float away = Vector2.Distance(at, new(eye.X, eye.Z));
            bool shown = index < (row ? Names.Length : Count) && away < (here[index] is null ? Near : Gone);
            if (!shown)
            {
                if (here[index] is not AnimationInstance left) continue;
                left.Dispose();
                here[index] = null;
                gone.Add(FirstPerson + (ulong)index);
                continue;
            }
            facts.Add(new(FirstPerson + (ulong)index, false, 0, new Transform(new(at.X, 0, at.Y), Quaternion.CreateFromAxisAngle(Vector3.UnitY, heading), new(person.Size)),
                looks[person.Look], true, RenderLayer.Scene));
            if (here[index] is null) came.Add(index);
        }
        if (came.Count == 0) return;
        // An instance is made for an object that is there.
        engine.Graphics.PublishChanges(new(facts.ToArray(), gone.ToArray(), ReadOnlyMemory<MeshJointAttachment>.Empty));
        facts.Clear();
        gone.Clear();
        foreach (int index in came)
        {
            Person person = people[index];
            here[index] = engine.Animation.CreateInstance(new(looks[person.Look], FirstPerson + (ulong)index));
            float speed = person.Walks ? person.Speed / Pace : 1;
            engine.Animation.SetPlayback(new(here[index]!, AnimationPlaybackKind.Play, person.Clip, AnimationLoopMode.Repeat, speed, 1, true, 0, false, person.Phase));
            Arrived++;
        }
    }

    public void Dispose()
    {
        foreach (AnimationInstance? person in here) person?.Dispose();
        foreach (Appearance look in looks) look.Dispose();
        foreach (RenderResource body in bodies) body.Dispose();
        clips.Dispose();
    }

    private RenderResource Open(string path, Func<ContentReference, RenderResource> open)
    {
        using ContentReference file = engine.Content.OpenReference(new(path));
        return open(file);
    }

    private static Person Someone(int index)
    {
        Random random = new(index * 7919 + 12282);
        int look = index < Names.Length ? index : random.Next(Names.Length);
        float size = 0.94f + 0.1f * random.NextSingle(), phase = random.NextSingle(), speed = Pace * (1 + PaceSpread * (2 * random.NextSingle() - 1));
        if (index % 2 == 0)
        {
            // Four stand together, each facing the middle.
            int group = index / 2 / Together, place = index / 2 % Together;
            Random spot = new(group * 104729 + 5);
            // Beside the way through the market, now on the left, now on the right.
            Vector2 middle = new(3 + (group % 2 * 2 - 1) * (2.6f + 6 * spot.NextSingle()), 30 - group * 13 % 60 + 4 * spot.NextSingle());
            float turn = (place + 0.35f * random.NextSingle()) * MathF.Tau / Together;
            Vector2 at = middle + new Vector2(MathF.Sin(turn), MathF.Cos(turn)) * 0.95f;
            return new(look, false, at, middle, phase, 0, size, place % 2 == 0 ? "talk" : "stand");
        }
        // The rest walk a street from one end of a block to another, on their own side of it.
        int street = 7 + random.Next(6);
        float x = Town.StreetX(street) + (random.NextSingle() - 0.5f) * 5, near = random.NextSingle() * 60 + 10, far = -(random.NextSingle() * 60 + 10);
        bool market = index % 6 == 1;
        return market
            ? new(look, true, new(-22, near * 0.5f), new(22, far * 0.5f), phase, speed, size, "walk")
            : new(look, true, new(x, near + 60 * random.Next(2)), new(x, far), phase, speed, size, "walk");
    }

    private static (Vector2 At, float Heading) Place(Person person, double seconds)
    {
        Vector2 way = person.To - person.From;
        float heading = MathF.Atan2(way.X, way.Y);
        if (!person.Walks) return (person.From, heading);
        // There and back again for ever, turning about at the ends.
        float length = way.Length(), along = (float)((seconds * person.Speed + person.Phase * 2 * length) % (2 * length));
        bool back = along > length;
        float left = back ? 2 * length - along : length - along, share = back ? (2 * length - along) / length : along / length;
        float turned = MathF.PI * Math.Clamp(0.5f - Math.Min(left, back ? along - length : along) / (2 * TurnMetres), 0, 0.5f);
        bool leaving = (back ? along - length : along) < length / 2;
        return (Vector2.Lerp(person.From, person.To, share), heading + (back ? MathF.PI : 0) + (leaving ? -turned : turned));
    }

    private static Vector2 Row(int index) => new(Town.StreetX(10) + (index - (Names.Length - 1) / 2f) * 0.95f, RowZ);

    /// <summary>Where the row for a close look stands.</summary>
    public const float RowZ = 60;
}
