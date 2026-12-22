using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using ClangSharp.Interop;

if (args.Length != 6) throw new ArgumentException("usage: BindingGenerator <header> <contracts.cs> <values.cs> <inputs-dir> <clang-resource-dir> <rust-identity.rs>");
// ClangSharp looks for libclang under its own LLVM version's names; parse with the
// libclang of the clang whose resource directory is given, whatever its version.
// Where that clang keeps no libclang.so beside it (Windows), ClangSharp's own search runs.
string clangLibrary = Path.GetFullPath(Path.Combine(args[4], "..", "..", "libclang.so"));
clang.ResolveLibrary += (name, _, _) => name == "libclang" && NativeLibrary.TryLoad(clangLibrary, out nint handle) ? handle : 0;
BindingModel model = BindingModel.Parse(args[0], args[4]);
Directory.CreateDirectory(Path.GetDirectoryName(args[1])!);
Directory.CreateDirectory(args[3]);
WriteIfChanged(args[1], Emit.Contracts(model));
WriteIfChanged(args[2], Emit.Values(model));
WriteIfChanged(Path.Combine(args[3], "Interop.g.cs"), Emit.Interop(model));
WriteIfChanged(Path.Combine(args[3], "EngineServiceImplementations.g.cs"), Emit.Implementations(model));
WriteIfChanged(Path.Combine(args[3], "EngineFake.g.cs"), Emit.Fake(model));
AbiIdentity identity = AbiIdentity.From(model);
WriteIfChanged(Path.Combine(args[3], "AbiIdentity.g.cs"), Emit.AbiIdentity(identity));
WriteIfChanged(args[5], Emit.RustAbiIdentity(identity));

static void WriteIfChanged(string path, string content)
{
    if (File.Exists(path) && File.ReadAllText(path) == content) return;
    Directory.CreateDirectory(Path.GetDirectoryName(path)!);
    File.WriteAllText(path, content);
}

internal sealed record FixedArray(string ElementType, long Length);
// Doc is the declaration's Rust doc comment as cbindgen carried it, cleaned for
// C# XML docs; it is not part of the ABI identity.
internal sealed record Field(string Name, string Type, FixedArray? Array = null, long Offset = 0, string? Doc = null);
internal sealed record Struct(string Name, IReadOnlyList<Field> Fields, long Size, long Alignment, string? Doc = null);
internal sealed record EnumMember(string Name, long Value, string? Doc = null);
internal sealed record Enum(string Name, IReadOnlyList<EnumMember> Members, string UnderlyingType, string? Doc = null);
internal sealed record Callback(string Name, string ReturnType, IReadOnlyList<string> Parameters);
// Field is the service's table in NativeEngineApi.
internal sealed record Service(string Name, string Field, IReadOnlyList<(string Name, string Callback)> Operations);
internal sealed record DestroyOperation(Service Owner, string Name);
internal sealed record AbiIdentity(byte[] Hash)
{
    internal static AbiIdentity From(BindingModel model)
    {
        // The fingerprint is a canonical rendering of the parsed C ABI model,
        // not generated source text. Any crossed layout, enum, or callback
        // signature changes this exact input deterministically.
        StringBuilder input = new("target=x86_64-unknown-linux-gnu;c-abi=cdecl;pointer-bits=64\n");
        foreach (Struct value in model.Structs.Values.OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            input.Append("struct ").Append(value.Name).Append(" size=").Append(value.Size).Append(" align=").Append(value.Alignment).Append('\n');
            foreach (Field field in value.Fields)
            {
                input.Append(" field ").Append(field.Name).Append(' ').Append(field.Type).Append(" offset=").Append(field.Offset);
                if (field.Array is FixedArray array) input.Append("[").Append(array.Length).Append(':').Append(array.ElementType).Append(']');
                input.Append('\n');
            }
        }
        foreach (Enum value in model.Enums.Values.OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            input.Append("enum ").Append(value.Name).Append(" underlying=").Append(value.UnderlyingType).Append('\n');
            foreach (EnumMember member in value.Members) input.Append(" member ").Append(member.Name).Append('=').Append(member.Value).Append('\n');
        }
        foreach (Callback value in model.Callbacks.Values.OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            input.Append("callback ").Append(value.Name).Append(' ').Append(value.ReturnType).Append('(')
                .Append(string.Join(",", value.Parameters)).Append(")\n");
        }
        return new AbiIdentity(SHA256.HashData(Encoding.UTF8.GetBytes(input.ToString())));
    }

    internal ulong Word(int offset) => BitConverter.ToUInt64(Hash, offset);
}

internal sealed class BindingModel
{
    public required IReadOnlyDictionary<string, Struct> Structs { get; init; }
    public required IReadOnlyDictionary<string, Enum> Enums { get; init; }
    public required IReadOnlyDictionary<string, Callback> Callbacks { get; init; }
    public required IReadOnlyList<Service> Services { get; init; }

    public static unsafe BindingModel Parse(string header, string clangResourceDirectory)
    {
        using CXIndex index = CXIndex.Create(false, false);
        using CXTranslationUnit unit = CXTranslationUnit.Parse(index, header,
            ["-x", "c", "-std=c11", "--target=x86_64-unknown-linux-gnu", $"-resource-dir={clangResourceDirectory}"], [], CXTranslationUnit_Flags.CXTranslationUnit_None);
        List<CXCursor> declarations = Children(unit.Cursor);
        Dictionary<string, Struct> structs = declarations.Where(cursor => cursor.Kind == CXCursorKind.CXCursor_StructDecl && cursor.IsDefinition && cursor.Spelling.ToString().StartsWith("Native", StringComparison.Ordinal))
            .Select(cursor => new Struct(cursor.Spelling.ToString(), Children(cursor).Where(field => field.Kind == CXCursorKind.CXCursor_FieldDecl).Select(ParseField).ToArray(), cursor.Type.SizeOf, cursor.Type.AlignOf, Doc(cursor)))
            .GroupBy(value => value.Name).ToDictionary(group => group.Key, group => group.First(), StringComparer.Ordinal);
        Dictionary<string, Enum> enums = declarations.Where(cursor => cursor.Kind == CXCursorKind.CXCursor_EnumDecl && cursor.IsDefinition && cursor.Spelling.ToString().StartsWith("Native", StringComparison.Ordinal))
            .Select(cursor => new Enum(cursor.Spelling.ToString(), Children(cursor).Where(member => member.Kind == CXCursorKind.CXCursor_EnumConstantDecl).Select(member => new EnumMember(member.Spelling.ToString(), member.EnumConstantDeclValue, Doc(member))).ToArray(), cursor.EnumDecl_IntegerType.Spelling.ToString(), Doc(cursor)))
            .GroupBy(value => value.Name).ToDictionary(group => group.Key, group => group.First(), StringComparer.Ordinal);
        Dictionary<string, Callback> callbacks = declarations.Where(cursor => cursor.Kind == CXCursorKind.CXCursor_TypedefDecl && cursor.Spelling.ToString().StartsWith("Native", StringComparison.Ordinal))
            .Select(cursor => new Callback(cursor.Spelling.ToString(), cursor.Type.CanonicalType.Spelling.ToString().Split(" (*)", StringSplitOptions.None)[0], Children(cursor).Where(parameter => parameter.Kind == CXCursorKind.CXCursor_ParmDecl).Select(parameter => parameter.Type.Spelling.ToString()).ToArray()))
            .Where(callback => callback.Parameters.Count > 0).GroupBy(value => value.Name).ToDictionary(group => group.Key, group => group.First(), StringComparer.Ordinal);
        if (!structs.TryGetValue("NativeEngineApi", out Struct? engine)) throw new InvalidOperationException("NativeEngineApi was not found in the generated cbindgen header.");
        Service[] services = engine.Fields.Select(field =>
        {
            string table = Bare(field.Type);
            if (!structs.TryGetValue(table, out Struct? tableStruct) || !table.EndsWith("Api", StringComparison.Ordinal)) throw new InvalidOperationException($"NativeEngineApi field {field.Name} has unsupported table type {field.Type}.");
            var operations = tableStruct.Fields.Where(operation => operation.Name != "context").Select(operation =>
            {
                if (!callbacks.TryGetValue(Bare(operation.Type), out Callback? callback)) throw new InvalidOperationException($"{table}.{operation.Name} references non-callback type {operation.Type}.");
                Validate(table, operation.Name, callback, structs, enums);
                return (operation.Name, callback.Name);
            }).ToArray();
            return new Service(table["Native".Length..^"Api".Length], field.Name, operations);
        }).ToArray();
        return new BindingModel { Structs = structs, Enums = enums, Callbacks = callbacks, Services = services };
    }

    /// <summary>
    /// A declaration's doc comment as XML doc text: comment markers and line
    /// breaks dropped, `code` as &lt;c&gt;, blank lines as paragraph breaks.
    /// </summary>
    private static string? Doc(CXCursor cursor)
    {
        string raw = cursor.RawCommentText.ToString();
        if (string.IsNullOrWhiteSpace(raw)) return null;
        List<string> paragraphs = [];
        StringBuilder current = new();
        foreach (string line in raw.Replace("\r", "").Split('\n'))
        {
            string text = line.Trim();
            if (text.StartsWith("/**", StringComparison.Ordinal)) text = text[3..];
            else if (text.StartsWith("///", StringComparison.Ordinal)) text = text[3..];
            if (text.EndsWith("*/", StringComparison.Ordinal)) text = text[..^2];
            text = text.Trim();
            if (text.StartsWith('*')) text = text[1..].Trim();
            if (text.Length == 0)
            {
                if (current.Length > 0) paragraphs.Add(current.ToString());
                current.Clear();
                continue;
            }
            if (current.Length > 0) current.Append(' ');
            current.Append(text);
        }
        if (current.Length > 0) paragraphs.Add(current.ToString());
        if (paragraphs.Count == 0) return null;
        static string Xml(string text)
        {
            string escaped = text.Replace("&", "&amp;").Replace("<", "&lt;").Replace(">", "&gt;");
            string[] parts = escaped.Split('`');
            StringBuilder output = new();
            for (int index = 0; index < parts.Length; index++)
            {
                // Odd parts were between backticks; an unpaired one stays literal.
                if (index % 2 == 1 && index < parts.Length - 1) output.Append("<c>").Append(parts[index]).Append("</c>");
                else if (index % 2 == 1) output.Append('`').Append(parts[index]);
                else output.Append(parts[index]);
            }
            return output.ToString();
        }
        return string.Join("<para/>", paragraphs.Select(Xml));
    }

    private static Field ParseField(CXCursor cursor)
    {
        CXType type = cursor.Type;
        FixedArray? array = null;
        if (type.kind == CXTypeKind.CXType_ConstantArray)
        {
            long length = type.ArraySize;
            CXType element = type.ArrayElementType;
            if (length <= 0 || length > int.MaxValue)
            {
                throw new InvalidOperationException($"Native field {cursor.Spelling} has unsupported fixed-array length {length}.");
            }
            if (element.kind == CXTypeKind.CXType_ConstantArray)
            {
                throw new InvalidOperationException($"Native field {cursor.Spelling} has an unsupported nested fixed array.");
            }
            array = new FixedArray(element.Spelling.ToString(), length);
        }
        return new Field(cursor.Spelling.ToString(), type.Spelling.ToString(), array, cursor.OffsetOfField, Doc(cursor));
    }

    private static void Validate(string family, string method, Callback callback, IReadOnlyDictionary<string, Struct> structs, IReadOnlyDictionary<string, Enum> enums)
    {
        string signature = $"{callback.ReturnType} ({string.Join(", ", callback.Parameters)})";
        if (callback.ReturnType is not "int" and not "int32_t" || callback.Parameters[0] != "void *") Fail(family, method, signature, "expected context-first int32 status call");
        string[] parameters = callback.Parameters.Skip(1).ToArray();
        if (HasOperationErrorReceipt(parameters))
        {
            ValidateOperationErrorReceipt(family, method, signature, structs, enums);
            parameters = parameters[..^1];
        }
        if (parameters.Length == 0) Fail(family, method, signature, "service calls require one supported input or out receipt");
        if (parameters[^1].Contains('*', StringComparison.Ordinal) && !IsExactBorrowedPointer(parameters[^1]) && !IsExactOutPointer(parameters[^1])) Fail(family, method, signature, $"final pointer {parameters[^1]} must be exactly const T * input or T * out receipt");
        bool hasReceipt = IsExactOutPointer(parameters[^1]);
        int inputs = hasReceipt ? parameters.Length - 1 : parameters.Length;
        if (hasReceipt)
        {
            string receipt = Bare(parameters[^1]);
            if (IsBorrowedResult(receipt, structs)) ValidateBorrowedResult(family, method, signature, receipt, structs, enums);
            else ValidateFixedType(family, method, signature, receipt, structs, enums, new HashSet<string>(StringComparer.Ordinal), "out receipt", sent: false);
        }
        if (inputs == 0 && hasReceipt) return;
        if (inputs == 2 && IsExactBorrowedPointer(parameters[0]) && Bare(parameters[1]) == "size_t")
        {
            if (Bare(parameters[0]) == "NativeInputMapping") return;
            ValidateFixedType(family, method, signature, Bare(parameters[0]), structs, enums, new HashSet<string>(StringComparer.Ordinal), "pointer/count span element", sent: true);
            return;
        }
        if (inputs > 1 && IsExactBorrowedPointer(parameters[inputs - 1]))
        {
            for (int index = 0; index < inputs - 1; index++)
            {
                string leading = parameters[index];
                if (leading.Contains('*', StringComparison.Ordinal)) Fail(family, method, signature, $"unsupported leading pointer input {leading}");
                ValidateFixedType(family, method, signature, Bare(leading), structs, enums, new HashSet<string>(StringComparer.Ordinal), "leading direct input", sent: true);
            }
            string borrowed = parameters[inputs - 1];
            string borrowedBare = Bare(borrowed);
            if (!structs.TryGetValue(borrowedBare, out Struct? request) || request is null) { Fail(family, method, signature, $"borrowed input {borrowed} does not name an emitted struct"); return; }
            ValidateBorrowedRequest(family, method, signature, request, structs, enums, new HashSet<string>(StringComparer.Ordinal));
            return;
        }
        if (inputs != 1) Fail(family, method, signature, "expected one input (or one pointer/count span) plus optional out receipt");
        string input = parameters[0];
        string bare = Bare(input);
        if (IsExactBorrowedPointer(input))
        {
            if (!structs.TryGetValue(bare, out Struct? request) || request is null) { Fail(family, method, signature, $"borrowed input {input} does not name an emitted struct"); return; }
            ValidateBorrowedRequest(family, method, signature, request, structs, enums, new HashSet<string>(StringComparer.Ordinal));
            return;
        }
        if (input.Contains('*', StringComparison.Ordinal)) Fail(family, method, signature, $"unsupported pointer input {input}");
        ValidateFixedType(family, method, signature, bare, structs, enums, new HashSet<string>(StringComparer.Ordinal), "direct input", sent: true);
    }

