using System.Numerics;

namespace CsharpHandoff;

/// <summary>A barrel that is put down, or taken away, so many seconds into a scene.</summary>
internal readonly record struct Edit(float At, int Id, Barrel? Barrel);

/// <summary>Two people and a place, and what happens to it while they are about.</summary>
internal sealed record Scene(string Name, Party Giver, Party Receiver, Barrel[] Barrels)
{
    public Edit[] Edits { get; init; } = [];
}

/// <summary>The scenes of the fixture. The starts and barrels of the first six are those of Asset Studio's.</summary>
internal static class Scenes
{
    private const float Tight = 0.41f, Spacing = 0.88f, LineAt = 0.1f, ShortBy = 0.34f;
    private const int InLine = 9, MiddleOfLine = InLine / 2;

    private static readonly Barrel[] Line = [.. Enumerable.Range(0, InLine).Select(index => new Barrel(new(LineAt, 0, (index - MiddleOfLine) * Spacing), Tight))];

    public static readonly Scene Crossing = new("Crossing paths",
        One(-3.65f, 1.4f, 88, 1.18f, new(3.9f, 0, 2.6f)), One(3.12f, -1.85f, -45, 0.96f, new(-3.9f, 0, -2.4f)), [At(-1.4f, 0.46f), At(1.83f, 1.63f), At(0.18f, -1.97f)]);

    public static readonly Scene Around = new("Around the barrels",
        One(-3.7f, -1.36f, 45, 1.1f, new(-3.9f, 0, 2.4f)), One(3.48f, 0.68f, -110, 1.23f, new(4.2f, 0, -2.2f)),
        [At(-1.44f, -0.78f), At(-0.59f, -0.49f), At(0.21f, -0.18f), At(1.89f, 1.08f)]);

    public static readonly Scene SameSide = new("Same side",
        One(-3.81f, 1.83f, -75, 1.24f, new(3.8f, 0, 2.2f)), One(-1.8f, -2.1f, -125, 0.81f, new(3.6f, 0, -2.2f)), [At(-2.49f, -0.65f), At(2.22f, 0.56f)]);

    public static readonly Scene RightAngle = new("Right angle",
        One(-3.43f, -1.79f, 90, 1.16f, new(-4.2f, 0, 1.6f)), One(0.62f, 2.19f, 180, 0.91f, new(4.2f, 0, 2.4f)), [At(-2.03f, 0.87f), At(1.27f, -1.73f), At(3.15f, 0.46f)]);

    public static readonly Scene OpenLane = new("Open lane", One(-4.24f, -0.4f, 85, 1.24f, new(4.4f, 0, -1.6f)), One(3.87f, 0.41f, -80, 1.13f, new(-4.4f, 0, 1.6f)), []);

    public static readonly Scene RoadClosed = new("Road closed",
        One(-3.39f, 1.11f, 100, 1.1f, new(-4.2f, 0, -2)), One(2.66f, -1.28f, -58, 1, new(4.2f, 0, 2)), Line) { Edits = [new(6, MiddleOfLine + 1, null), new(6, MiddleOfLine + 2, null)] };

    /// <summary>The line is put down across both ways while they walk, and two barrels of it are taken away again.</summary>
    public static readonly Scene ClosedOnTheWay = OpenLane with
    {
        Name = "Closed on the way", Edits = [.. Line.Select((one, index) => new Edit(1.6f, index, one)), new(7, MiddleOfLine - 1, null), new(7, MiddleOfLine - 2, null)],
    };

    /// <summary>A barrel is put down where they meant to meet.</summary>
    public static readonly Scene Another = OpenLane with { Name = "Another place", Edits = [new(1.4f, 0, At(-0.4f, -0.2f)), new(1.4f, 1, At(0.5f, 0.3f))] };

    public static readonly Scene Late = Crossing with { Name = "One is late", Receiver = Crossing.Receiver with { BusyFor = 4 } };
    public static readonly Scene TooLate = Crossing with { Name = "One is too late", Receiver = Crossing.Receiver with { BusyFor = 60 } };
    public static readonly Scene Declined = RightAngle with { Name = "Declined", Receiver = RightAngle.Receiver with { Willing = false } };
    public static readonly Scene OutOfReach = RightAngle with { Name = "Out of reach", Receiver = RightAngle.Receiver with { StandsOff = ShortBy } };

    public static readonly Scene[] All = [Crossing, Around, SameSide, RightAngle, OpenLane, RoadClosed, ClosedOnTheWay, Another, Late, TooLate, Declined, OutOfReach];

    private static Barrel At(float x, float z) => new(new(x, 0, z));

    // Studio's yaws go from +z towards +x, the Engine's from -z towards +x.
    private static Party One(float x, float z, float degrees, float speed, Vector3 leaves) =>
        new(new(x, 0, z), MathF.PI - float.DegreesToRadians(degrees), leaves, speed);
}
