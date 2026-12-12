using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.Build.Framework;
using Microsoft.Build.Utilities;

/// Writes the staged content's inventories: `.rusty-content.json`, every
/// staged content file with its length, write time and SHA-256, which the
/// running product takes as written; and `.rusty-bundles.json`, each declared
/// bundle's files, from the same digests. A file whose length and write time
/// both equal its previous entry keeps that entry's digest; any other is
/// hashed, in parallel.
public sealed class RustyEngineContentIndexTask : Task
{
    private const string ManifestFileName = ".rusty-bundles.json";
    private const string IndexFileName = ".rusty-content.json";

    // One entry as this task writes it. The path is kept in its written JSON
    // form, the key a current file is looked up by.
    private static readonly Regex IndexEntry = new Regex(
        "\\{\"path\":(\"(?:[^\"\\\\]|\\\\.)*\"),\"byteLength\":(\\d+),\"writeTime\":(-?\\d+),\"sha256\":\"([0-9a-f]{64})\"\\}",
        RegexOptions.CultureInvariant);

    [Required]
    public string ContentRoot { get; set; } = string.Empty;

    [Required]
    public string StagedContentRoot { get; set; } = string.Empty;

    public ITaskItem[] Bundles { get; set; } = Array.Empty<ITaskItem>();

    public override bool Execute()
    {
        var sourceContentRoot = Path.GetFullPath(ContentRoot);
        var stagedContentRoot = Path.GetFullPath(StagedContentRoot);
        if (!Directory.Exists(sourceContentRoot))
        {
            Log.LogError("RustyEngineProductContentRoot does not exist: {0}", sourceContentRoot);
            return false;
        }

        if (!Directory.Exists(stagedContentRoot))
        {
            Log.LogError("Rusty Engine did not stage ProductContent at {0}", stagedContentRoot);
            return false;
        }

        foreach (var reserved in new[] { ManifestFileName, IndexFileName })
        {
            var sourcePath = Path.Combine(sourceContentRoot, reserved);
            if (File.Exists(sourcePath))
            {
                Log.LogError(
                    "ProductContent reserves {0} for an Engine-generated content inventory; remove the input file at {1}.",
                    reserved,
                    sourcePath);
                return false;
            }
        }

        var stagedManifestPath = Path.Combine(stagedContentRoot, ManifestFileName);
        var stagedIndexPath = Path.Combine(stagedContentRoot, IndexFileName);

        var bundleDefinitions = new List<BundleDefinition>();
        var bundleIds = new HashSet<string>(StringComparer.Ordinal);
        foreach (var bundle in Bundles)
        {
            var id = bundle.ItemSpec;
            if (!bundleIds.Add(id))
            {
                Log.LogError("RustyEngineContentBundle ID '{0}' is declared more than once.", id);
                continue;
            }

            var root = bundle.GetMetadata("Root");
            if (string.IsNullOrEmpty(root))
            {
                root = id;
            }

            var sourceRoot = Path.GetFullPath(Path.Combine(sourceContentRoot, root));
            var stagedRoot = Path.GetFullPath(Path.Combine(stagedContentRoot, root));
            // The inventory records the directory the root names, relative to
            // the content root and with '/' on every OS, as the Engine matches
            // content paths: "./rooms/" and "rooms/../rooms" are "rooms".
            var contentPrefix = sourceContentRoot.TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
            if (sourceRoot.StartsWith(contentPrefix, StringComparison.Ordinal))
            {
                root = sourceRoot.Substring(contentPrefix.Length).TrimEnd(Path.DirectorySeparatorChar);
            }

            root = root.Replace('\\', '/');

            if (!Directory.Exists(sourceRoot))
            {
                Log.LogError("RustyEngineContentBundle '{0}' Root does not exist under RustyEngineProductContentRoot: {1}", id, sourceRoot);
                continue;
            }

            if (!Directory.Exists(stagedRoot))
            {
                Log.LogError("RustyEngineContentBundle '{0}' Root was not staged under content: {1}", id, stagedRoot);
                continue;
            }

            bundleDefinitions.Add(new BundleDefinition(id, root, stagedRoot));
        }

        if (Log.HasLoggedErrors)
        {
            return false;
        }

        var digests = WriteIndex(stagedContentRoot, stagedIndexPath);
        if (bundleDefinitions.Count == 0)
        {
            File.Delete(stagedManifestPath);
            return true;
        }

        bundleDefinitions.Sort((left, right) => StringComparer.Ordinal.Compare(left.Id, right.Id));
        var manifest = new StringBuilder();
        manifest.Append("{\"bundles\":[");
        for (var bundleIndex = 0; bundleIndex < bundleDefinitions.Count; bundleIndex++)
        {
            if (bundleIndex > 0)
            {
                manifest.Append(',');
            }

            var bundle = bundleDefinitions[bundleIndex];
            manifest.Append("{\"id\":");
            AppendJsonString(manifest, bundle.Id);
            manifest.Append(",\"root\":");
            AppendJsonString(manifest, bundle.Root);
            manifest.Append(",\"files\":[");

            var files = new List<string>(Directory.EnumerateFiles(bundle.StagedRoot, "*", SearchOption.AllDirectories));
            files.Sort((left, right) => StringComparer.Ordinal.Compare(
                ToBundleRelativePath(bundle.StagedRoot, left),
                ToBundleRelativePath(bundle.StagedRoot, right)));

            for (var fileIndex = 0; fileIndex < files.Count; fileIndex++)
            {
                if (fileIndex > 0)
                {
                    manifest.Append(',');
                }

                var filePath = files[fileIndex];
                var relativePath = ToBundleRelativePath(bundle.StagedRoot, filePath);
                manifest.Append("{\"path\":");
                AppendJsonString(manifest, relativePath);
                manifest.Append(",\"byteLength\":");
                manifest.Append(new FileInfo(filePath).Length.ToString(CultureInfo.InvariantCulture));
                manifest.Append(",\"sha256\":");
                AppendJsonString(manifest, digests[Path.GetFullPath(filePath)]);
                manifest.Append('}');
            }

            manifest.Append("]}");
        }

        manifest.Append("]}");
        WriteWhole(stagedManifestPath, manifest.ToString());
        return true;
    }