    private static void ValidateOperationErrorReceipt(string family, string method, string signature, IReadOnlyDictionary<string, Struct> structs, IReadOnlyDictionary<string, Enum> enums)
    {
        if (!structs.TryGetValue("NativeOperationErrorReceipt", out Struct? value) || value is null) { Fail(family, method, signature, "operation error receipt was not emitted"); return; }
        if (value.Fields.Count != 2
            || value.Fields[0].Name != "diagnostics" || Bare(value.Fields[0].Type) != "NativeEngineDiagnostic"
            || value.Fields[1].Name != "diagnostics_len" || Bare(value.Fields[1].Type) != "size_t")
        {
            Fail(family, method, signature, "NativeOperationErrorReceipt must be a borrowed diagnostics/diagnostics_len collection");
        }
    }

    private static void ValidateFixedType(string family, string method, string signature, string type, IReadOnlyDictionary<string, Struct> structs, IReadOnlyDictionary<string, Enum> enums, HashSet<string> seen, string role, bool sent)
    {
        if (IsScalar(type)) return;
        if (enums.TryGetValue(type, out Enum? enumValue))
        {
            if (sent) ValidateSentEnum(family, method, signature, enumValue, role);
            return;
        }
        if (!structs.TryGetValue(type, out Struct? value) || value is null) { Fail(family, method, signature, $"{role} {type} is not a supported scalar or emitted native struct"); return; }
        if (type.EndsWith("Api", StringComparison.Ordinal) || type is "NativeProductApi" or "NativeProductCreateArgs" or "NativeProductUpdateArgs") Fail(family, method, signature, $"{role} {type} is an API/product table rather than a fixed value");
        if (type is "NativeUtf8Slice" or "NativeByteSlice" or "NativeWritableByteSlice" or "NativeStructuredValue") Fail(family, method, signature, $"{role} {type} is only supported as a specially marshalled request field");
        if (!seen.Add(type)) return;
        foreach (Field field in value.Fields)
        {
            if (field.Type.Contains('*', StringComparison.Ordinal)) Fail(family, method, signature, $"{role} {type}.{field.Name} ({field.Type}) is borrowed and cannot be emitted by-value");
            if (field.Array is FixedArray array)
            {
                ValidateFixedType(family, method, signature, Bare(array.ElementType), structs, enums, seen, $"{role} fixed-array element {type}.{field.Name}", sent);
                continue;
            }
            string nested = Bare(field.Type);
            if (nested is "NativeUtf8Slice" or "NativeByteSlice" or "NativeWritableByteSlice" or "NativeStructuredValue") Fail(family, method, signature, $"{role} {type}.{field.Name} ({field.Type}) requires request-only marshalling");
            ValidateFixedType(family, method, signature, nested, structs, enums, seen, $"{role} field {type}.{field.Name}", sent);
        }
    }

    // A borrowed result is Engine-owned memory that stays valid until the next
    // call on the same service context. The generated caller copies it before
    // returning, so it needs no handle and no destroy call.
    internal static bool IsBorrowedResult(string type, IReadOnlyDictionary<string, Struct> structs) =>
        structs.TryGetValue(type, out Struct? value)
        && value.Name.EndsWith("Result", StringComparison.Ordinal)
        && value.Fields.Any(field => field.Type.Contains('*', StringComparison.Ordinal));

    internal static bool IsOperationErrorReceipt(string type) => type == "NativeOperationErrorReceipt";
    internal static bool HasOperationErrorReceipt(IReadOnlyList<string> parameters) => parameters.Count > 0 && IsExactOutPointer(parameters[^1]) && IsOperationErrorReceipt(Bare(parameters[^1]));

    private static void ValidateBorrowedResult(string family, string method, string signature, string type, IReadOnlyDictionary<string, Struct> structs, IReadOnlyDictionary<string, Enum> enums)
    {
        Struct value = structs[type];
        if (type == "NativeByteResult")
        {
            if (value.Fields.Count != 2 || value.Fields[0].Name != "bytes" || !value.Fields[0].Type.Contains('*', StringComparison.Ordinal) || value.Fields[1].Name != "len" || Bare(value.Fields[1].Type) != "size_t")
                Fail(family, method, signature, "NativeByteResult must contain exactly bytes/len");
            return;
        }
        Field[] pointerFields = value.Fields.Where(field => field.Type.Contains('*', StringComparison.Ordinal)).ToArray();
        foreach (Field pointer in pointerFields)
        {
            int pointerIndex = value.Fields.ToList().IndexOf(pointer);
            if (pointerIndex + 1 >= value.Fields.Count || value.Fields[pointerIndex + 1].Name != $"{pointer.Name}_len" || Bare(value.Fields[pointerIndex + 1].Type) != "size_t")
            {
                Fail(family, method, signature, $"borrowed result {type}.{pointer.Name} requires adjacent _len");
                continue;
            }
            string element = Bare(pointer.Type);
            if (!structs.TryGetValue(element, out Struct? elementValue) || elementValue is null)
            {
                Fail(family, method, signature, $"borrowed result {type}.{pointer.Name} element {element} is not an emitted struct");
                continue;
            }
            ValidateResultElement(family, method, signature, elementValue, structs, enums, new HashSet<string>(StringComparer.Ordinal));
        }
        HashSet<string> collectionFields = pointerFields
            .SelectMany(pointer => new[] { pointer.Name, $"{pointer.Name}_len" })
            .ToHashSet(StringComparer.Ordinal);
        Field[] metadataFields = value.Fields.Where(field => field.Name != "handle" && !collectionFields.Contains(field.Name)).ToArray();
        if (pointerFields.Length == 0 && metadataFields.Length == 0)
        {
            Fail(family, method, signature, $"borrowed result {type} must contain a bounded collection or copied metadata");
            return;
        }
        foreach (Field metadata in metadataFields)
        {
            ValidateResultMetadata(family, method, signature, metadata, structs, enums, new HashSet<string>(StringComparer.Ordinal));
        }
    }

    private static void ValidateResultMetadata(string family, string method, string signature, Field field, IReadOnlyDictionary<string, Struct> structs, IReadOnlyDictionary<string, Enum> enums, HashSet<string> seen)
    {
        string type = Bare(field.Type);
        if (field.Type.Contains('*', StringComparison.Ordinal) || type.EndsWith("Handle", StringComparison.Ordinal))
        {
            Fail(family, method, signature, $"result metadata {field.Name} ({field.Type}) must be a copied fixed value, not borrowed memory or a retained handle");
            return;
        }
        if (IsScalar(type) || enums.ContainsKey(type)) return;
        if (!structs.TryGetValue(type, out Struct? value) || value is null)
        {
            Fail(family, method, signature, $"result metadata {field.Name} ({field.Type}) is not a supported fixed value");
            return;
        }
        // Result metadata may carry a borrowed UTF-8 slice; the generated
        // receipt copies it before returning.
        if (type == "NativeUtf8Slice") return;
        if (type.EndsWith("Api", StringComparison.Ordinal) || type is "NativeProductApi" or "NativeProductCreateArgs" or "NativeProductUpdateArgs" or "NativeByteSlice" or "NativeWritableByteSlice" or "NativeStructuredValue")
        {
            Fail(family, method, signature, $"result metadata {field.Name} ({field.Type}) is not a supported fixed value");
            return;
        }
        if (!seen.Add(type)) return;
        foreach (Field nested in value.Fields) ValidateResultMetadata(family, method, signature, nested, structs, enums, seen);
    }

    private static void ValidateResultElement(string family, string method, string signature, Struct value, IReadOnlyDictionary<string, Struct> structs, IReadOnlyDictionary<string, Enum> enums, HashSet<string> seen)
    {
        if (!seen.Add(value.Name)) return;
        foreach (Field field in value.Fields)
        {
            string nested = Bare(field.Type);
            if (nested is "NativeUtf8Slice" or "NativeByteSlice") continue;
            if (field.Type.Contains('*', StringComparison.Ordinal)) { Fail(family, method, signature, $"result element {value.Name}.{field.Name} has unsupported pointer {field.Type}"); continue; }
            if (field.Array is FixedArray array)
            {
                ValidateFixedType(family, method, signature, Bare(array.ElementType), structs, enums, seen, $"result element fixed-array element {value.Name}.{field.Name}", sent: false);
                continue;
            }
            if (structs.TryGetValue(nested, out Struct? nestedValue) && nestedValue is not null)
            {
                ValidateResultElement(family, method, signature, nestedValue, structs, enums, seen);
            }
            else
            {
                ValidateFixedType(family, method, signature, nested, structs, enums, seen, $"result element {value.Name}.{field.Name}", sent: false);
            }
        }
    }

    private static void ValidateBorrowedRequest(string family, string method, string signature, Struct request, IReadOnlyDictionary<string, Struct> structs, IReadOnlyDictionary<string, Enum> enums, HashSet<string> seen)
    {
        if (request.Name.EndsWith("Api", StringComparison.Ordinal) || request.Name is "NativeProductApi" or "NativeProductCreateArgs" or "NativeProductUpdateArgs") Fail(family, method, signature, $"borrowed request {request.Name} is an API/product table");
        if (!seen.Add(request.Name)) return;
        for (int index = 0; index < request.Fields.Count; index++)
        {
            Field field = request.Fields[index];
            if (field.Type.Contains('*', StringComparison.Ordinal))
            {
                string pointed = Bare(field.Type);
                if (!IsExactBorrowedPointer(field.Type)) Fail(family, method, signature, $"borrowed request {request.Name}.{field.Name} ({field.Type}) must be exactly const T *");
                if (index + 1 >= request.Fields.Count || (request.Fields[index + 1].Name != $"{field.Name}_len" && request.Fields[index + 1].Name != $"{field.Name}_count") || Bare(request.Fields[index + 1].Type) != "size_t") Fail(family, method, signature, $"borrowed request {request.Name}.{field.Name} ({field.Type}) lacks an adjacent size_t _len/_count field");
                ValidateBorrowedSpanElement(family, method, signature, pointed, structs, enums);
                index++;
                continue;
            }
            string nested = Bare(field.Type);
            if (nested is "NativeUtf8Slice" or "NativeByteSlice" or "NativeWritableByteSlice") continue;
            if (nested == "NativeStructuredValue") continue;
            ValidateFixedType(family, method, signature, nested, structs, enums, seen, $"borrowed request field {request.Name}.{field.Name}", sent: true);
        }
    }

    /// A borrowed request span is synchronous input only. Its element may be a
    /// normal fixed value, or one shallow fixed struct with direct UTF-8/byte
    /// slices. The latter is marshalled by the generated call body into
    /// temporary backing storage; recursive graphs and further pointers stay
    /// outside the ABI grammar.
    private static void ValidateBorrowedSpanElement(string family, string method, string signature, string type, IReadOnlyDictionary<string, Struct> structs, IReadOnlyDictionary<string, Enum> enums)
    {
        if (IsScalar(type)) return;
        if (enums.TryGetValue(type, out Enum? element))
        {
            ValidateSentEnum(family, method, signature, element, "borrowed span element");
            return;
        }
        if (!structs.TryGetValue(type, out Struct? value) || value is null)
        {
            Fail(family, method, signature, $"borrowed span element {type} is not a supported scalar or emitted native struct");
            return;
        }
        if (type.EndsWith("Api", StringComparison.Ordinal) || type is "NativeProductApi" or "NativeProductCreateArgs" or "NativeProductUpdateArgs" or "NativeUtf8Slice" or "NativeByteSlice" or "NativeWritableByteSlice" or "NativeStructuredValue")
        {
            Fail(family, method, signature, $"borrowed span element {type} must be a fixed value or a shallow emitted struct");
            return;
        }
        foreach (Field field in value.Fields)
        {
            if (field.Type.Contains('*', StringComparison.Ordinal))
            {
                Fail(family, method, signature, $"borrowed span element {type}.{field.Name} ({field.Type}) cannot contain a pointer");
                continue;
            }
            string nested = Bare(field.Type);
            if (nested is "NativeUtf8Slice" or "NativeByteSlice") continue;
            if (nested is "NativeWritableByteSlice" or "NativeStructuredValue")
            {
                Fail(family, method, signature, $"borrowed span element {type}.{field.Name} ({field.Type}) is not a supported immediate field");
                continue;
            }
            ValidateFixedType(family, method, signature, nested, structs, enums, new HashSet<string>(StringComparer.Ordinal), $"borrowed span element {type}.{field.Name}", sent: true);
        }
    }

    private static bool IsExactOutPointer(string type) => !type.StartsWith("const ", StringComparison.Ordinal) && PointerLevel(type) == 1 && Bare(type) != "void";
    private static bool IsExactBorrowedPointer(string type) => type.StartsWith("const ", StringComparison.Ordinal) && PointerLevel(type) == 1 && Bare(type) != "void";
    private static int PointerLevel(string type) => type.Count(character => character == '*');
    // A C# field left at default sends 0, which the Rust enum must declare.
    private static void ValidateSentEnum(string family, string method, string signature, Enum value, string role)
    {
        if (!value.Members.Any(member => member.Value == 0)) Fail(family, method, signature, $"{role} {value.Name} has no member at 0, the value a C# default sends");
    }

    private static void Fail(string family, string method, string signature, string detail) => throw new InvalidOperationException($"unsupported {family}.{method} signature {signature}: {detail}.");

