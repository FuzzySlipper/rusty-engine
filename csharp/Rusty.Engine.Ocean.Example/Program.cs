using Rusty.Engine;
using Rusty.Engine.Testing;

using EngineTestHost host = EngineTestHost.Create();
host.Call(Shore.Swim);
host.Call(Shore.Storm);
Console.WriteLine("A cove was swum in and a storm came up over it.");

internal static class Check
{
    public static void That(bool holds, string what)
    {
        if (!holds) throw new InvalidOperationException($"Not so: {what}.");
    }

    public static void Near(float value, float expected, float within, string what) =>
        That(MathF.Abs(value - expected) <= within, $"{what}: {value}, not {expected}");
}
