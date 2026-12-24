using System.Diagnostics;
using System.Globalization;

namespace CsharpQuarter;

/// <summary>What one can leave out, to see what it costs or does.</summary>
[Flags]
internal enum Without { Nothing = 0, People = 1, Water = 2, Smoke = 4, Flames = 8 }

/// <summary>What the update spends on each part, on average and at worst, since it was last asked.</summary>
internal sealed class Clock
{
    private readonly Dictionary<string, (double Sum, double Worst)> parts = [];
    private readonly Dictionary<string, double> now = [];
    private int updates;

    public T Time<T>(string part, Func<T> work)
    {
        long began = Stopwatch.GetTimestamp();
        T made = work();
        Add(part, Stopwatch.GetElapsedTime(began).TotalMilliseconds);
        return made;
    }

    public void Time(string part, Action work)
    {
        long began = Stopwatch.GetTimestamp();
        work();
        Add(part, Stopwatch.GetElapsedTime(began).TotalMilliseconds);
    }

    /// <summary>Ends an update that took so long altogether.</summary>
    public void Tick(double milliseconds)
    {
        Add("all", milliseconds);
        updates++;
        foreach ((string part, double spent) in now)
        {
            (double sum, double worst) = parts.GetValueOrDefault(part);
            parts[part] = (sum + spent, Math.Max(worst, spent));
        }
        now.Clear();
    }

    public string Read()
    {
        string read = string.Create(CultureInfo.InvariantCulture, $"over {updates} updates, mean and worst ms:\n") + string.Join("\n", parts.OrderByDescending(part => part.Value.Sum)
            .Select(part => string.Create(CultureInfo.InvariantCulture, $"{part.Key,-14}{part.Value.Sum / Math.Max(updates, 1),8:0.000}{part.Value.Worst,10:0.00}")));
        parts.Clear();
        updates = 0;
        return read;
    }

    private void Add(string part, double spent) => now[part] = now.GetValueOrDefault(part) + spent;
}