    private static unsafe List<CXCursor> Children(CXCursor cursor)
    {
        sChildren = [];
        clang.visitChildren(cursor, &CollectChild, null);
        return sChildren;
    }
    private static List<CXCursor> sChildren = [];
    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static unsafe CXChildVisitResult CollectChild(CXCursor cursor, CXCursor parent, void* clientData) { sChildren.Add(cursor); return CXChildVisitResult.CXChildVisit_Continue; }
    public static string Bare(string type) => type.Replace("const ", "", StringComparison.Ordinal).Replace("struct ", "", StringComparison.Ordinal).Replace("enum ", "", StringComparison.Ordinal).Replace(" *", "", StringComparison.Ordinal).Trim();
    public static bool IsScalar(string type) => type is "void" or "bool" or "_Bool" or "int" or "int16_t" or "int32_t" or "int64_t" or "uint16_t" or "uint32_t" or "uint64_t" or "size_t" or "float" or "double" or "uint8_t";
}

internal static class Emit
{
    public static string AbiIdentity(AbiIdentity identity)
    {
        StringBuilder output = Header("internal product ABI identity input");
        output.AppendLine("namespace Rusty.Engine.NativeProduct;").AppendLine();
        output.AppendLine("internal static class NativeProductAbiIdentity").AppendLine("{");
        output.AppendLine("    internal const uint ProtocolVersion = 1;");
        output.AppendLine("    internal const string SdkBuildIdentity = \"rusty-engine-sdk/v1\";");
        output.AppendLine("    internal static NativeProductAbiFingerprint Fingerprint() => new()").AppendLine("    {");
        for (int index = 0; index < 4; index++) output.AppendLine($"        word{index} = 0x{identity.Word(index * 8):X16}UL,");
        output.AppendLine("    };").AppendLine("}");
        return output.ToString();
    }

    public static string RustAbiIdentity(AbiIdentity identity)
    {
        StringBuilder output = new();
        output.AppendLine("// @generated by Rusty.Engine.BindingGenerator from its parsed C ABI model.")
            .AppendLine("// Do not edit; run scripts/generate-csharp-native-bindings.sh.")
            .AppendLine("use crate::NativeProductAbiFingerprint;")
            .AppendLine()
            .AppendLine("pub const PRODUCT_ABI_PROTOCOL_VERSION: u32 = 1;")
            .AppendLine("pub const PRODUCT_ABI_FINGERPRINT: NativeProductAbiFingerprint = NativeProductAbiFingerprint {");
        for (int index = 0; index < 4; index++) output.AppendLine($"    word{index}: 0x{identity.Word(index * 8):X16},");
        output.AppendLine("};");
        return output.ToString();
    }

    public static string Contracts(BindingModel model)
    {
        StringBuilder output = Header("safe contracts");
        output.AppendLine("namespace Rusty.Engine;").AppendLine();
        output.AppendLine("public interface IEngineContext").AppendLine("{");
        foreach (Service service in model.Services) output.AppendLine($"    I{SafeServiceName(service.Name)}Service {SafeServiceName(service.Name)} {{ get; }}");
        output.AppendLine("}").AppendLine();
        foreach (Service service in model.Services)
        {
            Struct table = model.Structs[$"Native{service.Name}Api"];
            string? summary = table.Doc;
            if (service.Name is "Spatial" or "Voxel")
            {
                const string atomic = "Mutable operations in this service are operation-atomic and commit immediately. A later failure in the same product callback does not roll them back; a product callback is not a transaction over Spatial/Voxel state.";
                summary = summary is null ? atomic : $"{summary}<para/>{atomic}";
            }
            XmlDoc(output, "", CSharpNames(summary, []), []);
            output.AppendLine($"public interface I{SafeServiceName(service.Name)}Service").AppendLine("{");
            foreach ((string name, string callbackName) in service.Operations)
            {
                Callback callback = model.Callbacks[callbackName];
                if (IsDestroy(callback)) continue;
                XmlDoc(output, "    ", CSharpNames(table.Fields.FirstOrDefault(field => field.Name == name)?.Doc, []), []);
                output.AppendLine($"    {SafeReturn(model, callback)} {Pascal(name)}({SafeParameters(model, callback)});");
            }
            output.AppendLine("}").AppendLine();
        }
        output.AppendLine("public sealed class EngineCallException : Exception").AppendLine("{");
        output.AppendLine("    public EngineCallException(string service, string operation, int status) : this(service, operation, status, ReadOnlyMemory<EngineDiagnostic>.Empty) { }");
        output.AppendLine("    public EngineCallException(string service, string operation, int status, ReadOnlyMemory<EngineDiagnostic> diagnostics) : base(Describe(service, operation, status, diagnostics)) { Service = service; Operation = operation; Status = status; Diagnostics = diagnostics; }");
        output.AppendLine("    private static string Describe(string service, string operation, int status, ReadOnlyMemory<EngineDiagnostic> diagnostics) { var text = new System.Text.StringBuilder($\"Rusty Engine {service}.{operation} returned status {status}.\"); foreach (EngineDiagnostic diagnostic in diagnostics.Span) text.Append(\" \").Append(diagnostic.Code).Append(\": \").Append(diagnostic.Message); return text.ToString(); }");
        output.AppendLine("    public string Service { get; }").AppendLine("    public string Operation { get; }").AppendLine("    public int Status { get; }").AppendLine("    public ReadOnlyMemory<EngineDiagnostic> Diagnostics { get; }").AppendLine("}").AppendLine();
        output.AppendLine("public readonly ref struct ProductUpdate").AppendLine("{");
        output.AppendLine("    public ProductUpdate(ProductUpdateFacts facts, ReadOnlySpan<ProductInputEvent> input) : this(facts, input, default) { }");
        output.AppendLine("    public ProductUpdate(ProductUpdateFacts facts, ReadOnlySpan<ProductInputEvent> input, ReadOnlySpan<ContentChange> contentChanges) { Facts = facts; Input = input; ContentChanges = contentChanges; }");
        output.AppendLine("    public ProductUpdateFacts Facts { get; }");
        output.AppendLine("    public ReadOnlySpan<ProductInputEvent> Input { get; }");
        output.AppendLine("    /// <summary>Live loose content files `rusty dev` re-admitted since the last update, with their new identity. <see cref=\"ProductContent\"/> already reads the new bytes.</summary>");
        output.AppendLine("    public ReadOnlySpan<ContentChange> ContentChanges { get; }").AppendLine("}").AppendLine();
        output.AppendLine("public sealed class ProductCreateContext").AppendLine("{");
        output.AppendLine("    public ProductCreateContext(IEngineContext engine, ProductContent content, ProductInputConfiguration input, Debugging.DebugExecutionContext? debugging = null, PreparationJobs? jobs = null) { Engine = engine ?? throw new ArgumentNullException(nameof(engine)); Content = content ?? throw new ArgumentNullException(nameof(content)); Input = input ?? throw new ArgumentNullException(nameof(input)); Debugging = debugging ?? new Debugging.DebugExecutionContext(); Jobs = jobs ?? new PreparationJobs(); }");
        output.AppendLine("    public IEngineContext Engine { get; }").AppendLine("    public ProductContent Content { get; }").AppendLine("    public ProductInputConfiguration Input { get; }").AppendLine("    public Debugging.DebugExecutionContext Debugging { get; }");
        output.AppendLine("    /// <summary>The product's worker lane: pure preparation jobs run beside the update, cancelled by Restart and Shutdown.</summary>");
        output.AppendLine("    public PreparationJobs Jobs { get; }").AppendLine("}").AppendLine();
        output.AppendLine("public readonly partial record struct ProductContentFile(ReadOnlyMemory<byte> Path, ReadOnlyMemory<byte> Bytes);");
        output.AppendLine("public readonly record struct InputBinding(ulong InstanceId, ulong Generation, ulong ControlRevision);");
        output.AppendLine("public readonly record struct InputContext(ReadOnlyMemory<byte> Value);");
        output.AppendLine("public readonly record struct InputSequence(ulong Value);");
        output.AppendLine("public readonly record struct ProductRuntimeBinding(ulong InstanceId, ulong Generation, ulong ControlRevision);");
        output.AppendLine("public readonly record struct ProductInputDescriptor(ReadOnlyMemory<byte> Id, InputValueKind ValueKind, ReadOnlyMemory<byte> PayloadContract);");
        output.AppendLine("public readonly record struct ProductInputMapping(ReadOnlyMemory<byte> Id, ReadOnlyMemory<byte> Intent, InputTriggerKind TriggerKind, InputEdge Edge, InputAxis Axis, KeyboardControl Keyboard, PointerButton PointerButton, ControllerButton ControllerButton, ControllerAxis ControllerAxis, ReadOnlyMemory<KeyboardControl> Chord, InputContext Context);");
        output.AppendLine("public sealed class ProductInputConfiguration").AppendLine("{");
        output.AppendLine("    public ProductInputConfiguration(InputBinding binding, InputContext context, ReadOnlyMemory<ProductInputDescriptor> directIntents, ReadOnlyMemory<ProductInputMapping> physicalMappings, InputCursorMode cursorMode = InputCursorMode.PointerLock) { Binding = binding; Context = context; DirectIntents = directIntents; PhysicalMappings = physicalMappings; CursorMode = cursorMode; }");
        output.AppendLine("    public InputBinding Binding { get; }").AppendLine("    public InputContext Context { get; }").AppendLine("    public ReadOnlyMemory<ProductInputDescriptor> DirectIntents { get; }").AppendLine("    public ReadOnlyMemory<ProductInputMapping> PhysicalMappings { get; }").AppendLine("    public InputCursorMode CursorMode { get; }").AppendLine("}").AppendLine();
        output.AppendLine("public readonly record struct ProductInputEvent(InputEventKind Kind, InputEdge Edge, InputDevice Device, InputChannel Channel, InputAxis Axis, KeyboardControl Keyboard, PointerButton PointerButton, ControllerButton ControllerButton, ControllerAxis ControllerAxis, InputClearReason ClearReason, InputValueKind ValueKind, InputPhase Phase, InputProvenance Provenance, InputBinding Binding, InputSequence Sequence, InputContext Context, float X, float Y, ReadOnlyMemory<byte> Label, ReadOnlyMemory<byte> MappingId, ReadOnlyMemory<byte> Intent, ReadOnlyMemory<byte> PayloadContract, ReadOnlyMemory<byte> PayloadData)");
        output.AppendLine("{");
        output.AppendLine("    /// <summary>X and Y are a cursor position on the presentation surface, normalized and bottom-left based like a camera viewport: on PointerPosition events, and on PointerButton events while the pointer is not locked.</summary>");
        output.AppendLine("    public bool HasPosition { get; init; }");
        output.AppendLine("}");
        output.AppendLine();
        output.AppendLine("public interface IEngineProduct : IDisposable").AppendLine("{");
        output.AppendLine("    void Start();");
        output.AppendLine("    ProductUpdateResult Update(ProductUpdate update);");
        output.AppendLine("    void Pause();");
        output.AppendLine("    void Resume();");
        output.AppendLine("    void Restart();");
        output.AppendLine("    void Shutdown();");
        output.AppendLine("    void HandlePausedIntents(ReadOnlySpan<ProductInputEvent> intents) { }");
        output.AppendLine("}");
        return output.ToString();
    }

    public static string Values(BindingModel model)
    {
        StringBuilder output = Header("safe values");
        output.AppendLine("namespace Rusty.Engine;").AppendLine();
        foreach (Enum value in model.Enums.Values.OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            XmlDoc(output, "", CSharpNames(value.Doc, []), []);
            output.AppendLine($"public enum {SafeType(value.Name)} : uint").AppendLine("{");
            foreach (EnumMember member in value.Members)
            {
                XmlDoc(output, "    ", CSharpNames(member.Doc, []), []);
                output.AppendLine($"    {SafeEnumMember(value.Name, member.Name)} = {member.Value},");
            }
            output.AppendLine("}").AppendLine();
        }
        foreach (Struct value in model.Structs.Values.Where(value => IsSafeValue(value, model)).OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            string safeName = SafeType(value.Name);
            IReadOnlyList<(Field Field, string Type)> fields = SafeFields(value, model);
            string? Named(string? doc) => CSharpNames(doc, value.Fields.Select(field => field.Name));
            XmlDoc(output, "", Named(value.Doc), value.Name.EndsWith("Handle", StringComparison.Ordinal)
                ? []
                : fields.Select(field => (Pascal(field.Field.Name), Named(field.Field.Doc))));
            if (value.Name.EndsWith("Handle", StringComparison.Ordinal))
            {
                output.AppendLine($"public readonly record struct {safeName}(ulong Value);").AppendLine();
            }
            else
            {
                output.Append($"public readonly partial record struct {safeName}(").Append(string.Join(", ", fields.Select(field => $"{field.Type} {Pascal(field.Field.Name)}"))).AppendLine(");").AppendLine();
            }
        }
        foreach (Struct copied in model.Structs.Values.Where(copied => UsesResultReceipt(model, copied)).OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            IEnumerable<string> collections = ResultPointers(copied).Select(pointer => $"ReadOnlyMemory<{SafeType(model, BindingModel.Bare(pointer.Type))}> {Pascal(pointer.Name)}");
            IEnumerable<string> metadata = ResultMetadataFields(copied).Select(field => $"{SafeResultMetadataType(model, field)} {Pascal(field.Name)}");
            string? Copied(string? doc) => CSharpNames(doc, copied.Fields.Select(field => field.Name));
            XmlDoc(output, "", Copied(copied.Doc), ResultPointers(copied).Concat(ResultMetadataFields(copied)).Select(field => (Pascal(field.Name), Copied(field.Doc))));
            output.Append($"public readonly partial record struct {ResultReceiptType(copied)}(")
                .Append(string.Join(", ", collections.Concat(metadata)))
                .AppendLine(");")
                .AppendLine();
        }
        foreach (string handle in DisposableHandleTypes(model))
        {
            string owner = SafeType(handle).Replace("Handle", "", StringComparison.Ordinal);
            output.AppendLine($"public sealed class {owner} : IDisposable").AppendLine("{");
            string handleType = SafeType(handle);
            output.AppendLine($"    public {owner}({handleType} handle, Action dispose) {{ Handle = handle; _dispose = dispose ?? throw new ArgumentNullException(nameof(dispose)); }}");
            output.AppendLine($"    public {handleType} Handle {{ get; }}").AppendLine("    private readonly object _disposeGate = new();").AppendLine("    private Action? _dispose;").AppendLine("    public void Dispose() { lock (_disposeGate) { if (_dispose is null) return; _dispose(); _dispose = null; } }").AppendLine("}").AppendLine();
        }
        return output.ToString();
    }

