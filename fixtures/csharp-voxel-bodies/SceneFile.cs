using System.Numerics;
using System.Text.Json;
using System.Text.Json.Serialization;
using Rusty.Engine;

namespace CsharpVoxelBodies;

/// <summary>
/// The corridor as `voxel-bodies-fixture` exports it (`content/scene.json`): what stands where, what it
/// is made of, how it is lit and seen, and the hero sequence. Metres, but for a body's own regions,
/// which are in its cells.
/// </summary>
internal sealed record SceneFile(
    double CellSize,
    float Density,
    uint RubbleBelow,
    float Scorch,
    float BlastPower,
    float Exposure,
    float CornerOcclusion,
    float[] Bloom,
    MaterialFile[] Materials,
    BodyFile[] Bodies,
    PropFile[] Props,
    LightFile[] Lights,
    CameraFile[] Cameras,
    CameraFile[] Walk,
    PoseFile[] PanelWay,
    PoseFile[] DroneWay,
    CueFile[] Hero)
{
    public static SceneFile Load(ProductContent content) =>
        JsonSerializer.Deserialize(content.ReadBytes("scene.json").Span, SceneJson.Default.SceneFile)!;
}

/// <param name="TileCells">The cells its picture spans, across and down.</param>
/// <param name="TileTop">The height, in cells, of the top edge of a picture on a side face.</param>
/// <param name="Scorched">The slot a cell of it turns to at the rim of a hit.</param>
/// <param name="Chip">What a splinter of it looks like: a linear colour.</param>
internal sealed record MaterialFile(
    uint Slot, string Name, string Picture, float[] TileCells, float TileTop, float Roughness, float Metalness,
    float[] Emission, float EmissionIntensity, float Resistance, uint Scorched, float[] Chip);

internal sealed record BodyFile(string Name, uint[] Size, string Cells, RegionFile[] Anchors, PoseFile Pose, bool Carried);

internal sealed record RegionFile(uint[] Min, uint[] Max)
{
    public VoxelBodyRegion Region => new(new(Min[0], Min[1], Min[2]), new(Max[0], Max[1], Max[2]));

    public Vector3 Center => (new Vector3(Min[0], Min[1], Min[2]) + new Vector3(Max[0], Max[1], Max[2])) / 2;
    public Vector3 HalfExtents => (new Vector3(Max[0], Max[1], Max[2]) - new Vector3(Min[0], Min[1], Min[2])) / 2;
}

internal sealed record PoseFile(float[] Position, float[] Rotation)
{
    public Transform Transform => new(Position.Vector(), new Quaternion(Rotation[0], Rotation[1], Rotation[2], Rotation[3]), Vector3.One);
}

internal sealed record PropFile(string Name, float[] Position, float[] HalfExtents, float Roughness, float Density, PartFile[] Parts);

internal sealed record PartFile(float[] Center, float[] HalfExtents, float[] Color);

internal sealed record LightFile(
    string Name, string Kind, float[] Color, float Intensity, bool Shadow, float[]? Ground, float[]? Position,
    float[]? Direction, float Range, float OuterAngle, float Penumbra);

internal sealed record CameraFile(string Name, float[] Position, float Pitch, float Yaw, float FieldOfView);

internal sealed record CueFile(uint Tick, ShotFile? Shot, ChargeFile? Charge);

internal sealed record ShotFile(float[] Origin, float[] Direction, float Radius, float Bite, float Power);

internal sealed record ChargeFile(string Body, CutFile? Cut, RegionFile[] Boxes, ImpulseFile? Impulse);

internal sealed record CutFile(float[] Center, float Radius);

internal sealed record ImpulseFile(float[] Point, float[] NewtonSeconds);

internal static class Parts
{
    public static Vector3 Vector(this float[] parts) => new(parts[0], parts[1], parts[2]);
}

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(SceneFile))]
internal sealed partial class SceneJson : JsonSerializerContext;
