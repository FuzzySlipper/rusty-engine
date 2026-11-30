using System;
using System.Collections.Generic;
using System.IO;
using Microsoft.Build.Framework;
using Microsoft.Build.Utilities;

// The files each content bundle's .rusty-exclude leaves out of staging, and so
// out of its inventory and identity. This is a copy of product-container's
// Exclusion (exclude.rs), which `rusty dev` and `rusty pack-content` use: one
// pattern per line against the bundle-relative '/' path, `**` segments
// matching zero or more segments, `*` any run within one, everything else
// ordinal. docs/csharp-product-project.md documents the rule.
public sealed class RustyEngineContentExcludeTask : Task
{
    private const string ExcludeFileName = ".rusty-exclude";

    [Required]
    public string ContentRoot { get; set; } = string.Empty;

    public ITaskItem[] Bundles { get; set; } = Array.Empty<ITaskItem>();

    public ITaskItem[] Files { get; set; } = Array.Empty<ITaskItem>();

    [Output]
    public ITaskItem[] Excluded { get; set; } = Array.Empty<ITaskItem>();

    public override bool Execute()
    {
        var contentRoot = Path.GetFullPath(ContentRoot);
        var exclusions = new List<KeyValuePair<string, List<string[]>>>();
        foreach (var bundle in Bundles)
        {
            var root = bundle.GetMetadata("Root");
            var bundleRoot = Path.GetFullPath(Path.Combine(contentRoot, string.IsNullOrEmpty(root) ? bundle.ItemSpec : root));
            var declaration = Path.Combine(bundleRoot, ExcludeFileName);
            if (File.Exists(declaration))
            {
                exclusions.Add(new KeyValuePair<string, List<string[]>>(
                    bundleRoot.TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar,
                    Parse(File.ReadAllText(declaration))));
            }
        }

        var excluded = new List<ITaskItem>();
        foreach (var file in Files)
        {
            var path = file.GetMetadata("FullPath");
            foreach (var exclusion in exclusions)
            {
                if (path.StartsWith(exclusion.Key, StringComparison.Ordinal)
                    && Excludes(exclusion.Value, path.Substring(exclusion.Key.Length).Replace(Path.DirectorySeparatorChar, '/')))
                {
                    excluded.Add(file);
                    break;
                }
            }
        }

        Excluded = excluded.ToArray();
        return true;
    }

    private static List<string[]> Parse(string text)
    {
        var patterns = new List<string[]>();
        foreach (var raw in text.Split('\n'))
        {
            var line = raw.Trim();
            if (line.Length > 0 && line[0] != '#')
            {
                patterns.Add(line.Split('/'));
            }
        }

        return patterns;
    }

    private static bool Excludes(List<string[]> patterns, string path)
    {
        if (path == ExcludeFileName)
        {
            return true;
        }

        var segments = path.Split('/');
        foreach (var pattern in patterns)
        {
            if (Matches(pattern, 0, segments, 0))
            {
                return true;
            }
        }

        return false;
    }

    private static bool Matches(string[] pattern, int at, string[] path, int from)
    {
        if (at == pattern.Length)
        {
            return from == path.Length;
        }

        if (pattern[at] == "**")
        {
            for (var skip = from; skip <= path.Length; skip++)
            {
                if (Matches(pattern, at + 1, path, skip))
                {
                    return true;
                }
            }

            return false;
        }

        return from < path.Length && Segment(pattern[at], path[from]) && Matches(pattern, at + 1, path, from + 1);
    }

    private static bool Segment(string pattern, string name)
    {
        var parts = pattern.Split('*');
        if (!name.StartsWith(parts[0], StringComparison.Ordinal))
        {
            return false;
        }

        if (parts.Length == 1)
        {
            return name.Length == parts[0].Length;
        }

        var rest = parts[0].Length;
        for (var index = 1; index < parts.Length - 1; index++)
        {
            var found = name.IndexOf(parts[index], rest, StringComparison.Ordinal);
            if (found < 0)
            {
                return false;
            }

            rest = found + parts[index].Length;
        }

        var last = parts[parts.Length - 1];
        return name.Length - rest >= last.Length && name.EndsWith(last, StringComparison.Ordinal);
    }
}