    public static string Interop(BindingModel model)
    {
        StringBuilder output = Header("internal NativeProduct ABI input");
        output.AppendLine("using System.Runtime.CompilerServices;").AppendLine("namespace Rusty.Engine.NativeProduct;").AppendLine();
        foreach (FixedArray array in model.Structs.Values
                     .SelectMany(value => value.Fields)
                     .Where(field => field.Array is not null)
                     .Select(field => field.Array!)
                     .DistinctBy(InlineArrayType)
                     .OrderBy(InlineArrayType, StringComparer.Ordinal))
        {
            output.AppendLine($"[InlineArray({array.Length})]")
                .AppendLine($"internal struct {InlineArrayType(array)}")
                .AppendLine("{")
                .AppendLine($"    internal {RawType(array.ElementType)} e0;")
                .AppendLine("}")
                .AppendLine();
        }
        foreach (Enum value in model.Enums.Values.OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            output.AppendLine($"internal enum {value.Name} : uint").AppendLine("{");
            foreach (EnumMember member in value.Members) output.AppendLine($"    {RawIdentifier(member.Name)} = {member.Value},");
            output.AppendLine("}").AppendLine();
        }
        foreach (Struct value in model.Structs.Values.OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            output.AppendLine("[StructLayout(LayoutKind.Sequential)]").AppendLine($"internal unsafe struct {value.Name}").AppendLine("{");
            foreach (Field field in value.Fields) output.AppendLine($"    {RawFieldDeclaration(field)}");
            output.AppendLine("}").AppendLine();
        }
        // Native code fills these function-table fields; C# never assigns them.
        output.AppendLine("#pragma warning disable CS0649");
        foreach (Callback callback in model.Callbacks.Values.OrderBy(value => value.Name, StringComparer.Ordinal)) output.AppendLine($"internal unsafe struct {callback.Name} {{ internal delegate* unmanaged[Cdecl]<{string.Join(", ", callback.Parameters.Select(RawType))}, {RawType(callback.ReturnType)}> Pointer; }}");
        return output.ToString();
    }

    public static string Implementations(BindingModel model)
    {
        StringBuilder output = Header("internal NativeProduct service implementation input");
        output.AppendLine("using System.Buffers;").AppendLine("using System.Linq;").AppendLine("using System.Text;").AppendLine("using Rusty.Engine;").AppendLine("namespace Rusty.Engine.NativeProduct;").AppendLine();
        output.AppendLine("// Compiled into Rusty.Engine beside the public contracts and values.");
        output.AppendLine("internal static unsafe class NativeCall").AppendLine("{");
        output.AppendLine("    internal static void Require(string service, string operation, int status) { if (status != 1) throw new EngineCallException(service, operation, status); }");
        output.AppendLine("    internal static void Require(string service, string operation, int status, NativeOperationErrorReceipt error) { if (status == 1) return; throw new EngineCallException(service, operation, status, CopyDiagnostics(error)); }");
        output.AppendLine("    // The receipt borrows bridge storage that the next call on that service replaces.");
        output.AppendLine("    private static ReadOnlyMemory<EngineDiagnostic> CopyDiagnostics(NativeOperationErrorReceipt error) { if (error.diagnostics_len == 0) return ReadOnlyMemory<EngineDiagnostic>.Empty; if (error.diagnostics is null) throw new InvalidOperationException(\"Native operation receipt had diagnostics without storage.\"); EngineDiagnostic[] copy = new EngineDiagnostic[checked((int)error.diagnostics_len)]; for (int index = 0; index < copy.Length; index++) { NativeEngineDiagnostic value = error.diagnostics[index]; copy[index] = new EngineDiagnostic(NativeConversions.CopyUtf8(value.code), NativeConversions.CopyUtf8(value.message), NativeConversions.CopyUtf8(value.source)); } return copy; }");
        output.AppendLine("}").AppendLine();
        EmitConversions(output, model);
        foreach (Service service in model.Services)
        {
            Service[] foreignTables = ForeignNativeTableOwners(model, service).ToArray();
            output.AppendLine($"internal unsafe sealed class {service.Name}ServiceImplementation : I{SafeServiceName(service.Name)}Service").AppendLine("{");
            output.AppendLine($"    private readonly Native{service.Name}Api _native;");
            foreach (Service owner in foreignTables) output.AppendLine($"    private readonly Native{owner.Name}Api {NativeTableField(service, owner)};");
            string parameters = string.Join(", ", new[] { $"Native{service.Name}Api native" }
                .Concat(foreignTables.Select(owner => $"Native{owner.Name}Api {NativeTableParameter(owner)}")));
            string assignments = string.Join(" ", new[] { "_native = native;" }
                .Concat(foreignTables.Select(owner => $"{NativeTableField(service, owner)} = {NativeTableParameter(owner)};")));
            output.AppendLine($"    internal {service.Name}ServiceImplementation({parameters}) {{ {assignments} }}");
            foreach ((string name, string callbackName) in service.Operations)
            {
                Callback callback = model.Callbacks[callbackName];
                if (IsDestroy(callback)) continue;
                output.Append(EmitServiceMethod(model, service, name, callback));
            }
            output.AppendLine("}").AppendLine();
        }
        output.AppendLine("internal sealed class EngineContext : IEngineContext").AppendLine("{");
        output.AppendLine("    internal EngineContext(NativeEngineApi native)").AppendLine("    {");
        foreach (Service service in model.Services)
        {
            string tables = string.Join(", ", ForeignNativeTableOwners(model, service).Prepend(service).Select(owner => $"native.{RawIdentifier(owner.Field)}"));
            output.AppendLine($"        {SafeServiceName(service.Name)} = new {service.Name}ServiceImplementation({tables});");
        }
        output.AppendLine("    }").AppendLine();
        foreach (Service service in model.Services) output.AppendLine($"    public I{SafeServiceName(service.Name)}Service {SafeServiceName(service.Name)} {{ get; }}");
        output.AppendLine("}");
        return output.ToString();
    }

    /// <summary>The base a test's hand-written service is built on, so it states only the calls it answers.</summary>
    public static string Fake(BindingModel model)
    {
        StringBuilder output = Header("service fake base");
        output.AppendLine("namespace Rusty.Engine.Testing;").AppendLine();
        output.AppendLine("/// <summary>");
        output.AppendLine("/// Every Engine service, each call refusing with <see cref=\"NotSupportedException\"/>, and a context whose");
        output.AppendLine("/// services are this same object. A test's own service derives from it, names the interface it answers again");
        output.AppendLine("/// and declares only the calls it expects; a service call added to the Engine changes nothing in it:");
        output.AppendLine("/// <code>sealed class FixedRolls : EngineFake, IRandomService { public RngValue NextU64(Rng rng) => new(4); }</code>");
        output.AppendLine("/// Prefer <see cref=\"EngineTestHost\"/>, which answers with the Engine's own services.");
        output.AppendLine("/// </summary>");
        output.AppendLine($"public abstract class EngineFake : IEngineContext, {string.Join(", ", model.Services.Select(service => $"I{SafeServiceName(service.Name)}Service"))}").AppendLine("{");
        foreach (Service service in model.Services) output.AppendLine($"    I{SafeServiceName(service.Name)}Service IEngineContext.{SafeServiceName(service.Name)} => this;");
        foreach (Service service in model.Services)
        {
            string safe = SafeServiceName(service.Name);
            output.AppendLine();
            foreach ((string name, string callbackName) in service.Operations)
            {
                Callback callback = model.Callbacks[callbackName];
                if (IsDestroy(callback)) continue;
                output.AppendLine($"    {SafeReturn(model, callback)} I{safe}Service.{Pascal(name)}({SafeParameters(model, callback)}) => throw Unanswered(\"{safe}.{Pascal(name)}\");");
            }
        }
        output.AppendLine();
        output.AppendLine("    private NotSupportedException Unanswered(string call) => new($\"{GetType().Name} does not answer {call}.\");");
        output.AppendLine("}");
        return output.ToString();
    }

    private static void EmitConversions(StringBuilder output, BindingModel model)
    {
        output.AppendLine("internal static unsafe class NativeConversions").AppendLine("{");
        output.AppendLine("    private static readonly UTF8Encoding StrictUtf8 = new(false, true);");
        output.AppendLine("    internal static string FromNative(NativeAnimationFeedbackText value) { if (value.len > 96) throw new InvalidOperationException(\"Inline animation feedback text exceeded its ABI bound.\"); return StrictUtf8.GetString(MemoryMarshal.CreateReadOnlySpan(ref value.bytes.e0, checked((int)value.len))); }");
        output.AppendLine("    internal static NativeAnimationFeedbackText ToNative(string value) => throw new NotSupportedException(\"Animation feedback text is observation-only.\");");
        output.AppendLine("    internal static string CopyUtf8(NativeUtf8Slice value) { if (value.len == 0) return string.Empty; if (value.bytes is null) throw new InvalidOperationException(\"Native UTF-8 slice had length without bytes.\"); return StrictUtf8.GetString(new ReadOnlySpan<byte>(value.bytes, checked((int)value.len))); }");
        output.AppendLine("    private static ReadOnlyMemory<byte> CopyBytes(NativeByteSlice value) { if (value.len == 0) return ReadOnlyMemory<byte>.Empty; if (value.bytes is null) throw new InvalidOperationException(\"Native byte slice had length without bytes.\"); byte[] copy = new byte[checked((int)value.len)]; new ReadOnlySpan<byte>(value.bytes, copy.Length).CopyTo(copy); return copy; }");
        output.AppendLine("    internal static NativeVec2 ToNative(Vector2 value) => new() { x = value.X, y = value.Y };");
        output.AppendLine("    internal static Vector2 FromNative(NativeVec2 value) => new(value.x, value.y);");
        output.AppendLine("    internal static NativeVec3 ToNative(Vector3 value) => new() { x = value.X, y = value.Y, z = value.Z };");
        output.AppendLine("    internal static Vector3 FromNative(NativeVec3 value) => new(value.x, value.y, value.z);");
        output.AppendLine("    internal static NativeVec4 ToNative(Vector4 value) => new() { x = value.X, y = value.Y, z = value.Z, w = value.W };");
        output.AppendLine("    internal static Vector4 FromNative(NativeVec4 value) => new(value.x, value.y, value.z, value.w);");
        output.AppendLine("    internal static NativeQuat ToNative(Quaternion value) => new() { x = value.X, y = value.Y, z = value.Z, w = value.W };");
        output.AppendLine("    internal static Quaternion FromNative(NativeQuat value) => new(value.x, value.y, value.z, value.w);");
        foreach (Enum value in model.Enums.Values.OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            string safe = SafeType(value.Name);
            output.AppendLine($"    internal static {value.Name} ToNative({safe} value) => ({value.Name})(uint)value;");
            output.AppendLine($"    internal static {safe} FromNative({value.Name} value) => ({safe})(uint)value;");
        }
        foreach (Struct value in model.Structs.Values.Where(value => IsSafeValue(value, model)).OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            string safe = SafeType(value.Name);
            if (value.Name.EndsWith("Handle", StringComparison.Ordinal))
            {
                output.AppendLine($"    internal static {value.Name} ToNative({safe} value) => new() {{ value = value.Value }};");
                output.AppendLine($"    internal static {safe} FromNative({value.Name} value) => new(value.value);");
                if (IsDisposableHandle(model, value.Name))
                {
                    output.AppendLine($"    internal static {value.Name} ToNative({OwnerType(value.Name)} value) => ToNative(value.Handle);");
                }
                continue;
            }
            if (HasBorrowedFields(model, value)) continue;
            string assignments = string.Join(", ", value.Fields.Select(field => $"{RawIdentifier(field.Name)} = {ToNativeFieldExpression(model, value, field, $"value.{Pascal(field.Name)}")}"));
            string arguments = string.Join(", ", value.Fields.Select(field => FromNativeExpression(field, $"value.{RawIdentifier(field.Name)}")));
            output.AppendLine($"    internal static {value.Name} ToNative({safe} value) => new() {{ {assignments} }};");
            if (ContainsDisposableHandle(model, value))
            {
                if (HasDisposableHandleField(model, value) && IsOwnedHandleOutputStructure(model, value)) EmitOwnedHandleFieldConversion(output, model, value);
                continue;
            }
            output.AppendLine($"    internal static {safe} FromNative({value.Name} value) => new({arguments});");
        }
        foreach (Struct value in ResultMetadataStructures(model))
        {
            string safe = SafeType(value.Name);
            string arguments = string.Join(", ", value.Fields.Select(field => ResultMetadataFromNativeExpression(model, field, $"value.{RawIdentifier(field.Name)}")));
            output.AppendLine($"    private static {safe} CopyResultMetadata({value.Name} value) => new({arguments});");
        }
        HashSet<string> emittedResultElements = new(StringComparer.Ordinal);
        foreach (Struct copied in model.Structs.Values.Where(value => BindingModel.IsBorrowedResult(value.Name, model.Structs)).OrderBy(value => value.Name, StringComparer.Ordinal))
        {
            if (copied.Name == "NativeByteResult")
            {
                output.AppendLine("    internal static ReadOnlyMemory<byte> CopyResult(NativeByteResult value) => CopyBytes(new NativeByteSlice { bytes = value.bytes, len = value.len });");
                continue;
            }
            Field[] pointers = ResultPointers(copied).ToArray();
            foreach (Field pointer in pointers)
            {
                string element = BindingModel.Bare(pointer.Type);
                Struct elementValue = model.Structs[element];
                string safeElement = SafeType(model, element);
                string copyMethod = pointers.Length == 1 ? "CopyResult" : $"CopyResult{Pascal(pointer.Name)}";
                output.AppendLine($"    internal static ReadOnlyMemory<{safeElement}> {copyMethod}({copied.Name} value)").AppendLine("    {");
                output.AppendLine($"        if (value.{RawIdentifier($"{pointer.Name}_len")} == 0) return ReadOnlyMemory<{safeElement}>.Empty;");
                output.AppendLine($"        if (value.{RawIdentifier(pointer.Name)} is null) throw new InvalidOperationException(\"Native result collection had count without elements.\");");
                output.AppendLine($"        int count = checked((int)value.{RawIdentifier($"{pointer.Name}_len")});");
                output.AppendLine($"        {safeElement}[] copy = new {safeElement}[count];");
                output.AppendLine($"        for (int index = 0; index < count; index++) copy[index] = CopyResultElement(value.{RawIdentifier(pointer.Name)}[index]);");
                output.AppendLine("        return copy;").AppendLine("    }");
                if (emittedResultElements.Add(element))
                {
                    string arguments = string.Join(", ", elementValue.Fields.Select(field => ResultElementFromNativeExpression(model, field, $"value.{RawIdentifier(field.Name)}")));
                    output.AppendLine($"    private static {safeElement} CopyResultElement({element} value) => new({arguments});");
                }
            }
            if (UsesResultReceipt(model, copied))
            {
                IEnumerable<string> collections = pointers.Select(pointer => $"{(pointers.Length == 1 ? "CopyResult" : $"CopyResult{Pascal(pointer.Name)}")}(value)");
                IEnumerable<string> metadata = ResultMetadataFields(copied).Select(field => ResultMetadataFromNativeExpression(model, field, $"value.{RawIdentifier(field.Name)}"));
                output.Append($"    internal static {ResultReceiptType(copied)} CopyResultReceipt({copied.Name} value) => new(")
                    .Append(string.Join(", ", collections.Concat(metadata)))
                    .AppendLine(");");
            }
        }
        output.AppendLine("    internal static byte ToNativeBool(bool value) => value ? (byte)1 : (byte)0;");
        output.AppendLine("    internal static int ToNative(int value) => value;");
        output.AppendLine("    internal static short ToNative(short value) => value;");
        output.AppendLine("    internal static long ToNative(long value) => value;");
        output.AppendLine("    internal static uint ToNative(uint value) => value;");
        output.AppendLine("    internal static ushort ToNative(ushort value) => value;");
        output.AppendLine("    internal static ulong ToNative(ulong value) => value;");
        output.AppendLine("    internal static nuint ToNative(nuint value) => value;");
        output.AppendLine("    internal static float ToNative(float value) => value;");
        output.AppendLine("    internal static double ToNative(double value) => value;");
        output.AppendLine("    internal static byte ToNative(byte value) => value;");
        output.AppendLine("    internal static bool FromNativeBool(byte value) => value != 0;");
        output.AppendLine("    internal static int FromNative(int value) => value;");
        output.AppendLine("    internal static short FromNative(short value) => value;");
        output.AppendLine("    internal static long FromNative(long value) => value;");
        output.AppendLine("    internal static uint FromNative(uint value) => value;");
        output.AppendLine("    internal static ushort FromNative(ushort value) => value;");
        output.AppendLine("    internal static ulong FromNative(ulong value) => value;");
        output.AppendLine("    internal static nuint FromNative(nuint value) => value;");
        output.AppendLine("    internal static float FromNative(float value) => value;");
        output.AppendLine("    internal static double FromNative(double value) => value;");
        output.AppendLine("    internal static byte FromNative(byte value) => value;");
        output.AppendLine("}").AppendLine();
    }

