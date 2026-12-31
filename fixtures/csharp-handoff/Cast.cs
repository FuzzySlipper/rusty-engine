using System.Numerics;
using System.Text.Json;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>Where something is and how it is turned.</summary>
internal readonly record struct Rigid(Vector3 At, Quaternion Turn)
{
    public static readonly Rigid None = new(Vector3.Zero, Quaternion.Identity);
    public static Rigid Of(Transform one) => new(one.Translation, one.Rotation);
    /// <summary>One given within another, in what that other is given in.</summary>
    public static Rigid operator *(Rigid outer, Rigid inner) => new(outer.At + Vector3.Transform(inner.At, outer.Turn), Quaternion.Normalize(outer.Turn * inner.Turn));
    public Rigid Inverse()
    {
        Quaternion back = Quaternion.Conjugate(Turn);
        return new(Vector3.Transform(-At, back), back);
    }
    public static Rigid Mix(Rigid one, Rigid other, float part) => new(Vector3.Lerp(one.At, other.At, part), Quaternion.Slerp(one.Turn, other.Turn, part));
}

/// <summary>What was fitted to one of a pair: the clip pack, and how the cup sits in the right hand.</summary>
internal sealed record Fitted(string Body, string Clips, Rigid CupInHand);

/// <summary>Two bodies that were fitted to one another, giver first.</summary>
internal sealed record Pair(Fitted Giver, Fitted Receiver, Formation Formation, HandTimes Times)
{
    public Fitted Of(Role role) => role == Role.Giver ? Giver : Receiver;
}

/// <summary>A body, its motions, and its walking clip: metres and seconds of two steps, and when in it each foot, left first, is lifted and put down.</summary>
internal sealed record Body(string Name, string Motions, float Stride, float WalkSeconds, float[] Lifts, float[] Lands);

/// <summary>Who there is, as extract-content.py wrote it to content/handoff.json.</summary>
internal sealed record Cast(Body[] Bodies, Pair[] Pairs, string Refusal, float CupRadius, float CupHeight)
{
    private const string File = "handoff.json";

    public static Cast Read(IContentService content)
    {
        using ContentReference source = content.OpenReference(new(File));
        using JsonDocument read = JsonDocument.Parse(content.ReadBytes(new(source, 0, (uint)content.ReadReferenceInfo(source).Span[0].ByteLength)));
        JsonElement all = read.RootElement;
        return new([.. all.GetProperty("bodies").EnumerateObject().Select(one => new Body(one.Name, Text(one.Value, "motions"), Number(one.Value, "stride"), Number(one.Value, "walkSeconds"), Numbers(one.Value, "lifts"), Numbers(one.Value, "lands")))],
            [.. all.GetProperty("pairs").EnumerateArray().Select(PairOf)], Text(all, "refuse"),
            Number(all.GetProperty("cup"), "radius"), Number(all.GetProperty("cup"), "height"));
    }

    private static Pair PairOf(JsonElement pair)
    {
        JsonElement giver = pair.GetProperty("giver"), receiver = pair.GetProperty("receiver"), seconds = pair.GetProperty("seconds");
        return new(FittedOf(giver), FittedOf(receiver), new(StanceOf(giver), StanceOf(receiver)), new(Number(seconds, "contact"), Number(seconds, "switch"), Number(seconds, "exit")));
    }

    private static Fitted FittedOf(JsonElement one)
    {
        JsonElement held = one.GetProperty("cupInHand");
        float[] at = Numbers(held, "at"), turn = Numbers(held, "turn");
        return new(Text(one, "body"), Text(one, "clips"), new(new(at), new(turn[0], turn[1], turn[2], turn[3])));
    }

    // The bodies face +z; the Engine's yaw of 0 looks along -z.
    private static Stance StanceOf(JsonElement one) => new(new(Number(one, "x"), 0, Number(one, "z")), MathF.PI - Number(one, "faces"));

    private static float Number(JsonElement one, string name) => one.GetProperty(name).GetSingle();
    private static float[] Numbers(JsonElement one, string name) => [.. one.GetProperty(name).EnumerateArray().Select(value => value.GetSingle())];
    private static string Text(JsonElement one, string name) => one.GetProperty(name).GetString()!;
}
