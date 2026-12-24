using System.Text.Json;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpImpacts;

/// <summary>
/// What the yard's materials sound like: seven of the Engine's, and a crystal made of the product's own clips. A crate, a drum
/// and a bottle are hollow, which makes each a material beside the solid one, tuned with it. How each is tuned is in
/// <c>content/tuning/sounds.json</c>, which the tunables panel changes while one listens and saves.
/// </summary>
internal sealed class Sounds : IDisposable
{
    /// <summary>What can be tuned: its name in the file and on the panel, and the value in a material.</summary>
    private sealed record Value(
        string Name, string Label, Func<ImpactMaterial, float> Get, Func<ImpactMaterial, float, ImpactMaterial> With, float Least = 0.05f, float Most = 4);

    public const string TuningPath = "tuning/sounds.json";
    private const float By = 0.05f;
    private const uint FirstHollow = 20;
    private static readonly string[] CrystalClips = ["crystal/1.wav", "crystal/2.wav", "crystal/3.wav", "crystal/4.wav"];
    private static readonly Value[] Values =
    [
        new("pitch", "Pitch", material => material.Pitch, (material, value) => material with { Pitch = value }),
        new("ring", "Ring", material => material.Ring, (material, value) => material with { Ring = value }),
        new("brightness", "Brightness", material => material.Brightness, (material, value) => material with { Brightness = value }),
        new("volume", "Volume", material => material.Volume, (material, value) => material with { Volume = value }),
        new("recorded", "Recorded hit", material => material.Recorded, (material, value) => material with { Recorded = value }),
        new("computed", "Computed sound", material => material.Computed, (material, value) => material with { Computed = value }),
    ];
    /// <summary>Of the crates, the drums and the bottles.</summary>
    private static readonly Value Hollow = new("hollow", "Hollowness", material => material.Hollow, (material, value) => material with { Hollow = value }, 0, 1);
    /// <summary>What hollow things are of.</summary>
    private static readonly Stuff[] Hollows = [.. Thing.All.Where(thing => thing.Hollow).Select(thing => thing.Stuff).Distinct()];

    private readonly IEngineContext engine;
    private readonly ProductContent content;
    private readonly AudioClip[] clips;
    private readonly ImpactMaterial[] materials;

    public Sounds(IEngineContext engine, ProductContent content)
    {
        (this.engine, this.content) = (engine, content);
        clips = [.. CrystalClips.Select(path => engine.Audio.OpenClip(new(path)))];
        materials = [.. Yard.All.Select(stuff => new ImpactMaterial((uint)stuff, Sound(stuff)) with { OwnHitsOnly = stuff == Stuff.Crystal })];
        Read();
    }

    /// <summary>The number of a hollow thing's sound, beside that of its solid material.</summary>
    public static uint HollowOf(Stuff stuff) => FirstHollow + (uint)stuff;

    public static string Named(uint sound) => sound > FirstHollow ? $"hollow {(Stuff)(sound - FirstHollow)}" : ((Stuff)sound).ToString();

    /// <summary>Which sound was tuned since this was last asked, to let it be heard.</summary>
    public uint? Tuned { get => field; set; }

    /// <summary>Takes the values the tuning file has now.</summary>
    public void Read()
    {
        using JsonDocument file = JsonDocument.Parse(content.ReadText(TuningPath));
        for (int index = 0; index < materials.Length; index++)
        {
            JsonElement tuned = file.RootElement.GetProperty(Name(index));
            foreach (var value in ValuesOf(Yard.All[index]))
                materials[index] = value.With(materials[index], tuned.GetProperty(value.Name).GetSingle());
        }
        Set();
    }

    public TunablesPage Page() => new("Impact sounds", Yard.All.Select((stuff, index) => new TunableGroup(Name(index), stuff.ToString(),
        ValuesOf(stuff).Select(value => new Tunable(
            new TunableControl($"{Name(index)}.{value.Name}", value.Label, TunableKind.Slider, value.Least, value.Most, By, value.Get(materials[index]))
                { Source = new(TuningPath, $"/{Name(index)}/{value.Name}") },
            to =>
            {
                materials[index] = value.With(materials[index], to);
                Set();
                Tuned = value == Hollow ? HollowOf(stuff) : (uint)stuff;
            })).ToArray()) { File = TuningPath }).ToArray());

    public void Dispose()
    {
        engine.Impacts.SetSounds(new ImpactSoundsRequest(ReadOnlyMemory<ImpactMaterial>.Empty));
        foreach (AudioClip clip in clips) clip.Dispose();
    }

    private void Set() => engine.Impacts.SetSounds(new ImpactSoundsRequest(
        materials.Select(material => material with { Hollow = 0 }).Concat(Hollows.Select(stuff => materials[Array.IndexOf(Yard.All, stuff)] with
        {
            Id = HollowOf(stuff),
            Density = Thing.All.First(thing => thing.Hollow && thing.Stuff == stuff).Weight,
        })).ToArray(),
        Yard.All.Select(stuff => new ImpactVoxel((uint)stuff, (uint)stuff)).ToArray(),
        clips.Select(clip => new ImpactHit((uint)Stuff.Crystal, clip)).ToArray()));

    private static IEnumerable<Value> ValuesOf(Stuff stuff) => Hollows.Contains(stuff) ? Values.Append(Hollow) : Values;

    private static string Name(int index) => Yard.All[index].ToString().ToLowerInvariant();

    private static ImpactSound Sound(Stuff stuff) => stuff switch
    {
        Stuff.Wood => ImpactSound.Wood,
        Stuff.Stone => ImpactSound.Stone,
        Stuff.Brick => ImpactSound.Brick,
        Stuff.Metal => ImpactSound.Metal,
        Stuff.Glass or Stuff.Crystal => ImpactSound.Glass,
        Stuff.Bone => ImpactSound.Bone,
        _ => ImpactSound.Earth,
    };
}