    private static void EmitOwnedHandleFieldConversion(StringBuilder output, BindingModel model, Struct value)
    {
        string safe = SafeType(value.Name);
        Field[] ownedFields = DisposableHandleFields(model, value).ToArray();
        string factories = string.Join(", ", ownedFields.Select(field =>
            $"Func<{BindingModel.Bare(field.Type)}, {OwnerType(BindingModel.Bare(field.Type))}> Create{Pascal(field.Name)}"));
        output.AppendLine($"    internal static {safe} FromNative({value.Name} value, {factories})").AppendLine("    {");
        foreach (Field field in ownedFields)
        {
            string owner = OwnerType(BindingModel.Bare(field.Type));
            output.AppendLine($"        {owner}? owned{Pascal(field.Name)} = null;");
        }
        output.AppendLine("        try").AppendLine("        {");
        foreach (Field field in ownedFields)
        {
            string raw = $"value.{RawIdentifier(field.Name)}";
            string local = $"owned{Pascal(field.Name)}";
            string factory = $"Create{Pascal(field.Name)}";
            if (IsOptionalOwnedHandleField(value, field))
            {
                output.AppendLine($"            {local} = {raw}.value == 0 ? null : {factory}({raw});");
            }
            else
            {
                output.AppendLine($"            if ({raw}.value == 0) throw new InvalidOperationException(\"Native {value.Name}.{field.Name} returned an absent owning handle.\");");
                output.AppendLine($"            {local} = {factory}({raw});");
            }
        }
        string arguments = string.Join(", ", value.Fields.Select(field => IsDisposableHandle(model, BindingModel.Bare(field.Type))
            ? $"owned{Pascal(field.Name)}{(IsOptionalOwnedHandleField(value, field) ? string.Empty : "!")}"
            : FromNativeExpression(field, $"value.{RawIdentifier(field.Name)}")));
        output.AppendLine($"            return new({arguments});");
        output.AppendLine("        }").AppendLine("        catch").AppendLine("        {");
        foreach (Field field in ownedFields.Reverse()) output.AppendLine($"            owned{Pascal(field.Name)}?.Dispose();");
        output.AppendLine("            throw;").AppendLine("        }").AppendLine("    }");
    }

