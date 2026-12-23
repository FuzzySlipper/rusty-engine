using System.Numerics;

namespace CsharpCoastline;

/// <summary>
/// An anchor chain: a length of iron whose weight lies along the bottom until the ship's pull lifts it. It
/// holds softly while there is chain left to lift and hard once there is none.
/// </summary>
internal readonly record struct Chain(float Length, float Weight)
{
    /// <summary>Newtons for each metre a taut chain is pulled past its length.</summary>
    private const float Stretch = 90_000;
    private const float LeastPull = 1;
    private const int Halvings = 24;

    /// <summary>The level pull at the ship, in newtons, for a hawse this high over the anchor and this far off.</summary>
    internal float Pull(float height, float away)
    {
        if (away <= Length - height) return 0;
        float most = Weight * (Length * Length / height - height) / 2, taut = Reach(height, most);
        if (away >= taut) return most + Stretch * (away - taut);
        float low = LeastPull, high = most;
        for (int step = 0; step < Halvings; step++)
        {
            float middle = (low + high) / 2;
            if (Reach(height, middle) < away) low = middle;
            else high = middle;
        }
        return low;
    }

    /// <summary>What of it hangs clear of the bottom.</summary>
    internal float Lifted(float height, float pull) => MathF.Min(MathF.Sqrt(height * (height + 2 * pull / Weight)), Length);

    /// <summary>How high it hangs so far along from the anchor.</summary>
    internal float Rise(float height, float away, float pull, float along)
    {
        float bend = MathF.Max(pull, LeastPull) / Weight, span = bend * MathF.Acosh(1 + height / bend), from = away - span;
        // Taut, it is all but a straight line from the anchor.
        if (from < 0) return height * along / away;
        return along <= from ? 0 : bend * (MathF.Cosh((along - from) / bend) - 1);
    }

    private float Reach(float height, float pull)
    {
        float bend = pull / Weight;
        return Length - Lifted(height, pull) + bend * MathF.Acosh(1 + height / bend);
    }
}
