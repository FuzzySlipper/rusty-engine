using System.Numerics;

namespace CsharpQuarter;

/// <summary>
/// An evening without a hand on it. A lamp falls and later the weather turns: those two are all that is done here. The rest
/// is the camera, which waits for what the fire, the powder and the water do by themselves, and goes on without what does
/// not come.
/// </summary>
internal sealed class Show
{
    private const float LampFalls = 3, CloudsCome = 50, RainComes = 62, Wind = 9, WindTo = 176, Rain = 90;

    /// <summary>What the camera looks at, from where to where it goes meanwhile, how long at least, and what it waits for no longer than the most.</summary>
    private sealed record Scene(string Name, Vector3 From, Vector3 To, Vector3 Look, Vector3 LookLater, float Least, float Most, Func<Product, bool>? Until = null);

    private static readonly Scene[] Scenes =
    [
        new("the quarter in the evening", new(44, 13, 46), new(41, 11.5f, 44), new(20, 4, 20), new(22, 4, 21), 7, 7),
        new("the yard", new(11.4f, 5.6f, 6), new(12.8f, 5.2f, 7), new(25, 3.8f, 17), new(26, 3.8f, 18), 6, 6),
        new("a lamp falls", new(33.6f, 5, 21), new(32.9f, 4.8f, 22), new(28, 3.6f, 27), new(28, 3.8f, 27), 13, 13),
        new("they run", new(19.2f, 6.2f, 1.4f), new(19.2f, 5.8f, 2.2f), new(22, 3.6f, 18), new(23, 3.8f, 19), 14, 14),
        new("the warehouse burns", new(36, 5, 18.5f), new(35, 4.8f, 19.5f), new(28, 4, 28), new(28, 4.2f, 27), 11, 11),
        new("the lane", new(23.4f, 5.2f, 14), new(24, 4.9f, 16.5f), new(25.4f, 4.4f, 24), new(25, 4.4f, 25), 5, 60, product => product.TrailBurns),
        new("spilt powder", new(23.6f, 4.8f, 20.4f), new(23.4f, 4.4f, 21), new(24.6f, 3, 23.6f), new(22.6f, 3, 25.2f), 8, 8),
        new("over the canal", new(38, 8, 44), new(36, 8, 45), new(27, 4.5f, 27), new(26, 4.5f, 27), 8, 8, Soon),
        new("the kegs", new(15, 2.2f, 22.5f), new(15.2f, 1.9f, 23), new(20, 0.9f, 24.5f), new(17.4f, 0.8f, 28), 6, 30, Soon),
        new("from the quay", new(30, 8.2f, 46), new(29.4f, 8, 45.7f), new(17.5f, 3.6f, 29), new(17.5f, 3.4f, 29), 2, 20, product => product.PowderGone),
        new("the wall is gone", new(29.4f, 8, 45.7f), new(25, 6.4f, 43.5f), new(17.5f, 3.4f, 29), new(17, 2.6f, 29), 9, 9),
        new("the tavern's cellar", new(12.2f, 2.35f, 21), new(11.4f, 2.4f, 20.8f), new(8, 1, 29), new(8, 1.4f, 29), 7, 7),
        new("the workshop", new(19.2f, 6.2f, 8), new(19.6f, 5.8f, 10), new(20, 3.6f, 24), new(20, 3.8f, 25), 9, 9),
        new("over the roofs", new(43, 14, 44), new(38, 15, 46), new(25, 4, 24), new(24, 4, 25), 18, 18),
        new("the lane in the rain", new(23.4f, 5, 14), new(24, 4.7f, 16), new(25, 4.4f, 24), new(25, 4.4f, 25), 12, 12),
        new("the storm", new(6, 12, 45), new(10, 13, 47), new(22, 4, 24), new(23, 4, 24), 16, 16),
        new("what is left", new(12, 7, 5), new(14, 8, 4), new(26, 4, 22), new(26, 4, 22), 25, 25),
    ];

    /// <summary>So long before the powder goes off one wants to be out of the cellar.</summary>
    private static bool Soon(Product product) => product.PowderGone || product.FuseSeconds is < 4.5f;

    private int scene;
    private float since, sinceStart, sinceBang = -1;

    public string Name => Scenes[Math.Min(scene, Scenes.Length - 1)].Name;
    public bool Over => scene >= Scenes.Length;

    /// <summary>Goes on by so many seconds, and says from where to look at what.</summary>
    public (Vector3 Eye, Vector3 Target) Step(Product product, float seconds)
    {
        const int lampScene = 2;
        float was = since, wasBang = sinceBang;
        since += seconds;
        sinceStart += seconds;
        if (scene == lampScene && was < LampFalls && since >= LampFalls) product.DropLamp();
        if (sinceBang >= 0 || product.PowderGone || sinceStart > LongestWait) sinceBang = Math.Max(sinceBang, 0) + seconds;
        if (wasBang < CloudsCome && sinceBang >= CloudsCome) product.Weather(Wind, WindTo, 0);
        if (wasBang < RainComes && sinceBang >= RainComes) product.Weather(Wind, WindTo, Rain);
        Scene now = Scenes[scene];
        float share = Math.Min(since / Math.Max(now.Most, 1), 1);
        (Vector3 Eye, Vector3 Target) view = (Vector3.Lerp(now.From, now.To, share), Vector3.Lerp(now.Look, now.LookLater, share));
        if (since >= now.Most || since >= now.Least && now.Until?.Invoke(product) == true) (scene, since) = (scene + 1, 0);
        return view;
    }

    /// <summary>The weather turns even if the powder never goes off.</summary>
    private const float LongestWait = 150;
}
