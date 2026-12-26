using System;
using System.Collections.Generic;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>The bodies of a <see cref="VoxelUpkeep"/> that lie still, as solid boxes of the walking map.</summary>
internal sealed class VoxelObstacles(IEngineContext engine, SpatialSession session, DynamicsWorld world)
{
    /// <summary>Their areas are numbered from here, out of the way of a product that counts its own from 1.</summary>
    private const ulong FirstArea = 1UL << 48;

    /// <summary>A house that fell comes to rest at once, and each box has the map near it looked at anew.</summary>
    private const int MostAtOnce = 8;

    private readonly Queue<VoxelBodyReference> _waits = [];
    private readonly HashSet<VoxelBodyReference> _rest = [], _lie = [];
    private readonly List<ulong> _gone = [];
    private ulong[] _grids = [];

    /// <summary>Told that a body changed its shape, or is gone.</summary>
    public void Alter(VoxelBodyReference body, bool present)
    {
        if (present && _rest.Contains(body)) _waits.Enqueue(body);
        else if (!present) Leave(body);
    }

    /// <summary>Takes all of them out of the walking map.</summary>
    public void Clear() => Lay([]);

    public void Follow(ReadOnlySpan<ulong> grids, float stepsOver, IReadOnlyDictionary<VoxelBodyReference, LooseVoxelBody> kept)
    {
        if (!grids.SequenceEqual(_grids)) Lay(grids);
        if (_grids.Length == 0) return;
        foreach (VoxelBodyRest told in engine.VoxelBodies.ReadRests(world).Span)
        {
            if (!told.Rests) Leave(told.Body);
            else if (_rest.Add(told.Body)) _waits.Enqueue(told.Body);
        }
        if (_waits.Count == 0 && _gone.Count == 0) return;
        List<NavigationArea> areas = [];
        while (areas.Count < MostAtOnce && _waits.TryDequeue(out VoxelBodyReference body))
        {
            if (!_rest.Contains(body) || !kept.ContainsKey(body)) continue;
            NavigationArea area = Box(body);
            if (area.Max.Y - area.Min.Y > stepsOver)
            {
                areas.Add(area);
                _lie.Add(body);
            }
            else if (_lie.Remove(body)) _gone.Add(area.Id);
        }
        if (areas.Count == 0 && _gone.Count == 0) return;
        foreach (ulong grid in _grids) engine.Spatial.SetNavigationAreas(new(session, areas.ToArray(), _gone.ToArray(), grid));
        _gone.Clear();
    }

    private void Leave(VoxelBodyReference body)
    {
        _rest.Remove(body);
        if (_lie.Remove(body)) _gone.Add(FirstArea + body.Value);
    }

    private void Lay(ReadOnlySpan<ulong> grids)
    {
        foreach (VoxelBodyReference body in _lie) _gone.Add(FirstArea + body.Value);
        if (_gone.Count > 0)
            foreach (ulong grid in _grids) engine.Spatial.SetNavigationAreas(new(session, default, _gone.ToArray(), grid));
        _gone.Clear();
        _lie.Clear();
        _waits.Clear();
        foreach (VoxelBodyReference body in _rest) _waits.Enqueue(body);
        _grids = grids.ToArray();
    }

    /// <summary>The upright box round a body, turned as the longest of its sides lies.</summary>
    private NavigationArea Box(VoxelBodyReference body)
    {
        VoxelBodyReadout read = engine.VoxelBodies.Read(body);
        (VoxelBodyCell min, VoxelBodyCell max) = read.State.Occupied;
        Vector3 low = new Vector3(min.X, min.Y, min.Z) * (float)read.CellSize, size = new Vector3(max.X, max.Y, max.Z) * (float)read.CellSize - low;
        ReadOnlySpan<Vector3> sides = [Side(Vector3.UnitX, size.X), Side(Vector3.UnitY, size.Y), Side(Vector3.UnitZ, size.Z)];
        Vector3 along = Vector3.UnitX;
        float longest = 0;
        foreach (Vector3 side in sides)
        {
            float level = new Vector2(side.X, side.Z).LengthSquared();
            if (level > longest) (longest, along) = (level, side);
        }
        // The turn about the vertical that takes +x to where that side goes.
        float turn = MathF.Atan2(-along.Z, along.X);
        Quaternion back = Quaternion.CreateFromAxisAngle(Vector3.UnitY, -turn);
        Vector3 half = Vector3.Zero;
        foreach (Vector3 side in sides) half += Vector3.Abs(Vector3.Transform(side, back)) / 2;
        Vector3 middle = read.Transform.Translation + Vector3.Transform(low + size / 2, read.Transform.Rotation);
        return NavigationArea.Solid(FirstArea + body.Value, middle - half, middle + half, turn);

        Vector3 Side(Vector3 way, float length) => Vector3.Transform(way * length, read.Transform.Rotation);
    }
}
