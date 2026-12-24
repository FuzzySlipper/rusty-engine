using System.Text.Json;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpImpacts;

/// <summary>
/// What the yard's materials sound like: seven of the Engine's, and a crystal made of the product's own clips. How each is
/// tuned is in <c>content/tuning/sounds.json</c>, which the tunables panel changes while one listens and saves.
/// </summary>
internal sealed class Sounds : IDisposable
{
    public const string TuningPath = "tuning/sounds.json";
    private const float Least = 0.05f, Most = 4, By = 0.05f;
    private static readonly string[] CrystalClips = ["crystal/1.wav", "crystal/2.wav", "crystal/3.wav", "crystal/4.wav"];
    /// <summary>What can be tuned: its name in the file and on the panel, and the value in a material.</summary>
    private static readonly (string Name, string Label, Func<ImpactMaterial, float> Get, Func<ImpactMaterial, float, ImpactMaterial> With)[] Values =
    [
        ("pitch", "Pitch", material => material.Pitch, (material, value) => material with { Pitch = value }),
        ("ring", "Ring", material => material.Ring, (material, value) => material with { Ring = value }),
        ("brightness", "Brightness", material => material.Brightness, (material, value) => material with { Brightness = value }),
        ("volume", "Volume", material => material.Volume, (material, value) => material with { Volume = value }),
        ("recorded", "Recorded hit", material => material.Recorded, (material, value) => material with { Recorded = value }),
        ("computed", "Computed sound", material => material.Computed, (material, value) => material with { Computed = value }),
    ];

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

    /// <summary>Which material was tuned since this was last asked, to let it be heard.</summary>
    public Stuff? Tuned { get => field; set; }

    /// <summary>Takes the values the tuning file has now.</summary>
    public void Read()
    {
        using JsonDocument file = JsonDocument.Parse(content.ReadText(TuningPath));
        for (int index = 0; index < materials.Length; index++)
        {
            JsonElement tuned = file.RootElement.GetProperty(Name(index));
            foreach (var value in Values)
                materials[index] = value.With(materials[index], tuned.GetProperty(value.Name).GetSingle());
        }
        Set();
    }

    public TunablesPage Page() => new("Impact sounds", Yard.All.Select((stuff, index) => new TunableGroup(Name(index), stuff.ToString(),
        Values.Select(value => new Tunable(
            new TunableControl($"{Name(index)}.{value.Name}", value.Label, TunableKind.Slider, Least, Most, By, value.Get(materials[index]))
                { Source = new(TuningPath, $"/{Name(index)}/{value.Name}") },
            to =>
            {
                materials[index] = value.With(materials[index], to);
                Set();
                Tuned = stuff;
            })).ToArray()) { File = TuningPath }).ToArray());

    public void Dispose()
    {
        engine.Impacts.SetSounds(new ImpactSoundsRequest(ReadOnlyMemory<ImpactMaterial>.Empty));
        foreach (AudioClip clip in clips) clip.Dispose();
    }

    private void Set() => engine.Impacts.SetSounds(new ImpactSoundsRequest(
        materials.ToArray(),
        Yard.All.Select(stuff => new ImpactVoxel((uint)stuff, (uint)stuff)).ToArray(),
        clips.Select(clip => new ImpactHit((uint)Stuff.Crystal, clip)).ToArray()));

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