    /// Writes the content index for every file under the staged content root
    /// but the two inventories, reusing each previous digest whose length and
    /// write time are unchanged, and returns every digest by full path.
    /// Write times are UTC ticks (100 ns), as .NET reads them on Windows and
    /// Linux; reuse needs both values equal, so a file replaced by older or
    /// same-length bytes is hashed again.
    private static Dictionary<string, string> WriteIndex(string stagedContentRoot, string indexPath)
    {
        var previous = new Dictionary<string, (long Length, long WriteTime, string Sha256)>(StringComparer.Ordinal);
        if (File.Exists(indexPath))
        {
            foreach (Match entry in IndexEntry.Matches(File.ReadAllText(indexPath)))
            {
                previous[entry.Groups[1].Value] = (
                    long.Parse(entry.Groups[2].Value, CultureInfo.InvariantCulture),
                    long.Parse(entry.Groups[3].Value, CultureInfo.InvariantCulture),
                    entry.Groups[4].Value);
            }
        }

        var files = new List<IndexedFile>();
        foreach (var fullPath in Directory.EnumerateFiles(stagedContentRoot, "*", SearchOption.AllDirectories))
        {
            var path = ToBundleRelativePath(stagedContentRoot, fullPath);
            if (path == ManifestFileName || path == IndexFileName)
            {
                continue;
            }

            var info = new FileInfo(fullPath);
            var key = new StringBuilder();
            AppendJsonString(key, path);
            var file = new IndexedFile(Path.GetFullPath(fullPath), key.ToString(), info.Length, info.LastWriteTimeUtc.Ticks);
            if (previous.TryGetValue(file.Key, out var known) && known.Length == file.Length && known.WriteTime == file.WriteTime)
            {
                file.Sha256 = known.Sha256;
            }

            files.Add(file);
        }

        System.Threading.Tasks.Parallel.ForEach(
            files.FindAll(file => file.Sha256 == null),
            file => file.Sha256 = ComputeSha256(file.FullPath));

        files.Sort((left, right) => StringComparer.Ordinal.Compare(left.Key, right.Key));
        var index = new StringBuilder();
        index.Append("{\"files\":[");
        var digests = new Dictionary<string, string>(StringComparer.Ordinal);
        for (var fileIndex = 0; fileIndex < files.Count; fileIndex++)
        {
            var file = files[fileIndex];
            if (fileIndex > 0)
            {
                index.Append(',');
            }

            index.Append("{\"path\":").Append(file.Key)
                .Append(",\"byteLength\":").Append(file.Length.ToString(CultureInfo.InvariantCulture))
                .Append(",\"writeTime\":").Append(file.WriteTime.ToString(CultureInfo.InvariantCulture))
                .Append(",\"sha256\":\"").Append(file.Sha256).Append("\"}");
            digests[file.FullPath] = file.Sha256;
        }

        index.Append("]}");
        WriteWhole(indexPath, index.ToString());
        return digests;
    }

