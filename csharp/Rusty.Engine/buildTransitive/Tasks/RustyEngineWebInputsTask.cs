using System;
using System.IO;
using System.Xml;
using Microsoft.Build.Framework;
using Microsoft.Build.Utilities;

// What the product's browser module compiles (`rusty build --web`): the
// product project's own sources, references and analyzers as its build
// resolved them, written as an MSBuild file the generated browser project
// imports. The browser project compiles them again for browser-wasm, so the
// product's bind export and debug catalog are generated into it as they are
// into the product's own assembly.
public sealed class RustyEngineWebInputsTask : Task
{
    [Required]
    public string Output { get; set; } = string.Empty;

    [Required]
    public string AssemblyName { get; set; } = string.Empty;

    [Required]
    public string ProductEntryType { get; set; } = string.Empty;

    public string RootNamespace { get; set; } = string.Empty;

    public string DefineConstants { get; set; } = string.Empty;

    public string LangVersion { get; set; } = string.Empty;

    public string Nullable { get; set; } = string.Empty;

    public string NoWarn { get; set; } = string.Empty;

    public ITaskItem[] Compile { get; set; } = Array.Empty<ITaskItem>();

    public ITaskItem[] References { get; set; } = Array.Empty<ITaskItem>();

    public ITaskItem[] Analyzers { get; set; } = Array.Empty<ITaskItem>();

    public ITaskItem[] AdditionalFiles { get; set; } = Array.Empty<ITaskItem>();

    /// <summary>Embedded resources other than .resx, each with its manifest name.</summary>
    public ITaskItem[] Resources { get; set; } = Array.Empty<ITaskItem>();

    public override bool Execute()
    {
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(Output))!);
        var settings = new XmlWriterSettings { Indent = true, OmitXmlDeclaration = true };
        using (var writer = XmlWriter.Create(Output, settings))
        {
            writer.WriteStartElement("Project");
            writer.WriteComment(" Written by Rusty.Engine.targets (PublishRustyEngineWebModule) from the product project's build. ");
            writer.WriteStartElement("PropertyGroup");
            Property(writer, "AssemblyName", AssemblyName);
            Property(writer, "RustyEngineProductEntryType", ProductEntryType);
            Property(writer, "RootNamespace", RootNamespace);
            Property(writer, "DefineConstants", DefineConstants);
            Property(writer, "LangVersion", LangVersion);
            Property(writer, "Nullable", Nullable);
            Property(writer, "NoWarn", NoWarn);
            writer.WriteEndElement();
            writer.WriteStartElement("ItemGroup");
            Items(writer, "Compile", Compile, null);
            Items(writer, "Reference", References, null);
            Items(writer, "Analyzer", Analyzers, null);
            Items(writer, "AdditionalFiles", AdditionalFiles, null);
            Items(writer, "EmbeddedResource", Resources, "LogicalName");
            writer.WriteEndElement();
            writer.WriteEndElement();
        }
        return !Log.HasLoggedErrors;
    }

    private static void Property(XmlWriter writer, string name, string value)
    {
        if (value.Length != 0) writer.WriteElementString(name, value);
    }

    private static void Items(XmlWriter writer, string kind, ITaskItem[] items, string name)
    {
        foreach (var item in items)
        {
            writer.WriteStartElement(kind);
            writer.WriteAttributeString("Include", Escape(item.GetMetadata("FullPath")));
            if (name != null) writer.WriteAttributeString(name, Escape(item.GetMetadata(name)));
            writer.WriteEndElement();
        }
    }

    // MSBuild reads '%', '$', '@', ';', wildcards and the like in an item's
    // Include: each is written as MSBuild's %XX escape.
    private static string Escape(string value)
    {
        var escaped = new System.Text.StringBuilder(value.Length);
        foreach (char c in value)
        {
            if ("%*?@$();'".IndexOf(c) >= 0) escaped.Append('%').Append(((int)c).ToString("X2"));
            else escaped.Append(c);
        }
        return escaped.ToString();
    }
}
