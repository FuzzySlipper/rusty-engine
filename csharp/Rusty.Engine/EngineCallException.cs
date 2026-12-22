using System.Text;

namespace Rusty.Engine;

/// <summary>An Engine service refused a call; <see cref="Diagnostics"/> say why.</summary>
public sealed class EngineCallException : Exception
{
    public EngineCallException(string service, string operation, int status)
        : this(service, operation, status, ReadOnlyMemory<EngineDiagnostic>.Empty) { }

    public EngineCallException(string service, string operation, int status, ReadOnlyMemory<EngineDiagnostic> diagnostics)
        : base(Describe(service, operation, status, diagnostics))
    {
        Service = service;
        Operation = operation;
        Status = status;
        Diagnostics = diagnostics;
    }

    public string Service { get; }
    public string Operation { get; }
    public int Status { get; }
    public ReadOnlyMemory<EngineDiagnostic> Diagnostics { get; }

    private static string Describe(string service, string operation, int status, ReadOnlyMemory<EngineDiagnostic> diagnostics)
    {
        var text = new StringBuilder($"Rusty Engine {service}.{operation} returned status {status}.");
        foreach (EngineDiagnostic diagnostic in diagnostics.Span)
            text.Append(' ').Append(diagnostic.Code).Append(": ").Append(diagnostic.Message);
        return text.ToString();
    }
}