    /// Writes an inventory under a temporary name and moves it over the old
    /// one, so a host reading it while a build stages beside a running
    /// `rusty dev` sees the old inventory or the new, never part of one.
    private static void WriteWhole(string path, string text)
    {
        string temporary = path + ".writing";
        File.WriteAllText(temporary, text, new UTF8Encoding(false));
        if (File.Exists(path))
        {
            File.Replace(temporary, path, null);
        }
        else
        {
            File.Move(temporary, path);
        }
    }

    private static string ToBundleRelativePath(string bundleRoot, string path)
    {
        return path.Substring(bundleRoot.Length).TrimStart(Path.DirectorySeparatorChar).Replace(Path.DirectorySeparatorChar, '/');
    }

    private static string ComputeSha256(string path)
    {
        using var stream = File.OpenRead(path);
        using var algorithm = SHA256.Create();
        var bytes = algorithm.ComputeHash(stream);
        var builder = new StringBuilder(bytes.Length * 2);
        foreach (var value in bytes)
        {
            builder.Append(value.ToString("x2", CultureInfo.InvariantCulture));
        }

        return builder.ToString();
    }

    private static void AppendJsonString(StringBuilder builder, string value)
    {
        builder.Append('"');
        foreach (var character in value)
        {
            switch (character)
            {
                case '"': builder.Append("\\\""); break;
                case '\\': builder.Append("\\\\"); break;
                case '\b': builder.Append("\\b"); break;
                case '\f': builder.Append("\\f"); break;
                case '\n': builder.Append("\\n"); break;
                case '\r': builder.Append("\\r"); break;
                case '\t': builder.Append("\\t"); break;
                default:
                    if (character < ' ')
                    {
                        builder.Append("\\u");
                        builder.Append(((int)character).ToString("x4", CultureInfo.InvariantCulture));
                    }
                    else
                    {
                        builder.Append(character);
                    }

                    break;
            }
        }

        builder.Append('"');
    }

    private sealed class IndexedFile
    {
        public IndexedFile(string fullPath, string key, long length, long writeTime)
        {
            FullPath = fullPath;
            Key = key;
            Length = length;
            WriteTime = writeTime;
        }

        public string FullPath { get; }

        /// The content-relative path as written in the index.
        public string Key { get; }

        public long Length { get; }

        public long WriteTime { get; }

        public string Sha256 { get; set; }
    }

    private sealed class BundleDefinition
    {
        public BundleDefinition(string id, string root, string stagedRoot)
        {
            Id = id;
            Root = root;
            StagedRoot = stagedRoot;
        }

        public string Id { get; }

        public string Root { get; }

        public string StagedRoot { get; }
    }
}
