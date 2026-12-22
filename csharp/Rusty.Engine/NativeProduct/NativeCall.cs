namespace Rusty.Engine.NativeProduct;

/// <summary>Turns a refused Engine call into the exception its caller sees.</summary>
internal static unsafe class NativeCall
{
    private const int Accepted = 1;

    internal static void Require(string service, string operation, int status)
    {
        if (status != Accepted) throw new EngineCallException(service, operation, status);
    }

    internal static void Require(string service, string operation, int status, NativeOperationErrorReceipt error)
    {
        if (status != Accepted) throw new EngineCallException(service, operation, status, CopyDiagnostics(error));
    }

    // The receipt borrows bridge storage that the next call on that service replaces.
    private static ReadOnlyMemory<EngineDiagnostic> CopyDiagnostics(NativeOperationErrorReceipt error)
    {
        if (error.diagnostics_len == 0) return ReadOnlyMemory<EngineDiagnostic>.Empty;
        if (error.diagnostics is null) throw new InvalidOperationException("Native operation receipt had diagnostics without storage.");
        EngineDiagnostic[] copy = new EngineDiagnostic[checked((int)error.diagnostics_len)];
        for (int index = 0; index < copy.Length; index++)
        {
            NativeEngineDiagnostic value = error.diagnostics[index];
            copy[index] = new EngineDiagnostic(
                NativeConversions.CopyUtf8(value.code),
                NativeConversions.CopyUtf8(value.message),
                NativeConversions.CopyUtf8(value.source));
        }
        return copy;
    }
}