    private static void EmitOwnedHandleFieldResult(StringBuilder output, BindingModel model, Service service, string result)
    {
        Struct value = model.Structs[BindingModel.Bare(result)];
        output.AppendLine($"        {RawType(result)} ownedResult = rawResult;");
        output.AppendLine("        return NativeConversions.FromNative(ownedResult,");
        Field[] fields = DisposableHandleFields(model, value).ToArray();
        for (int index = 0; index < fields.Length; index++)
        {
            Field field = fields[index];
            string handle = BindingModel.Bare(field.Type);
            string owner = OwnerType(handle);
            DestroyOperation destroy = DestroyFor(model, service, handle);
            output.AppendLine($"            raw{Pascal(field.Name)} => new {owner}(NativeConversions.FromNative(raw{Pascal(field.Name)}), () =>");
            output.AppendLine("            {");
            EmitDestroy(output, model, service, destroy, $"raw{Pascal(field.Name)}", "                ");
            output.AppendLine($"            }}){(index + 1 == fields.Length ? ");" : ",")}");
        }
    }

    private static string EmitServiceMethod(BindingModel model, Service service, string operation, Callback callback)
    {
        string returnType = SafeReturn(model, callback);
        string signature = SafeParameters(model, callback);
        string[] input = Inputs(callback);
        string result = ResultParameter(callback) ?? string.Empty;
        if (IsSpanCall(input)) return EmitSpanMethod(model, service, operation, callback, returnType, signature);
        if (input.Length >= 1 && input[^1].StartsWith("const ", StringComparison.Ordinal) && input[^1].Contains('*', StringComparison.Ordinal)) return EmitBorrowedRequestMethod(model, service, operation, callback, returnType, signature, BindingModel.Bare(input[^1]), result, input[..^1]);
        return EmitDirectMethod(model, service, operation, callback, returnType, signature, input, result);
    }

    private static string EmitDirectMethod(BindingModel model, Service service, string operation, Callback callback, string returnType, string signature, string[] input, string result)
    {
        StringBuilder output = new();
        output.AppendLine($"    public {returnType} {Pascal(operation)}({signature})").AppendLine("    {");
        for (int index = 0; index < input.Length; index++) output.AppendLine($"        {RawType(input[index])} raw{index} = NativeConversions.ToNative(arg{index});");
        if (!string.IsNullOrEmpty(result)) output.AppendLine($"        {RawType(result)} rawResult = default;");
        bool hasErrorReadout = BindingModel.HasOperationErrorReceipt(callback.Parameters.Skip(1).ToArray());
        if (hasErrorReadout) output.AppendLine("        NativeOperationErrorReceipt rawError = default;");
        string invocation = string.Join(", ", new[] { "_native.context" }.Concat(input.Select((_, index) => $"raw{index}")).Concat(string.IsNullOrEmpty(result) ? [] : ["&rawResult"]).Concat(hasErrorReadout ? ["&rawError"] : []));
        EmitLaneCheck(output, service, operation, "        ");
        output.AppendLine($"        int status = _native.{RawIdentifier(operation)}.Pointer({invocation});");
        EmitRequire(output, model, service, service, operation, hasErrorReadout, "        ");
        if (string.IsNullOrEmpty(result)) output.AppendLine("        return;");
        else if (BindingModel.IsBorrowedResult(BindingModel.Bare(result), model.Structs))
        {
            output.AppendLine($"        return NativeConversions.{(UsesResultReceipt(model, model.Structs[BindingModel.Bare(result)]) ? "CopyResultReceipt" : "CopyResult")}(rawResult);");
        }
        else if (HasDisposableHandleField(model, model.Structs[BindingModel.Bare(result)]))
        {
            EmitOwnedHandleFieldResult(output, model, service, result);
        }
        else if (returnType != SafeType(BindingModel.Bare(result)))
        {
            DestroyOperation destroy = DestroyFor(model, service, BindingModel.Bare(result));
            output.AppendLine($"        {RawType(result)} ownedResult = rawResult;");
            output.AppendLine($"        return new {returnType}(NativeConversions.FromNative(ownedResult), () =>").AppendLine("        {");
            EmitDestroy(output, model, service, destroy, "ownedResult", "            ");
            output.AppendLine("        });");
        }
        else output.AppendLine("        return NativeConversions.FromNative(rawResult);");
        output.AppendLine("    }").AppendLine();
        return output.ToString();
    }

    private static string EmitSpanMethod(BindingModel model, Service service, string operation, Callback callback, string returnType, string signature)
    {
        string item = BindingModel.Bare(Inputs(callback)[0]);
        if (item == "NativeInputMapping") return EmitProductInputMappingSpanMethod(model, service, operation, callback, returnType, signature);
        StringBuilder output = new();
        string pascal = Pascal(operation);
        string buffer = $"_{char.ToLowerInvariant(pascal[0])}{pascal[1..]}Values";
        // The native side reads the values only during the call, and Engine calls run on one lane,
        // so one buffer per service is rewritten by each call and grows only to the largest one.
        output.AppendLine($"    private {RawType(item)}[] {buffer} = [];");
        output.AppendLine($"    public {returnType} {pascal}({signature})").AppendLine("    {");
        EmitLaneCheck(output, service, operation, "        ");
        output.AppendLine($"        if ({buffer}.Length < values.Length) {buffer} = new {RawType(item)}[Math.Max(values.Length, {buffer}.Length * 2)];");
        output.AppendLine($"        Span<{RawType(item)}> rawValues = {buffer}.AsSpan(0, values.Length);");
        output.AppendLine("        for (int index = 0; index < values.Length; index++)");
        output.AppendLine("            rawValues[index] = NativeConversions.ToNative(values[index]);");
        output.AppendLine($"        fixed ({RawType(item)}* pointer = rawValues)").AppendLine("        {");
        bool hasErrorReadout = BindingModel.HasOperationErrorReceipt(callback.Parameters.Skip(1).ToArray());
        if (hasErrorReadout) output.AppendLine("            NativeOperationErrorReceipt rawError = default;");
        output.AppendLine($"            int status = _native.{RawIdentifier(operation)}.Pointer(_native.context, rawValues.Length == 0 ? null : pointer, (nuint)rawValues.Length{(hasErrorReadout ? ", &rawError" : string.Empty)});");
        EmitRequire(output, model, service, service, operation, hasErrorReadout, "            ");
        output.AppendLine("        }").AppendLine("    }").AppendLine();
        return output.ToString();
    }

    private static string EmitProductInputMappingSpanMethod(BindingModel model, Service service, string operation, Callback callback, string returnType, string signature)
    {
        StringBuilder output = new();
        output.AppendLine($"    public {returnType} {Pascal(operation)}({signature})").AppendLine("    {");
        output.AppendLine("        ReadOnlySpan<ProductInputMapping> values = mappings;");
        output.AppendLine("        MemoryHandle[] idPins = new MemoryHandle[values.Length];");
        output.AppendLine("        MemoryHandle[] intentPins = new MemoryHandle[values.Length];");
        output.AppendLine("        MemoryHandle[] contextPins = new MemoryHandle[values.Length];");
        output.AppendLine("        NativeKeyboardControl[][] chordValues = new NativeKeyboardControl[values.Length][];");
        output.AppendLine("        MemoryHandle[] chordPins = new MemoryHandle[values.Length];");
        output.AppendLine("        try").AppendLine("        {");
        output.AppendLine("            for (int index = 0; index < values.Length; index++)").AppendLine("            {");
        output.AppendLine("                idPins[index] = values[index].Id.Pin();");
        output.AppendLine("                intentPins[index] = values[index].Intent.Pin();");
        output.AppendLine("                contextPins[index] = values[index].Context.Value.Pin();");
        output.AppendLine("                var chord = values[index].Chord.Span;");
        output.AppendLine("                chordValues[index] = new NativeKeyboardControl[chord.Length];");
        output.AppendLine("                for (int key = 0; key < chord.Length; key++)");
        output.AppendLine("                    chordValues[index][key] = NativeConversions.ToNative(chord[key]);");
        output.AppendLine("                chordPins[index] = chordValues[index].AsMemory().Pin();");
        output.AppendLine("            }");
        output.AppendLine("            NativeInputMapping[] rawValues = new NativeInputMapping[values.Length];");
        output.AppendLine("            for (int index = 0; index < values.Length; index++)").AppendLine("            {");
        output.AppendLine("                rawValues[index] = new NativeInputMapping").AppendLine("                {");
        output.AppendLine("                    id = values[index].Id.Length == 0 ? null : (byte*)idPins[index].Pointer,");
        output.AppendLine("                    id_len = (nuint)values[index].Id.Length,");
        output.AppendLine("                    intent = values[index].Intent.Length == 0 ? null : (byte*)intentPins[index].Pointer,");
        output.AppendLine("                    intent_len = (nuint)values[index].Intent.Length,");
        output.AppendLine("                    trigger_kind = NativeConversions.ToNative(values[index].TriggerKind),");
        output.AppendLine("                    edge = NativeConversions.ToNative(values[index].Edge),");
        output.AppendLine("                    axis = NativeConversions.ToNative(values[index].Axis),");
        output.AppendLine("                    keyboard = NativeConversions.ToNative(values[index].Keyboard),");
        output.AppendLine("                    pointer_button = NativeConversions.ToNative(values[index].PointerButton),");
        output.AppendLine("                    controller_button = NativeConversions.ToNative(values[index].ControllerButton),");
        output.AppendLine("                    controller_axis = NativeConversions.ToNative(values[index].ControllerAxis),");
        output.AppendLine("                    chord = chordValues[index].Length == 0 ? null : (NativeKeyboardControl*)chordPins[index].Pointer,");
        output.AppendLine("                    chord_len = (nuint)chordValues[index].Length,");
        output.AppendLine("                    context = values[index].Context.Value.Length == 0 ? null : (byte*)contextPins[index].Pointer,");
        output.AppendLine("                    context_len = (nuint)values[index].Context.Value.Length,");
        output.AppendLine("                };");
        output.AppendLine("            }");
        output.AppendLine("            fixed (NativeInputMapping* pointer = rawValues)").AppendLine("            {");
        bool hasErrorReadout = BindingModel.HasOperationErrorReceipt(callback.Parameters.Skip(1).ToArray());
        if (hasErrorReadout) output.AppendLine("                NativeOperationErrorReceipt rawError = default;");
        string result = ResultParameter(callback) ?? throw new InvalidOperationException("input replacement must return its typed outcome");
        output.AppendLine($"                {RawType(result)} rawResult = default;");
        EmitLaneCheck(output, service, operation, "                ");
        output.AppendLine($"                int status = _native.{RawIdentifier(operation)}.Pointer(_native.context, rawValues.Length == 0 ? null : pointer, (nuint)rawValues.Length, &rawResult{(hasErrorReadout ? ", &rawError" : string.Empty)});");
        EmitRequire(output, model, service, service, operation, hasErrorReadout, "                ");
        output.AppendLine("                return NativeConversions.FromNative(rawResult);");
        output.AppendLine("            }");
        output.AppendLine("        }").AppendLine("        finally").AppendLine("        {");
        output.AppendLine("            foreach (MemoryHandle pin in idPins) pin.Dispose();");
        output.AppendLine("            foreach (MemoryHandle pin in intentPins) pin.Dispose();");
        output.AppendLine("            foreach (MemoryHandle pin in contextPins) pin.Dispose();");
        output.AppendLine("            foreach (MemoryHandle pin in chordPins) pin.Dispose();");
        output.AppendLine("        }").AppendLine("    }").AppendLine();
        return output.ToString();
    }

    private static string EmitBorrowedRequestMethod(BindingModel model, Service service, string operation, Callback callback, string returnType, string signature, string requestName, string result, string[] leading)
    {
        Struct request = model.Structs[requestName];
        StringBuilder output = new();
        output.AppendLine($"    public {returnType} {Pascal(operation)}({signature})").AppendLine("    {");
        for (int index = 0; index < leading.Length; index++) output.AppendLine($"        {RawType(leading[index])} raw{index} = NativeConversions.ToNative(arg{index});");
        int requestIndex = leading.Length;
        string requestArgument = $"arg{requestIndex}";
        List<string> closers = [];
        Field[] specialSpanFields = request.Fields.Where(field => field.Type.Contains('*', StringComparison.Ordinal) && BorrowedSpanElementHasImmediateFields(model, BindingModel.Bare(field.Type))).ToArray();
        List<string> temporaryPinArrays = specialSpanFields.SelectMany(field => BorrowedSpanElementPinNames(model, field)).ToList();
        bool hasSpecialSpanElements = temporaryPinArrays.Count > 0;
        if (hasSpecialSpanElements)
        {
            foreach (string pins in temporaryPinArrays) output.AppendLine($"        MemoryHandle[] {pins} = [];");
            output.AppendLine("        try").AppendLine("        {");
        }
        foreach (Field field in request.Fields)
        {
            if (BindingModel.Bare(field.Type) == "NativeUtf8Slice")
            {
                string property = Pascal(field.Name);
                output.AppendLine($"        byte[] {field.Name}Bytes = Encoding.UTF8.GetBytes({requestArgument}.{property} ?? throw new ArgumentNullException(nameof({requestArgument}))); ");
                output.AppendLine($"        fixed (byte* {field.Name}Pointer = {field.Name}Bytes)").AppendLine("        {");
                closers.Add("        }");
            }
            if (BindingModel.Bare(field.Type) is "NativeByteSlice" or "NativeWritableByteSlice")
            {
                string property = Pascal(field.Name);
                output.AppendLine($"        using MemoryHandle {field.Name}Pin = {requestArgument}.{property}.Pin();");
            }
        }
        for (int index = 0; index < request.Fields.Count; index++)
        {
            Field field = request.Fields[index];
            if (!field.Type.Contains('*', StringComparison.Ordinal)) continue;
            if (index + 1 < request.Fields.Count && (request.Fields[index + 1].Name == $"{field.Name}_len" || request.Fields[index + 1].Name == $"{field.Name}_count"))
            {
                string rawElement = RawType(BindingModel.Bare(field.Type));
                string property = Pascal(field.Name);
                if (BorrowedSpanElementHasImmediateFields(model, BindingModel.Bare(field.Type)))
                {
                    EmitBorrowedSpanElementMarshalling(output, model, requestArgument, field);
                }
                else if (field.Type.StartsWith("const ", StringComparison.Ordinal) && HasSafeLayout(model, BindingModel.Bare(field.Type)))
                {
                    // The caller's elements are already in the native layout, and the native side
                    // reads request streams only during the call, so they are pinned for the call
                    // and passed as they are.
                    string safeElement = SafeType(BindingModel.Bare(field.Type));
                    string span = safeElement == rawElement ? $"{requestArgument}.{property}.Span" : $"MemoryMarshal.Cast<{safeElement}, {rawElement}>({requestArgument}.{property}.Span)";
                    output.AppendLine($"        fixed ({rawElement}* {field.Name}Pointer = {span})").AppendLine("        {");
                    closers.Add("        }");
                    continue;
                }
                else
                {
                    output.AppendLine($"        var {field.Name}Span = {requestArgument}.{property}.Span;");
                    output.AppendLine($"        {rawElement}[] {field.Name}Raw = new {rawElement}[{field.Name}Span.Length];");
                    output.AppendLine($"        for (int index = 0; index < {field.Name}Span.Length; index++)");
                    output.AppendLine($"            {field.Name}Raw[index] = NativeConversions.ToNative({field.Name}Span[index]);");
                }
                output.AppendLine($"        fixed ({rawElement}* {field.Name}Pointer = {field.Name}Raw)").AppendLine("        {");
                closers.Add("        }");
            }
        }
        foreach (Field field in request.Fields.Where(field => BindingModel.Bare(field.Type) == "NativeStructuredValue"))
        {
            string property = Pascal(field.Name);
            output.AppendLine($"        using MemoryHandle {field.Name}NodesPin = {requestArgument}.{property}.Nodes.Pin();");
            output.AppendLine($"        using MemoryHandle {field.Name}EdgesPin = {requestArgument}.{property}.Edges.Pin();");
            output.AppendLine($"        using MemoryHandle {field.Name}Utf8Pin = {requestArgument}.{property}.Utf8.Pin();");
        }
        output.AppendLine($"        {requestName} raw = new() {{");
        for (int index = 0; index < request.Fields.Count; index++)
        {
            Field field = request.Fields[index];
            if (index > 0 && request.Fields[index - 1].Type.Contains('*', StringComparison.Ordinal) && (field.Name == $"{request.Fields[index - 1].Name}_len" || field.Name == $"{request.Fields[index - 1].Name}_count"))
            {
                output.AppendLine($"            {RawIdentifier(field.Name)} = (nuint){requestArgument}.{Pascal(request.Fields[index - 1].Name)}.Length,"); continue;
            }
            string expression = BorrowedFieldExpression(field, requestArgument);
            output.AppendLine($"            {RawIdentifier(field.Name)} = {expression},");
        }
        output.AppendLine("        };");
        if (!string.IsNullOrEmpty(result)) output.AppendLine($"        {RawType(result)} rawResult = default;");
        bool hasErrorReadout = BindingModel.HasOperationErrorReceipt(callback.Parameters.Skip(1).ToArray());
        if (hasErrorReadout) output.AppendLine("        NativeOperationErrorReceipt rawError = default;");
        string leadingInvocation = string.Join(", ", leading.Select((_, index) => $"raw{index}"));
        string invocation = string.IsNullOrEmpty(result) ? $"_native.context{(leadingInvocation.Length == 0 ? string.Empty : ", " + leadingInvocation)}, &raw" : $"_native.context{(leadingInvocation.Length == 0 ? string.Empty : ", " + leadingInvocation)}, &raw, &rawResult";
        EmitLaneCheck(output, service, operation, "        ");
        output.AppendLine($"        int status = _native.{RawIdentifier(operation)}.Pointer({invocation}{(hasErrorReadout ? ", &rawError" : string.Empty)});");
        EmitRequire(output, model, service, service, operation, hasErrorReadout, "        ");
        if (string.IsNullOrEmpty(result)) output.AppendLine("        return;");
        else if (BindingModel.IsBorrowedResult(BindingModel.Bare(result), model.Structs))
        {
            output.AppendLine($"        return NativeConversions.{(UsesResultReceipt(model, model.Structs[BindingModel.Bare(result)]) ? "CopyResultReceipt" : "CopyResult")}(rawResult);");
        }
        else if (HasDisposableHandleField(model, model.Structs[BindingModel.Bare(result)]))
        {
            EmitOwnedHandleFieldResult(output, model, service, result);
        }
        else if (returnType != SafeType(BindingModel.Bare(result)))
        {
            DestroyOperation destroy = DestroyFor(model, service, BindingModel.Bare(result));
            output.AppendLine($"        {RawType(result)} ownedResult = rawResult;");
            output.AppendLine($"        return new {returnType}(NativeConversions.FromNative(ownedResult), () =>").AppendLine("        {");
            EmitDestroy(output, model, service, destroy, "ownedResult", "            ");
            output.AppendLine("        });");
        }
        else output.AppendLine("        return NativeConversions.FromNative(rawResult);");
        for (int index = closers.Count - 1; index >= 0; index--) output.AppendLine(closers[index]);
        if (hasSpecialSpanElements)
        {
            output.AppendLine("        }").AppendLine("        finally").AppendLine("        {");
            foreach (string pins in temporaryPinArrays) output.AppendLine($"            foreach (MemoryHandle pin in {pins}) pin.Dispose();");
            output.AppendLine("        }");
        }
        output.AppendLine("    }").AppendLine();
        return output.ToString();
    }

    /// <summary>
    /// Native structs whose safe type has the same fields in the same order, so an array of one is
    /// an array of the other. The System.Numerics types are sequential floats; Color is this
    /// generator's positional record of NativeColor's fields, and its handwritten partial adds only
    /// methods. Other generated records are left out: a handwritten partial beside one could add a
    /// field the generator cannot see.
    /// </summary>
    private static readonly Dictionary<string, string[]> SameLayoutStructs = new(StringComparer.Ordinal)
    {
        ["NativeVec2"] = ["x", "y"],
        ["NativeVec3"] = ["x", "y", "z"],
        ["NativeVec4"] = ["x", "y", "z", "w"],
        ["NativeQuat"] = ["x", "y", "z", "w"],
        ["NativeColor"] = ["r", "g", "b", "a"],
    };

    /// <summary>
    /// Whether a stream of the safe element type can be passed to native as it is: a primitive the
    /// safe and raw surfaces spell alike (not bool, which is a byte natively), or one of
    /// <see cref="SameLayoutStructs"/>, whose declaration is checked here at generation time
    /// (clang gives field offsets in bits).
    /// </summary>
    private static bool HasSafeLayout(BindingModel model, string native)
    {
        if (native is "int16_t" or "int" or "int32_t" or "int64_t" or "uint16_t" or "uint32_t" or "uint64_t" or "size_t" or "float" or "double" or "uint8_t") return true;
        if (!SameLayoutStructs.TryGetValue(native, out string[]? names)) return false;
        Struct value = model.Structs[native];
        bool same = value.Size == 4L * names.Length
            && value.Fields.Count == names.Length
            && value.Fields.Select((field, index) => field.Name == names[index] && BindingModel.Bare(field.Type) == "float" && field.Array is null && field.Offset == 32L * index).All(match => match);
        if (!same) throw new InvalidOperationException($"{native} is no longer {names.Length} packed floats ({string.Join(", ", names)}), so its safe type's layout no longer matches it.");
        return true;
    }

    private static bool BorrowedSpanElementHasImmediateFields(BindingModel model, string element) =>
        model.Structs.TryGetValue(element, out Struct? value)
        && value.Fields.Any(field => BindingModel.Bare(field.Type) is "NativeUtf8Slice" or "NativeByteSlice");

    private static IEnumerable<string> BorrowedSpanElementPinNames(BindingModel model, Field spanField)
    {
        Struct value = model.Structs[BindingModel.Bare(spanField.Type)];
        return value.Fields
            .Where(field => BindingModel.Bare(field.Type) is "NativeUtf8Slice" or "NativeByteSlice")
            .Select(field => $"{spanField.Name}{Pascal(field.Name)}Pins");
    }

    private static void EmitBorrowedSpanElementMarshalling(StringBuilder output, BindingModel model, string requestArgument, Field spanField)
    {
        string element = BindingModel.Bare(spanField.Type);
        Struct value = model.Structs[element];
        string property = Pascal(spanField.Name);
        string values = $"{spanField.Name}Values";
        output.AppendLine($"        {SafeType(model, element)}[] {values} = {requestArgument}.{property}.ToArray();");
        foreach (Field field in value.Fields.Where(field => BindingModel.Bare(field.Type) is "NativeUtf8Slice" or "NativeByteSlice"))
        {
            string fieldProperty = Pascal(field.Name);
            string prefix = $"{spanField.Name}{fieldProperty}";
            if (BindingModel.Bare(field.Type) == "NativeUtf8Slice")
            {
                string bytes = $"{prefix}Bytes";
                string pins = $"{prefix}Pins";
                output.AppendLine($"        byte[][] {bytes} = {values}.Select(value => Encoding.UTF8.GetBytes(value.{fieldProperty} ?? throw new ArgumentNullException(nameof({requestArgument})))).ToArray();");
                output.AppendLine($"        {pins} = new MemoryHandle[{bytes}.Length];");
                output.AppendLine($"        for (int index = 0; index < {bytes}.Length; index++) {pins}[index] = {bytes}[index].AsMemory().Pin();");
            }
            else
            {
                string pins = $"{prefix}Pins";
                output.AppendLine($"        {pins} = new MemoryHandle[{values}.Length];");
                output.AppendLine($"        for (int index = 0; index < {values}.Length; index++) {pins}[index] = {values}[index].{fieldProperty}.Pin();");
            }
        }
        output.AppendLine($"        {element}[] {spanField.Name}Raw = new {element}[{values}.Length];");
        output.AppendLine($"        for (int index = 0; index < {values}.Length; index++)").AppendLine("        {");
        output.AppendLine($"            {spanField.Name}Raw[index] = new {element}").AppendLine("            {");
        foreach (Field field in value.Fields)
        {
            string expression = BorrowedSpanElementFieldExpression(field, values, spanField.Name);
            output.AppendLine($"                {RawIdentifier(field.Name)} = {expression},");
        }
        output.AppendLine("            };").AppendLine("        }");
    }

    private static string BorrowedSpanElementFieldExpression(Field field, string values, string spanName)
    {
        string bare = BindingModel.Bare(field.Type);
        string property = Pascal(field.Name);
        string prefix = $"{spanName}{property}";
        if (bare == "NativeUtf8Slice") return $"new NativeUtf8Slice {{ bytes = {prefix}Bytes[index].Length == 0 ? null : (byte*){prefix}Pins[index].Pointer, len = (nuint){prefix}Bytes[index].Length }}";
        if (bare == "NativeByteSlice") return $"new NativeByteSlice {{ bytes = {values}[index].{property}.Length == 0 ? null : (byte*){prefix}Pins[index].Pointer, len = (nuint){values}[index].{property}.Length }}";
        if (bare is "bool" or "_Bool") return $"NativeConversions.ToNativeBool({values}[index].{property})";
        return $"NativeConversions.ToNative({values}[index].{property})";
    }

    private static void EmitDestroy(StringBuilder output, BindingModel model, Service service, DestroyOperation destroy, string handle, string indent)
    {
        string native = NativeTableField(service, destroy.Owner);
        Callback callback = model.Callbacks[destroy.Owner.Operations.Single(candidate => candidate.Name == destroy.Name).Callback];
        bool hasErrorReadout = BindingModel.HasOperationErrorReceipt(callback.Parameters.Skip(1).ToArray());
        EmitLaneCheck(output, destroy.Owner, destroy.Name, indent);
        if (hasErrorReadout)
        {
            output.AppendLine($"{indent}NativeOperationErrorReceipt rawDestroyError = default;");
            output.AppendLine($"{indent}int disposeStatus = {native}.{RawIdentifier(destroy.Name)}.Pointer({native}.context, {handle}, &rawDestroyError);");
            EmitRequire(output, model, service, destroy.Owner, destroy.Name, hasErrorReadout, indent, status: "disposeStatus", errorReadout: "rawDestroyError");
            return;
        }
        output.AppendLine($"{indent}int disposeStatus = {native}.{RawIdentifier(destroy.Name)}.Pointer({native}.context, {handle});");
        EmitRequire(output, model, service, destroy.Owner, destroy.Name, hasErrorReadout, indent, status: "disposeStatus");
    }

    // A Debug product build refuses an Engine call made off the Engine's call lane before it reaches native code.
    private static void EmitLaneCheck(StringBuilder output, Service service, string operation, string indent) =>
        output.AppendLine($"{indent}global::Rusty.Engine.NativeProduct.EngineCallLane.Check(\"{SafeServiceName(service.Name)}\", \"{Pascal(operation)}\");");

    private static void EmitRequire(StringBuilder output, BindingModel model, Service emittedService, Service operationService, string operation, bool hasErrorReadout, string indent, string status = "status", string errorReadout = "rawError")
    {
        string safeService = SafeServiceName(operationService.Name);
        string safeOperation = Pascal(operation);
        if (!hasErrorReadout)
        {
            output.AppendLine($"{indent}NativeCall.Require(\"{safeService}\", \"{safeOperation}\", {status});");
            return;
        }
        output.AppendLine($"{indent}NativeCall.Require(\"{safeService}\", \"{safeOperation}\", {status}, {errorReadout});");
    }

    private static string BorrowedFieldExpression(Field field, string requestArgument)
    {
        string bare = BindingModel.Bare(field.Type);
        string property = Pascal(field.Name);
        if (bare == "NativeUtf8Slice") return $"new NativeUtf8Slice {{ bytes = {field.Name}Bytes.Length == 0 ? null : {field.Name}Pointer, len = (nuint){field.Name}Bytes.Length }}";
        if (bare == "NativeByteSlice") return $"new NativeByteSlice {{ bytes = {requestArgument}.{property}.Length == 0 ? null : (byte*){field.Name}Pin.Pointer, len = (nuint){requestArgument}.{property}.Length }}";
        if (bare == "NativeWritableByteSlice") return $"new NativeWritableByteSlice {{ bytes = {requestArgument}.{property}.Length == 0 ? null : (byte*){field.Name}Pin.Pointer, len = (nuint){requestArgument}.{property}.Length }}";
        if (bare == "NativeStructuredValue") return $"new NativeStructuredValue {{ nodes = {requestArgument}.{property}.Nodes.Length == 0 ? null : (NativeStructuredValueNode*){field.Name}NodesPin.Pointer, node_count = (nuint){requestArgument}.{property}.Nodes.Length, edges = {requestArgument}.{property}.Edges.Length == 0 ? null : (uint*){field.Name}EdgesPin.Pointer, edge_count = (nuint){requestArgument}.{property}.Edges.Length, root = {requestArgument}.{property}.Root, utf8 = {requestArgument}.{property}.Utf8.Length == 0 ? null : (byte*){field.Name}Utf8Pin.Pointer, utf8_len = (nuint){requestArgument}.{property}.Utf8.Length }}";
        if (field.Type.Contains('*', StringComparison.Ordinal)) return $"{requestArgument}.{property}.Length == 0 ? null : {field.Name}Pointer";
        if (bare is "bool" or "_Bool") return $"NativeConversions.ToNativeBool({requestArgument}.{property})";
        return $"NativeConversions.ToNative({requestArgument}.{property})";
    }

    private static string ToNativeExpression(Field field, string value) => BindingModel.Bare(field.Type) is "bool" or "_Bool" ? $"ToNativeBool({value})" : $"ToNative({value})";
    private static string ToNativeFieldExpression(BindingModel model, Struct value, Field field, string source)
    {
        string converted = ToNativeExpression(field, source);
        return IsDisposableHandle(model, BindingModel.Bare(field.Type)) && IsOptionalOwnedHandleField(value, field)
            ? $"{source} is null ? default : {converted}"
            : converted;
    }
    private static string FromNativeExpression(Field field, string value) => BindingModel.Bare(field.Type) is "bool" or "_Bool" ? $"FromNativeBool({value})" : $"FromNative({value})";
    private static string ResultElementFromNativeExpression(BindingModel model, Field field, string value) => BindingModel.Bare(field.Type) switch
    {
        "NativeUtf8Slice" => $"CopyUtf8({value})",
        "NativeByteSlice" => $"CopyBytes({value})",
        "NativeAnimationFeedbackText" => FromNativeExpression(field, value),
        string type when model.Structs.ContainsKey(type) => $"CopyResultMetadata({value})",
        _ => FromNativeExpression(field, value),
    };
    private static string ResultMetadataFromNativeExpression(BindingModel model, Field field, string value) => BindingModel.Bare(field.Type) switch
    {
        "NativeUtf8Slice" => $"CopyUtf8({value})",
        "NativeAnimationFeedbackText" => FromNativeExpression(field, value),
        string type when model.Structs.ContainsKey(type) => $"CopyResultMetadata({value})",
        _ => FromNativeExpression(field, value),
    };
    private static string SafeResultMetadataType(BindingModel model, Field field) => BindingModel.Bare(field.Type) switch
    {
        "NativeUtf8Slice" => "string",
        _ => SafeType(model, BindingModel.Bare(field.Type)),
    };

    private static IEnumerable<Struct> ResultMetadataStructures(BindingModel model)
    {
        HashSet<string> names = new(StringComparer.Ordinal);
        void Include(Field field)
        {
            string type = BindingModel.Bare(field.Type);
            // Inline animation text has its own FromNative conversion.
            if (type is "NativeUtf8Slice" or "NativeByteSlice" or "NativeAnimationFeedbackText" || !model.Structs.TryGetValue(type, out Struct? value) || !names.Add(type)) return;
            foreach (Field nested in value.Fields) Include(nested);
        }
        foreach (Struct copied in model.Structs.Values.Where(copied => HasResultMetadata(model, copied)))
        {
            foreach (Field field in ResultMetadataFields(copied)) Include(field);
        }
        foreach (Struct copied in model.Structs.Values.Where(copied => BindingModel.IsBorrowedResult(copied.Name, model.Structs)))
        {
            foreach (Field pointer in ResultPointers(copied))
            {
                if (model.Structs.TryGetValue(BindingModel.Bare(pointer.Type), out Struct? element))
                {
                    foreach (Field field in element.Fields) Include(field);
                }
            }
        }
        return names.OrderBy(name => name, StringComparer.Ordinal).Select(name => model.Structs[name]);
    }

    private static string[] Inputs(Callback callback)
    {
        string[] args = ServiceParameters(callback);
        if (args.Length > 0 && !args[^1].StartsWith("const ", StringComparison.Ordinal) && args[^1].Contains('*', StringComparison.Ordinal) && BindingModel.Bare(args[^1]) != "void") return args[..^1];
        return args;
    }
    private static string? ResultParameter(Callback callback)
    {
        string[] args = ServiceParameters(callback);
        string last = args.Last();
        return !last.StartsWith("const ", StringComparison.Ordinal) && last.Contains('*', StringComparison.Ordinal) && BindingModel.Bare(last) != "void" ? BindingModel.Bare(last) : null;
    }
    private static string[] ServiceParameters(Callback callback)
    {
        string[] args = callback.Parameters.Skip(1).ToArray();
        return BindingModel.HasOperationErrorReceipt(args) ? args[..^1] : args;
    }
    private static bool IsSpanCall(string[] input) => input.Length == 2 && input[0].StartsWith("const ", StringComparison.Ordinal) && input[0].Contains('*', StringComparison.Ordinal) && BindingModel.Bare(input[1]) == "size_t";
    private static bool HasBorrowedFields(BindingModel model, Struct value) => HasBorrowedFields(model, value, new HashSet<string>(StringComparer.Ordinal));
    private static bool HasBorrowedFields(BindingModel model, Struct value, HashSet<string> seen)
    {
        if (!seen.Add(value.Name)) return false;
        foreach (Field field in value.Fields)
        {
            string type = BindingModel.Bare(field.Type);
            if (field.Type.Contains('*', StringComparison.Ordinal) || type is "NativeUtf8Slice" or "NativeByteSlice" or "NativeWritableByteSlice" or "NativeStructuredValue") return true;
            if (model.Structs.TryGetValue(type, out Struct? nested) && nested is not null && HasBorrowedFields(model, nested, seen)) return true;
        }
        return false;
    }
    private static IEnumerable<Field> DisposableHandleFields(BindingModel model, Struct value) => value.Fields.Where(field => IsDisposableHandle(model, BindingModel.Bare(field.Type)));
    private static bool HasDisposableHandleField(BindingModel model, Struct value) => DisposableHandleFields(model, value).Any();
    // A value holding a disposable handle, itself or in a nested value (an
    // OptionalCamera in a request), converts only toward native: a raw handle
    // cannot rebuild its owner.
    private static bool ContainsDisposableHandle(BindingModel model, Struct value) => HasDisposableHandleField(model, value)
        || value.Fields.Any(field => !field.Type.Contains('*', StringComparison.Ordinal)
            && model.Structs.TryGetValue(BindingModel.Bare(field.Type), out Struct? nested)
            && nested.Name != value.Name
            && ContainsDisposableHandle(model, nested));
    private static bool IsOwnedHandleOutputStructure(BindingModel model, Struct value) => model.Services
        .SelectMany(service => service.Operations.Select(operation => model.Callbacks[operation.Callback]))
        .Select(ResultParameter)
        .Any(result => result == value.Name);
    // A receipt whose ABI type explicitly says Optional represents an absent
    // retained handle as zero. Other output records require an owning value.
    private static bool IsOptionalOwnedHandleField(Struct value, Field field) => value.Name.Contains("Optional", StringComparison.Ordinal);
    private static IEnumerable<DestroyOperation> OwnedResultDestroyOperations(BindingModel model, Service service, string result)
    {
        if (IsDisposableHandle(model, result)) return [DestroyFor(model, service, result)];
        return model.Structs.TryGetValue(result, out Struct? value)
            ? DisposableHandleFields(model, value).Select(field => DestroyFor(model, service, BindingModel.Bare(field.Type)))
            : [];
    }
    private static DestroyOperation DestroyFor(BindingModel model, Service service, string handle) => ResolveDestroy(model, service, handle);

    private static DestroyOperation ResolveDestroy(BindingModel model, Service service, string handle)
    {
        DestroyOperation[] local = DestroyOperations(model, service, handle).ToArray();
        if (local.Length == 1) return local[0];
        if (local.Length > 1) throw DestroyResolutionFailure(service, handle, local);
        DestroyOperation[] foreign = model.Services.Where(candidate => candidate.Name != service.Name)
            .SelectMany(candidate => DestroyOperations(model, candidate, handle)).ToArray();
        if (foreign.Length == 1) return foreign[0];
        if (foreign.Length == 0) throw new InvalidOperationException($"no destroy operation found for {handle} in {service.Name} or another NativeEngineApi service");
        throw DestroyResolutionFailure(service, handle, foreign);
    }

    private static IEnumerable<DestroyOperation> DestroyOperations(BindingModel model, Service service, string handle) => service.Operations
        .Where(operation => IsDestroy(model.Callbacks[operation.Callback]) && BindingModel.Bare(model.Callbacks[operation.Callback].Parameters[1]) == handle)
        .Select(operation => new DestroyOperation(service, operation.Name));

    private static InvalidOperationException DestroyResolutionFailure(Service service, string handle, IEnumerable<DestroyOperation> candidates) => new(
        $"ambiguous destroy owner for {handle} requested by {service.Name}: {string.Join(", ", candidates.Select(candidate => $"{candidate.Owner.Name}.{candidate.Name}"))}");

    private static IEnumerable<Service> ForeignNativeTableOwners(BindingModel model, Service service)
    {
        HashSet<string> names = new(StringComparer.Ordinal);
        foreach ((string name, string callbackName) in service.Operations)
        {
            Callback callback = model.Callbacks[callbackName];
            if (IsDestroy(callback)) continue;
            string? result = ResultParameter(callback);
            if (result is null) continue;
            foreach (DestroyOperation destroy in OwnedResultDestroyOperations(model, service, result)) names.Add(destroy.Owner.Name);
        }
        names.Remove(service.Name);
        return model.Services.Where(candidate => names.Contains(candidate.Name));
    }

    private static string NativeTableParameter(Service service) => char.ToLowerInvariant(service.Name[0]) + service.Name[1..];
    private static string NativeTableField(Service emittedService, Service owner) => emittedService.Name == owner.Name ? "_native" : $"_{NativeTableParameter(owner)}";

    private static bool IsSafeValue(Struct value, BindingModel model) => value.Name is not "NativeEngineApi" and not "NativeProductApi" and not "NativeEngineTestHostRequest" and not "NativeProductAbiHandshakeV1" and not "NativeProductCreateArgs" and not "NativeProductUpdateArgs" and not "NativeProductCallError" and not "NativeContentFile" and not "NativeInputBinding" and not "NativeInputSequence" and not "NativeInputDescriptor" and not "NativeInputMapping" and not "NativeInputConfiguration" and not "NativeInputEvent" and not "NativeUtf8Slice" and not "NativeByteSlice" and not "NativeWritableByteSlice" and not "NativeStructuredValue" and not "NativeOperationErrorReceipt" and not "NativeVec2" and not "NativeVec3" and not "NativeVec4" and not "NativeQuat" and not "NativeAnimationFeedbackText" && !value.Name.EndsWith("Api", StringComparison.Ordinal) && !BindingModel.IsBorrowedResult(value.Name, model.Structs);
    private static IReadOnlyList<(Field Field, string Type)> SafeFields(Struct value, BindingModel model)
    {
        List<(Field, string)> fields = [];
        for (int index = 0; index < value.Fields.Count; index++)
        {
            Field field = value.Fields[index];
            if (BindingModel.Bare(field.Type) == "NativeUtf8Slice") { fields.Add((field, "string")); continue; }
            if (BindingModel.Bare(field.Type) == "NativeByteSlice") { fields.Add((field, "ReadOnlyMemory<byte>")); continue; }
            if (BindingModel.Bare(field.Type) == "NativeWritableByteSlice") { fields.Add((field, "Memory<byte>")); continue; }
            if (BindingModel.Bare(field.Type) == "NativeStructuredValue") { fields.Add((field, "UiValue")); continue; }
            if (field.Type.Contains('*', StringComparison.Ordinal))
            {
                if (index + 1 >= value.Fields.Count || !(value.Fields[index + 1].Name == $"{field.Name}_len" || value.Fields[index + 1].Name == $"{field.Name}_count")) throw new InvalidOperationException($"unsupported value field {value.Name}.{field.Name} ({field.Type}): pointer values require an adjacent _len or _count field.");
                fields.Add((field, $"ReadOnlyMemory<{SafeType(model, BindingModel.Bare(field.Type))}>")); index++; continue;
            }
            string fieldType = SafeType(model, BindingModel.Bare(field.Type));
            if (IsDisposableHandle(model, BindingModel.Bare(field.Type)) && IsOptionalOwnedHandleField(value, field)) fieldType += "?";
            fields.Add((field, fieldType));
        }
        return fields;
    }
    private static string SafeReturn(BindingModel model, Callback callback)
    {
        string last = ServiceParameters(callback).Last();
        if (last.StartsWith("const ", StringComparison.Ordinal) || !last.Contains('*', StringComparison.Ordinal) || BindingModel.Bare(last) == "void") return "void";
        string handle = BindingModel.Bare(last);
        if (BindingModel.IsBorrowedResult(handle, model.Structs))
        {
            if (handle == "NativeByteResult") return "ReadOnlyMemory<byte>";
            Struct copied = model.Structs[handle];
            if (UsesResultReceipt(model, copied)) return ResultReceiptType(copied);
            Field pointer = copied.Fields.First(field => field.Type.Contains('*', StringComparison.Ordinal));
            return $"ReadOnlyMemory<{SafeType(model, BindingModel.Bare(pointer.Type))}>";
        }
        return IsDisposableHandle(model, handle) ? OwnerType(handle) : SafeType(handle);
    }
    private static string SafeParameters(BindingModel model, Callback callback)
    {
        string[] args = ServiceParameters(callback);
        if (args.Length > 0 && !args[^1].StartsWith("const ", StringComparison.Ordinal) && args[^1].Contains('*', StringComparison.Ordinal) && BindingModel.Bare(args[^1]) != "void") args = args[..^1];
        if (args.Length == 2 && args[0].StartsWith("const ", StringComparison.Ordinal) && args[0].Contains('*', StringComparison.Ordinal) && BindingModel.Bare(args[1]) == "size_t")
        {
            string item = BindingModel.Bare(args[0]);
            return item == "NativeInputMapping" ? "ReadOnlySpan<ProductInputMapping> mappings" : $"ReadOnlySpan<{SafeType(model, item)}> values";
        }
        return string.Join(", ", args.Select((type, index) => $"{SafeType(model, BindingModel.Bare(type))} arg{index}"));
    }
    private static string SafeType(string native) => native switch { "bool" or "_Bool" => "bool", "int16_t" => "short", "int" or "int32_t" => "int", "int64_t" => "long", "uint16_t" => "ushort", "uint32_t" => "uint", "uint64_t" => "ulong", "size_t" => "nuint", "float" => "float", "double" => "double", "uint8_t" => "byte", "NativeVec2" => "Vector2", "NativeVec3" => "Vector3", "NativeVec4" => "Vector4", "NativeQuat" => "Quaternion", "NativeStructuredValue" => "UiValue", "NativeAnimationFeedbackText" => "string", _ when native.StartsWith("Native", StringComparison.Ordinal) => native["Native".Length..], _ => native };
    private static string SafeEnumMember(string enumName, string member) => RawIdentifier(member.StartsWith($"{enumName}_", StringComparison.Ordinal) ? member[(enumName.Length + 1)..] : member);
    private static string SafeType(BindingModel model, string native) => IsDisposableHandle(model, native) ? OwnerType(native) : SafeType(native);
    private static string RawType(string type)
    {
        string value = type.Replace("const ", "", StringComparison.Ordinal).Replace("struct ", "", StringComparison.Ordinal).Replace("enum ", "", StringComparison.Ordinal).Trim(); int pointers = value.Count(character => character == '*'); value = value.TrimEnd('*').Trim();
        string mapped = value switch { "void" => "void", "bool" or "_Bool" => "byte", "int16_t" => "short", "int32_t" or "int" => "int", "int64_t" => "long", "uint16_t" => "ushort", "uint32_t" => "uint", "uint64_t" => "ulong", "size_t" => "nuint", "float" => "float", "double" => "double", "uint8_t" => "byte", _ => value };
        return mapped + new string('*', pointers);
    }
    private static string RawFieldDeclaration(Field field)
    {
        if (field.Array is FixedArray array) return $"internal {InlineArrayType(array)} {RawIdentifier(field.Name)};";
        const string marker = " (*)(";
        if (!field.Type.Contains(marker, StringComparison.Ordinal)) return $"internal {RawType(field.Type)} {RawIdentifier(field.Name)};";
        int markerIndex = field.Type.IndexOf(marker, StringComparison.Ordinal);
        string returnType = field.Type[..markerIndex];
        string parameters = field.Type[(markerIndex + marker.Length)..^1];
        string[] rawParameters = parameters == "void" ? [] : parameters.Split(", ", StringSplitOptions.TrimEntries);
        return $"internal delegate* unmanaged[Cdecl]<{string.Join(", ", rawParameters.Select(RawType).Append(RawType(returnType)))}> {RawIdentifier(field.Name)};";
    }
    private static string InlineArrayType(FixedArray array)
    {
        string element = new(RawType(array.ElementType).Select(character => char.IsLetterOrDigit(character) ? character : '_').ToArray());
        return $"NativeInlineArray_{element}_{array.Length}";
    }
    /// <summary>
    /// <paramref name="doc"/> with its code spans in C# names: a snake_case
    /// identifier, or one of <paramref name="fields"/>, becomes PascalCase.
    /// </summary>
    private static string? CSharpNames(string? doc, IEnumerable<string> fields)
    {
        if (doc is null) return null;
        HashSet<string> names = [.. fields];
        return System.Text.RegularExpressions.Regex.Replace(doc, "<c>([a-z][a-z0-9_]*)</c>", match =>
        {
            string name = match.Groups[1].Value;
            return name.Contains('_') || names.Contains(name) ? $"<c>{Pascal(name)}</c>" : match.Value;
        });
    }

    /// <summary>Writes a summary and the documented parameters, if any.</summary>
    private static void XmlDoc(StringBuilder output, string indent, string? summary, IEnumerable<(string Name, string? Doc)> parameters)
    {
        if (summary is not null) output.AppendLine($"{indent}/// <summary>{summary}</summary>");
        foreach ((string name, string? doc) in parameters)
        {
            if (doc is not null) output.AppendLine($"{indent}/// <param name=\"{name}\">{doc}</param>");
        }
    }

    private static string Pascal(string value) => string.Concat(value.Split('_', StringSplitOptions.RemoveEmptyEntries).Select(part => char.ToUpperInvariant(part[0]) + part[1..]));
    private static readonly HashSet<string> CSharpKeywords = new(StringComparer.Ordinal)
    {
        // Reserved keywords.
        "abstract", "as", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class", "const", "continue", "decimal", "default", "delegate", "do", "double", "else", "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for", "foreach", "goto", "if", "implicit", "in", "int", "interface", "internal", "is", "lock", "long", "namespace", "new", "null", "object", "operator", "out", "override", "params", "private", "protected", "public", "readonly", "ref", "return", "sbyte", "sealed", "short", "sizeof", "stackalloc", "static", "string", "struct", "switch", "this", "throw", "true", "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "virtual", "void", "volatile", "while",
        // Contextual keywords are also escaped at the raw ABI boundary so a
        // future language-version change cannot make a generated member invalid.
        "add", "alias", "allows", "and", "ascending", "async", "await", "by", "descending", "dynamic", "equals", "extension", "field", "file", "from", "get", "global", "group", "init", "into", "join", "let", "managed", "nameof", "nint", "not", "notnull", "nuint", "on", "or", "orderby", "partial", "record", "ref", "remove", "required", "scoped", "select", "set", "unmanaged", "unbox", "value", "var", "when", "where", "with", "yield"
    };
    private static string RawIdentifier(string value) => CSharpKeywords.Contains(value) ? $"@{value}" : value;
    private static string SafeServiceName(string service) => service == "Rng" ? "Random" : service;
    private static bool IsDestroy(Callback callback)
    {
        int parameterCount = callback.Parameters.Count;
        if (BindingModel.HasOperationErrorReceipt(callback.Parameters.Skip(1).ToArray())) parameterCount--;
        return parameterCount == 2
            && BindingModel.Bare(callback.Parameters[1]).EndsWith("Handle", StringComparison.Ordinal)
            && callback.Name.Contains("Destroy", StringComparison.Ordinal);
    }
    private static IEnumerable<string> DisposableHandleTypes(BindingModel model) => model.Services.SelectMany(service => service.Operations.Select(operation => model.Callbacks[operation.Callback])).Where(IsDestroy).Select(callback => BindingModel.Bare(callback.Parameters[1])).Distinct(StringComparer.Ordinal);
    private static bool IsDisposableHandle(BindingModel model, string handle) => DisposableHandleTypes(model).Contains(handle, StringComparer.Ordinal);
    private static string OwnerType(string handle) => SafeType(handle).Replace("Handle", "", StringComparison.Ordinal);
    private static IEnumerable<Field> ResultPointers(Struct copied) => copied.Fields.Where(field => field.Type.Contains('*', StringComparison.Ordinal));
    private static IEnumerable<Field> ResultMetadataFields(Struct copied)
    {
        HashSet<string> collectionFields = ResultPointers(copied)
            .SelectMany(pointer => new[] { pointer.Name, $"{pointer.Name}_len" })
            .ToHashSet(StringComparer.Ordinal);
        return copied.Fields.Where(field => !collectionFields.Contains(field.Name));
    }
    private static bool HasResultMetadata(BindingModel model, Struct copied) => copied.Name != "NativeByteResult" && BindingModel.IsBorrowedResult(copied.Name, model.Structs) && ResultMetadataFields(copied).Any();
    private static bool UsesResultReceipt(BindingModel model, Struct copied) => copied.Name != "NativeByteResult" && BindingModel.IsBorrowedResult(copied.Name, model.Structs) && (ResultPointers(copied).Skip(1).Any() || HasResultMetadata(model, copied));
    private static string ResultReceiptType(Struct copied) => SafeType(copied.Name);
    private static StringBuilder Header(string purpose) => new($"// <auto-generated />{Environment.NewLine}// Generated from csharp-engine-abi through the ClangSharp AST: {purpose}.{Environment.NewLine}// Do not edit.{Environment.NewLine}#nullable enable{Environment.NewLine}using System;{Environment.NewLine}using System.Numerics;{Environment.NewLine}using System.Runtime.InteropServices;{Environment.NewLine}{Environment.NewLine}");
}
