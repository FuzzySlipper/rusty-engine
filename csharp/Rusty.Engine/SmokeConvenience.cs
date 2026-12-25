using System;
using System.Numerics;

namespace Rusty.Engine;

public static class SmokeConvenience
{
    /// <summary>Lights a fire or changes the one with its id: give it no watts and no smoke to put it out.</summary>
    public static void SetSource(this ISmokeService smoke, VoxelPlace place, SmokeSource source) =>
        smoke.SetSources(new SmokeSourcesRequest(place, new[] { source }, default));

    /// <summary>Takes the source with <paramref name="id"/> away. What it gave stays.</summary>
    public static void RemoveSource(this ISmokeService smoke, VoxelPlace place, ulong id) =>
        smoke.SetSources(new SmokeSourcesRequest(place, default, new[] { id }));

    /// <summary>Opens a chimney, a duct or a fan, or changes the one with its id.</summary>
    public static void SetShaft(this ISmokeService smoke, VoxelPlace place, SmokeShaft shaft) =>
        smoke.SetShafts(new SmokeShaftsRequest(place, new[] { shaft }, default));

    /// <summary>Shuts the shaft with <paramref name="id"/>.</summary>
    public static void RemoveShaft(this ISmokeService smoke, VoxelPlace place, ulong id) =>
        smoke.SetShafts(new SmokeShaftsRequest(place, default, new[] { id }));

    /// <summary>Puts smoke, heat and steam into a box of air at once.</summary>
    public static void Puff(this ISmokeService smoke, VoxelPlace place, SmokePuff puff) =>
        smoke.Puff(new SmokePuffsRequest(place, new[] { puff }));

    /// <summary>Shows the smoke in fog region <paramref name="fogRegion"/> on the finest cells that fit, plain grey unless <paramref name="look"/> says otherwise.</summary>
    public static void Show(this ISmokeService smoke, VoxelPlace place, uint fogRegion, SmokeLook look = default) =>
        smoke.Show(new SmokeShowRequest(place, fogRegion, 0, look));

    /// <summary>The air or the solid at one point of the session's frame.</summary>
    public static SmokeSample Sample(this ISmokeService smoke, VoxelPlace place, Vector3 point)
    {
        ReadOnlyMemory<Vector3> points = new[] { point };
        return smoke.Sample(new SmokeSampleRequest(place, points)).Span[0];
    }
}

public readonly partial record struct SmokePuff
{
    /// <summary>Smoke and heat without steam.</summary>
    public SmokePuff(Vector3 Center, Vector3 HalfExtents, float Smoke, float Joules)
        : this(Center, HalfExtents, Smoke, Joules, 0)
    {
    }
}

public readonly partial record struct SmokeSource
{
    /// <summary>A source without steam.</summary>
    public SmokeSource(ulong Id, Vector3 Center, Vector3 HalfExtents, float Watts, float Smoke, float Radiant)
        : this(Id, Center, HalfExtents, Watts, Smoke, Radiant, 0)
    {
    }
}
