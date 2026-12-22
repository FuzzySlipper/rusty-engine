using System.Text;

namespace Rusty.Engine;

/// <summary>A snapshot of bundled product files admitted by the Engine host.</summary>
/// <remarks>
/// Paths are case-sensitive, content-root-relative names with '/' separators.
/// Reads access the admitted memory snapshot, not the host filesystem. The product
/// owns file formats and interpretation. Retained path and payload memory must not
/// be mutated by callers.
/// </remarks>
public sealed class ProductContent
{
    private readonly Dictionary<string, ProductContentFile> byPath;
    private KeyValuePair<string, ProductContentFile>[] orderedFiles;
    private readonly IContentService? service;

    public ProductContent(ReadOnlyMemory<ProductContentFile> files)
        : this(files, null) { }

    public ProductContent(ReadOnlyMemory<ProductContentFile> files, IContentService? service)
    {
        this.service = service;
        Files = files.ToArray();
        byPath = new(StringComparer.Ordinal);
        foreach (ProductContentFile file in Files.Span)
            byPath[file.RelativePath] = file;
        orderedFiles = byPath.OrderBy(pair => pair.Key, StringComparer.Ordinal).ToArray();
    }

    /// <summary>The admitted entries in their original order, for existing bulk consumers.</summary>
    public ReadOnlyMemory<ProductContentFile> Files { get; private set; }

    /// <summary>
    /// Takes the new bytes of live loose content files the Engine re-admitted (`rusty dev` with
    /// <c>RustyEngineLiveContent</c>), before the update that reports them. Earlier reads keep the
    /// memory they returned.
    /// </summary>
    internal void Reload(ReadOnlySpan<ContentChange> changes)
    {
        if (changes.IsEmpty || service is null) return;
        ProductContentFile[] files = Files.ToArray();
        foreach (ContentChange change in changes)
        {
            using ContentReference reference = service.OpenReference(new(change.Path));
            ReadOnlyMemory<byte> bytes = service.ReadBytes(new(reference, 0, checked((uint)change.ByteLength)));
            ProductContentFile file = new(Encoding.UTF8.GetBytes(change.Path), bytes);
            int index = Array.FindIndex(files, existing => existing.RelativePath == change.Path);
            if (index < 0) files = [.. files, file];
            else files[index] = file;
            byPath[change.Path] = file;
        }
        Files = files;
        orderedFiles = byPath.OrderBy(pair => pair.Key, StringComparer.Ordinal).ToArray();
    }

    /// <summary>Discover build-declared bundles without loading their file bodies.</summary>
    public ReadOnlyMemory<ContentBundleInfo> ListBundles() => service is null ? ReadOnlyMemory<ContentBundleInfo>.Empty : service.ListBundles();

    /// <summary>
    /// Open one immutable bundle from its inventory; no file body is read until it is used. A file
    /// missing, or of a different length, since staging throws <see cref="EngineCallException"/>
    /// when read. Dispose the bundle when its collection is no longer needed.
    /// </summary>
    public ProductContentBundle OpenBundle(string id)
    {
        ArgumentNullException.ThrowIfNull(id);
        if (service is null)
            throw new FileNotFoundException($"ProductContent bundle was not found: {id}", id);
        ContentBundle handle;
        try { handle = service.OpenBundle(new(id)); }
        catch (EngineCallException error)
        {
            throw new IOException($"ProductContent bundle '{id}' could not be opened. Check its ID.", error);
        }
        try { return new ProductContentBundle(id, service, handle); }
        catch { handle.Dispose(); throw; }
    }

    /// <summary>
    /// Open a content container the product located (packed with <c>rusty pack-content</c>) as
    /// an ordinary bundle. Dispose it when its collection is no longer needed.
    /// </summary>
    public ProductContentBundle OpenContainer(string path) => service is null
        ? throw new FileNotFoundException($"Content container was not opened: {path}", path)
        : ProductContentBundle.OpenContainer(service, path);

    /// <summary>Find an optional file by its exact content-relative path.</summary>
    public bool TryReadFile(string path, out ProductContentFile file) => byPath.TryGetValue(path, out file);

    /// <summary>Read a required file, or throw <see cref="FileNotFoundException"/>.</summary>
    public ProductContentFile ReadFile(string path) => TryReadFile(path, out ProductContentFile file)
        ? file : throw new FileNotFoundException($"Bundled product content was not found: {path}", path);

    public ReadOnlyMemory<byte> ReadBytes(string path) => ReadFile(path).Bytes;

    /// <summary>Decode a bundled file as UTF-8, accepting an optional UTF-8 BOM.</summary>
    public string ReadText(string path) => ReadFile(path).ReadText();

    /// <summary>Read files directly in a directory, or in its entire subtree when recursive.</summary>
    /// <remarks>
    /// An empty path selects the content root. A trailing '/' is optional. Results
    /// are ordered by full relative path using ordinal comparison. Missing or empty
    /// directories return an empty array; directory entries themselves are not retained.
    /// No filename, including _index.json, has special Engine meaning.
    /// </remarks>
    public ProductContentFile[] ReadDirectory(string path = "", bool recursive = false)
    {
        ArgumentNullException.ThrowIfNull(path);
        string directory = path.TrimEnd('/');
        // A leading slash is not the content root: all names are relative.
        if (path.StartsWith('/')) return [];
        string prefix = directory.Length == 0 ? "" : directory + "/";
        List<ProductContentFile> result = [];
        foreach ((string name, ProductContentFile file) in orderedFiles)
        {
            if (!name.StartsWith(prefix, StringComparison.Ordinal)) continue;
            if (!recursive && name.AsSpan(prefix.Length).Contains('/')) continue;
            result.Add(file);
        }
        return result.ToArray();
    }
}

public readonly record struct ProductContentFile(ReadOnlyMemory<byte> Path, ReadOnlyMemory<byte> Bytes)
{
    /// <summary>The UTF-8 path decoded as a content-root-relative name.</summary>
    public string RelativePath => Encoding.UTF8.GetString(Path.Span);

    public string Name
    {
        get
        {
            string path = RelativePath;
            return path[(path.LastIndexOf('/') + 1)..];
        }
    }

    public string ReadText()
    {
        ReadOnlySpan<byte> bytes = Bytes.Span;
        if (bytes.StartsWith(Encoding.UTF8.Preamble)) bytes = bytes[Encoding.UTF8.Preamble.Length..];
        return Encoding.UTF8.GetString(bytes);
    }
}
