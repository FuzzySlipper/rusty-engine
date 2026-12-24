using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>Tells the Engine of what moved, came or went since the last update, and of nothing else.</summary>
internal sealed class Shown(IEngineContext engine)
{
    private readonly Dictionary<ulong, (Appearance Look, Transform At, int Seen)> here = [];
    private readonly List<AppearanceFact> facts = [];
    private readonly List<ulong> gone = [];
    private int turn;

    public void Put(ulong id, Appearance look, Transform at, bool casts = true)
    {
        bool known = here.TryGetValue(id, out (Appearance Look, Transform At, int Seen) was);
        here[id] = (look, at, turn);
        if (known && was.Look == look && was.At == at) return;
        facts.Add(new(id, false, 0, at, look, true, RenderLayer.Scene) { ShadowCasting = casts ? ShadowCasting.Cast : ShadowCasting.None });
    }

    public void Put(ulong id, Appearance look, Vector3 at, Vector3 size, bool casts = true) => Put(id, look, new Transform(at, Quaternion.Identity, size), casts);

    /// <summary>Sends it. What was not put since the last time goes.</summary>
    public void Send()
    {
        gone.Clear();
        foreach ((ulong id, (_, _, int seen)) in here)
            if (seen != turn) gone.Add(id);
        foreach (ulong id in gone) here.Remove(id);
        turn++;
        if (facts.Count > 0 || gone.Count > 0) engine.Graphics.PublishChanges(new(facts.ToArray(), gone.ToArray(), ReadOnlyMemory<MeshJointAttachment>.Empty));
        facts.Clear();
    }
}
