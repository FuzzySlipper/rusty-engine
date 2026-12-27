namespace Rusty.Engine.NativeProduct
{
    internal static class EngineCallLane
    {
        internal static void Check(string service, string operation) { }
    }
}

namespace Rusty.Engine
{
    internal static class EngineCalls
    {
        internal static long Begin() => 0;
        internal static void End(string service, string operation, long began) { }
    }
}
